/** Small helpers of integration-core: errors, encodings, signals, host names. */
import {
  AppError,
  abortReason,
  err,
  type ErrorCode,
  type ErrorDetails,
  type Result,
} from '@git-averse/kernel';

/** An integration error (redacted by `AppError.create`). */
export function integrationError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
  retryable?: boolean,
): AppError {
  return AppError.create({
    code,
    message: { key: `integration.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
    ...(retryable === undefined ? {} : { retryable }),
  });
}

/** `err(integrationError(...))`. */
export function integrationFail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
  retryable?: boolean,
): Result<T> {
  return err(integrationError(code, key, fallback, details, retryable));
}

/** `Err(Cancelled | Timeout)` for an aborted signal, `undefined` otherwise. */
export function abortedResult(signal: AbortSignal | undefined): Result<never> | undefined {
  if (signal?.aborted !== true) return undefined;
  return err(abortReason(signal));
}

const base64urlAlphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';

/** Base64url without padding (RFC 4648 §5), as PKCE and `state` need. */
export function base64url(bytes: Uint8Array): string {
  let out = '';
  let i = 0;
  for (; i + 2 < bytes.length; i += 3) {
    const n = ((bytes[i] ?? 0) << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
    out +=
      base64urlAlphabet.charAt((n >>> 18) & 63) +
      base64urlAlphabet.charAt((n >>> 12) & 63) +
      base64urlAlphabet.charAt((n >>> 6) & 63) +
      base64urlAlphabet.charAt(n & 63);
  }
  const rest = bytes.length - i;
  if (rest === 1) {
    const n = (bytes[i] ?? 0) << 16;
    out += base64urlAlphabet.charAt((n >>> 18) & 63) + base64urlAlphabet.charAt((n >>> 12) & 63);
  } else if (rest === 2) {
    const n = ((bytes[i] ?? 0) << 16) | ((bytes[i + 1] ?? 0) << 8);
    out +=
      base64urlAlphabet.charAt((n >>> 18) & 63) +
      base64urlAlphabet.charAt((n >>> 12) & 63) +
      base64urlAlphabet.charAt((n >>> 6) & 63);
  }
  return out;
}

/** `application/x-www-form-urlencoded` body (spaces as `%20`, which every server accepts). */
export function formEncode(fields: Readonly<Record<string, string>>): string {
  return Object.entries(fields)
    .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
    .join('&');
}

/** Parses a form-encoded body; malformed escapes keep the raw text. */
export function formDecode(text: string): Record<string, string> {
  // A Map first: a server-sent `__proto__` key must stay a plain key.
  const out = new Map<string, string>();
  for (const part of text.split('&')) {
    if (part.length === 0) continue;
    const eq = part.indexOf('=');
    const rawKey = eq < 0 ? part : part.slice(0, eq);
    const rawValue = eq < 0 ? '' : part.slice(eq + 1);
    const key = safeDecode(rawKey.replace(/\+/g, ' '));
    if (!out.has(key)) out.set(key, safeDecode(rawValue.replace(/\+/g, ' ')));
  }
  return Object.fromEntries(out);
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    // A malformed %-escape: keep the text as it came (it is only compared, never executed).
    return s;
  }
}

/**
 * Normalises a host for comparisons: lower case, no trailing dot, IPv6 brackets kept, default
 * ports (`:443`, `:80`, `:22`) removed.
 */
export function normalizeHost(host: string): string {
  let h = host.trim().toLowerCase();
  if (h.endsWith('.')) h = h.slice(0, -1);
  h = h.replace(/\.(?=:\d+$)/, '');
  return h.replace(/:(?:443|80|22)$/, '');
}

/** The host without `:port`. */
export function hostName(host: string): string {
  if (host.startsWith('[')) {
    const close = host.indexOf(']');
    return close < 0 ? host : host.slice(0, close + 1);
  }
  const colon = host.lastIndexOf(':');
  return colon < 0 ? host : host.slice(0, colon);
}

/** Whether `s` contains a C0 control character or DEL. */
export function hasControlChar(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** Case-insensitive string equality (owners and logins are case-insensitive on every provider). */
export function sameText(a: string, b: string): boolean {
  return a.toLowerCase() === b.toLowerCase();
}
