/**
 * Reading `~/.ssh`: public key parsing, fingerprints and private key protection detection.
 */
import { createHash } from 'node:crypto';

import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { EnvPort, FileSystemPort } from '@git-averse/ports';

import { abortedErr } from './abort.js';
import type { SshKeyInfo } from './types.js';

/** Public key files larger than this are not keys. */
const MAX_PUB_BYTES = 16 * 1024;
/** Private key files larger than this are not inspected. */
const MAX_PRIVATE_BYTES = 256 * 1024;

/** Joins native path segments for `platform` (no normalisation beyond the separator). */
export function joinNative(platform: string, ...parts: readonly string[]): string {
  const sep = platform === 'win32' ? '\\' : '/';
  return parts
    .map((p, i) => (i === 0 ? p.replace(/[\\/]+$/, '') : p.replace(/^[\\/]+|[\\/]+$/g, '')))
    .join(sep);
}

/** `SHA256:` fingerprint of a base64 key blob, or `undefined` when it is not base64. */
export function fingerprintOf(keyBase64: string): string | undefined {
  if (keyBase64 === '' || !/^[A-Za-z0-9+/]+={0,2}$/.test(keyBase64)) return undefined;
  const digest = createHash('sha256').update(Buffer.from(keyBase64, 'base64')).digest('base64');
  return `SHA256:${digest.replace(/=+$/, '')}`;
}

const KEY_TYPE =
  /^(?:ssh-[a-z0-9]+|ecdsa-sha2-nistp(?:256|384|521)|sk-[a-z0-9@.-]+|rsa-sha2-(?:256|512))$/i;

/** One parsed public key line. */
export interface ParsedPublicKey {
  readonly type: string;
  readonly key: string;
  readonly comment: string;
}

/**
 * Parses the first key line of a `.pub` file (CRLF and BOM tolerant; `#` comments and blank lines
 * skipped; leading authorized_keys options are not accepted).
 */
export function parsePubFile(text: string): ParsedPublicKey | undefined {
  for (const raw of text.replace(/^\uFEFF/, '').split(/\r\n|\n|\r/)) {
    const line = raw.trim();
    if (line === '' || line.startsWith('#')) continue;
    const m = /^(\S+)\s+(\S+)(?:\s+(.*))?$/.exec(line);
    const type = m?.[1];
    const key = m?.[2];
    if (type === undefined || key === undefined || !KEY_TYPE.test(type)) return undefined;
    if (fingerprintOf(key) === undefined) return undefined;
    return { type, key, comment: (m?.[3] ?? '').trim() };
  }
  return undefined;
}

/**
 * Whether a private key file is passphrase protected: OpenSSH format (cipher other than
 * `none`), PKCS#8 `ENCRYPTED PRIVATE KEY` and legacy PEM `Proc-Type: 4,ENCRYPTED`.
 * `null` for anything else (PuTTY `.ppk`, binary, garbage).
 */
export function isPrivateKeyEncrypted(text: string): boolean | null {
  if (text.includes('-----BEGIN ENCRYPTED PRIVATE KEY-----')) return true;
  const open =
    /-----BEGIN OPENSSH PRIVATE KEY-----([\s\S]*?)-----END OPENSSH PRIVATE KEY-----/.exec(text);
  if (open !== null) {
    const bytes = Buffer.from((open[1] ?? '').replace(/\s+/g, ''), 'base64');
    const magic = 'openssh-key-v1\0';
    if (
      bytes.length < magic.length + 4 ||
      bytes.subarray(0, magic.length).toString('latin1') !== magic
    ) {
      return null;
    }
    const len = bytes.readUInt32BE(magic.length);
    if (len > 64 || bytes.length < magic.length + 4 + len) return null;
    const cipher = bytes.subarray(magic.length + 4, magic.length + 4 + len).toString('latin1');
    return cipher !== 'none';
  }
  if (/-----BEGIN (?:RSA|DSA|EC) PRIVATE KEY-----/.test(text)) {
    return /^Proc-Type:\s*4,ENCRYPTED/m.test(text);
  }
  if (text.includes('-----BEGIN PRIVATE KEY-----')) return false;
  return null;
}

const isCancel = (code: string): boolean => code === 'Cancelled' || code === 'Timeout';

/** Describes the key pair named `name` in `dir`, or `undefined` when it has no usable `.pub`. */
export async function describeKey(
  fs: FileSystemPort,
  platform: string,
  dir: string,
  name: string,
  o?: CallOptions,
): AsyncResult<SshKeyInfo | undefined> {
  const publicPath = joinNative(platform, dir, `${name}.pub`);
  const path = joinNative(platform, dir, name);
  const st = await fs.stat(publicPath, o);
  if (!st.ok) return isCancel(st.error.code) ? st : ok(undefined);
  if (st.value?.kind !== 'file' || st.value.size > MAX_PUB_BYTES) return ok(undefined);
  const text = await fs.readText(publicPath, o);
  if (!text.ok) return isCancel(text.error.code) ? text : ok(undefined);
  const parsed = parsePubFile(text.value);
  const fingerprint = parsed === undefined ? undefined : fingerprintOf(parsed.key);
  if (parsed === undefined || fingerprint === undefined) return ok(undefined);
  const priv = await fs.stat(path, o);
  if (!priv.ok && isCancel(priv.error.code)) return priv;
  const privStat = priv.ok ? priv.value : null;
  const hasPrivateKey = privStat?.kind === 'file';
  let encrypted: boolean | null = null;
  if (privStat !== null && hasPrivateKey && privStat.size <= MAX_PRIVATE_BYTES) {
    const body = await fs.readText(path, o);
    if (!body.ok && isCancel(body.error.code)) return body;
    if (body.ok) encrypted = isPrivateKeyEncrypted(body.value);
  }
  return ok({
    name,
    path,
    publicPath,
    type: parsed.type,
    key: parsed.key,
    comment: parsed.comment,
    publicKey:
      parsed.comment === ''
        ? `${parsed.type} ${parsed.key}`
        : `${parsed.type} ${parsed.key} ${parsed.comment}`,
    fingerprint,
    hasPrivateKey,
    encrypted,
  });
}

/**
 * Lists the usable key pairs of `<home>/.ssh`, sorted by name. A missing directory is an empty
 * list; unreadable, oversized or malformed `.pub` files are skipped.
 */
export async function listSshKeys(
  fs: FileSystemPort,
  env: EnvPort,
  o?: CallOptions,
): AsyncResult<readonly SshKeyInfo[]> {
  const dir = joinNative(env.platform, env.homeDir, '.ssh');
  const entries = await fs.readDir(dir, o);
  if (!entries.ok) return entries.error.code === 'NotFound' ? ok([]) : entries;
  const names = entries.value
    .filter((e) => (e.kind === 'file' || e.kind === 'symlink') && e.name.endsWith('.pub'))
    .map((e) => e.name.slice(0, -'.pub'.length))
    .filter((n) => n !== '')
    .sort();
  const keys: SshKeyInfo[] = [];
  for (const name of names) {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const key = await describeKey(fs, env.platform, dir, name, o);
    if (!key.ok) return key;
    if (key.value !== undefined) keys.push(key.value);
  }
  return ok(keys);
}
