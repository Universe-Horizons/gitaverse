/** Reading `~/.ssh/*.pub` (F-050). */
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { EnvPort, FileSystemPort } from '@git-averse/ports';

import { parsePublicKey } from './allowed-signers.js';
import { abortedErr } from './errors.js';
import { joinNative } from './paths.js';
import type { SshPublicKey } from './types.js';

/** Public key files larger than this are not keys. */
const maxPubFileBytes = 16 * 1024;

/** Parses the first key line of a `.pub` file. */
export function parsePubFile(path: string, name: string, text: string): SshPublicKey | undefined {
  for (const line of text.split(/\r\n|\n/)) {
    const t = line.trim();
    if (t === '' || t.startsWith('#')) continue;
    const k = parsePublicKey(t);
    if (!k.ok) return undefined;
    const { type, key, comment } = k.value;
    return {
      path,
      name,
      type,
      key,
      comment,
      publicKey: comment === '' ? `${type} ${key}` : `${type} ${key} ${comment}`,
    };
  }
  return undefined;
}

/**
 * Lists the usable public keys of `<home>/.ssh`, sorted by name. A missing directory is an
 * empty list; unreadable, oversized or malformed `.pub` files are skipped.
 */
export async function listSshPublicKeys(
  fs: FileSystemPort,
  env: EnvPort,
  o?: CallOptions,
): AsyncResult<readonly SshPublicKey[]> {
  const dir = joinNative(env.platform, env.homeDir, '.ssh');
  const entries = await fs.readDir(dir, o);
  if (!entries.ok) return entries.error.code === 'NotFound' ? ok([]) : entries;
  const names = entries.value
    .filter((e) => (e.kind === 'file' || e.kind === 'symlink') && e.name.endsWith('.pub'))
    .map((e) => e.name)
    .sort();
  const keys: SshPublicKey[] = [];
  for (const file of names) {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const path = joinNative(env.platform, dir, file);
    const st = await fs.stat(path, o);
    if (!st.ok) {
      if (st.error.code === 'Cancelled' || st.error.code === 'Timeout') return st;
      continue;
    }
    if (st.value?.kind !== 'file' || st.value.size > maxPubFileBytes) continue;
    const text = await fs.readText(path, o);
    if (!text.ok) {
      if (text.error.code === 'Cancelled' || text.error.code === 'Timeout') return text;
      continue;
    }
    const key = parsePubFile(path, file.slice(0, -'.pub'.length), text.value);
    if (key !== undefined) keys.push(key);
  }
  return ok(keys);
}
