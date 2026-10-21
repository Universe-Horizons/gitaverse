/**
 * The git credential protocol (gitcredentials(7)): URL parsing, request framing, response parsing.
 *
 * Request framing is where credential-injection bugs live (a newline inside a value starts a new
 * attribute, CVE-2020-5260), so every value is checked for line breaks and NUL before it is
 * written, and error details never contain a value.
 */
import { AppError, err, ok, secret, type Result } from '@git-averse/kernel';

import type { GitCredential } from './types.js';

/** Longest URL accepted. */
export const MAX_URL_LENGTH = 8192;

const bad = (field: string, why: string): AppError =>
  AppError.create({
    code: 'InvalidArgument',
    message: {
      key: 'error.credentials.invalid',
      fallback: 'Invalid credential: {field} {why}.',
      params: { field, why },
    },
    details: { field },
  });

const forbidden = /[\0\r\n]/;

function decode(s: string): string | undefined {
  try {
    return decodeURIComponent(s);
  } catch {
    return undefined;
  }
}

/**
 * Splits a remote URL into credential attributes. The password and user of the URL (if any) are
 * carried over; no other part of the URL is interpreted.
 *
 * @returns Err with `InvalidArgument` for a URL without scheme or host, with control characters,
 * or over {@link MAX_URL_LENGTH}.
 */
export function credentialFromUrl(url: string): Result<GitCredential> {
  if (url.length === 0 || url.length > MAX_URL_LENGTH)
    return err(bad('url', 'has an unusable length'));
  if (forbidden.test(url)) return err(bad('url', 'must not contain line breaks'));
  let u: URL;
  try {
    u = new URL(url.trim());
  } catch {
    return err(bad('url', 'is not a valid URL'));
  }
  const protocol = u.protocol.replace(/:$/, '').toLowerCase();
  if (protocol === '' || u.host === '') return err(bad('url', 'has no host'));
  const username = u.username === '' ? undefined : decode(u.username);
  const password = u.password === '' ? undefined : decode(u.password);
  const path = decode(u.pathname.replace(/^\//, ''));
  if (
    path === undefined ||
    (u.username !== '' && username === undefined) ||
    (u.password !== '' && password === undefined)
  ) {
    return err(bad('url', 'has invalid percent-encoding'));
  }
  return ok({
    protocol,
    host: u.host.toLowerCase(),
    ...(path === '' ? {} : { path }),
    ...(username === undefined ? {} : { username }),
    ...(password === undefined ? {} : { password: secret(password) }),
  });
}

const PROTOCOL = /^[A-Za-z][A-Za-z0-9+.-]*$/;

/**
 * Validates `cred` for sending: protocol and host present and well formed, no value with a line
 * break or NUL.
 */
export function validateCredential(cred: GitCredential): Result<GitCredential> {
  if (!PROTOCOL.test(cred.protocol)) return err(bad('protocol', 'is not a URL scheme'));
  if (cred.host === '' || /[\s\0/@]/.test(cred.host)) return err(bad('host', 'is not a host name'));
  for (const [field, value] of [
    ['path', cred.path],
    ['username', cred.username],
    ['password', cred.password],
    ['oauthRefreshToken', cred.oauthRefreshToken],
  ] as const) {
    if (value !== undefined && forbidden.test(value)) {
      return err(bad(field, 'must not contain line breaks or NUL'));
    }
  }
  const exp = cred.passwordExpiryUtc;
  if (exp !== undefined && (!Number.isSafeInteger(exp) || exp < 0)) {
    return err(bad('passwordExpiryUtc', 'must be a non-negative whole number of seconds'));
  }
  return ok(cred);
}

/** Renders the request body: `key=value` lines and the terminating blank line. */
export function encodeCredential(cred: GitCredential): string {
  const lines = [`protocol=${cred.protocol}`, `host=${cred.host}`];
  if (cred.path !== undefined) lines.push(`path=${cred.path}`);
  if (cred.username !== undefined) lines.push(`username=${cred.username}`);
  if (cred.password !== undefined) lines.push(`password=${cred.password}`);
  if (cred.passwordExpiryUtc !== undefined) {
    lines.push(`password_expiry_utc=${String(cred.passwordExpiryUtc)}`);
  }
  if (cred.oauthRefreshToken !== undefined) {
    lines.push(`oauth_refresh_token=${cred.oauthRefreshToken}`);
  }
  return `${lines.join('\n')}\n\n`;
}

/**
 * Parses what `git credential fill` printed. Unknown attributes (`capability[]`, `wwwauth[]`,
 * `quit`, ...) are ignored; a later attribute replaces an earlier one. `fallback` supplies
 * protocol and host when git did not echo them.
 *
 * @returns `null` when the output carries no password.
 */
export function parseCredentialOutput(text: string, fallback: GitCredential): GitCredential | null {
  const out: Record<string, string> = {};
  for (const line of text.split('\n')) {
    if (line === '') continue;
    const eq = line.indexOf('=');
    if (eq <= 0) continue;
    out[line.slice(0, eq)] = line.slice(eq + 1);
  }
  const password = out['password'];
  if (password === undefined || password === '') return null;
  const username = out['username'];
  const expiry = out['password_expiry_utc'];
  const expiryNumber =
    expiry !== undefined && /^\d{1,15}$/.test(expiry) ? Number(expiry) : undefined;
  const refresh = out['oauth_refresh_token'];
  const path = out['path'] ?? fallback.path;
  return {
    protocol: out['protocol'] ?? fallback.protocol,
    host: out['host'] ?? fallback.host,
    ...(path === undefined || path === '' ? {} : { path }),
    ...(username === undefined ? {} : { username }),
    password: secret(password),
    ...(expiryNumber === undefined ? {} : { passwordExpiryUtc: expiryNumber }),
    ...(refresh === undefined || refresh === '' ? {} : { oauthRefreshToken: secret(refresh) }),
  };
}

/** `protocol://host`, the unit credentials are remembered per. */
export const hostKey = (c: { readonly protocol: string; readonly host: string }): string =>
  `${c.protocol}://${c.host}`;
