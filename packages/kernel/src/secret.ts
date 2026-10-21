/**
 * `Secret` brand and `redact()`.
 *
 * A `Secret` is a plain string at runtime, so redaction needs to know its value: `secret()`
 * records every secret in a bounded, process-wide registry that `redact()` consults. Besides
 * registered secrets, `redact()` removes URL credentials (`scheme://user:pass@host`; a bare SSH
 * user name such as `ssh://git@host` is kept), credential
 * query parameters, `Authorization` / `Proxy-Authorization` header values and values stored under
 * credential-like object keys (`password`, `token`, `authorization`, ...).
 */
import type { Brand } from './assert.js';

/** A credential (token, password, askpass answer). Never logged, never put in argv. */
export type Secret = Brand<string, 'Secret'>;

/** What every redacted span is replaced with. */
export const REDACTED = '[REDACTED]';

/**
 * Upper bound on remembered secrets. Secrets are few (tokens, passwords, askpass answers); the
 * bound only protects against a caller minting secrets in a loop. The oldest are forgotten first.
 */
const MAX_SECRETS = 1024;
const MAX_DEPTH = 16;

/** Insertion-ordered so the oldest secret is evicted first; refreshed on re-registration. */
const registry = new Map<string, true>();
/** Snapshot of the registered secrets; rebuilt lazily after a registration. */
let secretList: readonly string[] | undefined;

/**
 * Brands `value` as a {@link Secret} and registers it so that `redact()` (and therefore
 * `AppError.create` and the logger) never emits it. The empty string is branded but not
 * registered: it cannot leak anything.
 */
export const secret = (value: string): Secret => {
  if (value.length > 0) {
    registry.delete(value);
    registry.set(value, true);
    if (registry.size > MAX_SECRETS) {
      const oldest = registry.keys().next();
      if (oldest.done !== true) registry.delete(oldest.value);
    }
    secretList = undefined;
  }
  // Brands are compile-time only; the runtime value is the original string.
  return value as Secret;
};

function registeredSecrets(): readonly string[] {
  secretList ??= [...registry.keys()];
  return secretList;
}

/**
 * Masks every occurrence of every registered secret, including overlapping ones: covered code
 * units are marked first and each maximal covered run becomes one marker. Hence no secret
 * can survive inside or across the unmasked fragments.
 */
function maskSecrets(text: string): string {
  let covered: Uint8Array | undefined;
  // Order does not matter: coverage is the union of every occurrence of every secret.
  for (const s of registeredSecrets()) {
    let from = text.indexOf(s);
    while (from !== -1) {
      covered ??= new Uint8Array(text.length);
      covered.fill(1, from, from + s.length);
      from = text.indexOf(s, from + 1);
    }
  }
  if (covered === undefined) return text;
  let out = '';
  let i = 0;
  while (i < text.length) {
    if (covered[i] === 1) {
      out += REDACTED;
      while (i < text.length && covered[i] === 1) i++;
    } else {
      const start = i;
      while (i < text.length && covered[i] !== 1) i++;
      out += text.slice(start, i);
    }
  }
  return out;
}

/** `scheme://userinfo@` — userinfo cannot contain `/ ? # @` or whitespace (RFC 3986 §3.2.1). */
const urlCredentials = /\b([a-z][a-z0-9+.-]*:\/\/)([^/?#@\s]+)@/gi;
/**
 * SSH-family schemes. Their bare user name (`ssh://git@host:7999/x`) is the login account, never a
 * credential (SSH has no token-as-user convention), so it is kept. A `user:password` pair is still
 * redacted, and every other scheme's userinfo is redacted whole, because hosts accept a token as
 * the user name (`https://<token>@host`).
 */
const sshSchemes = /^(?:ssh|git\+ssh|ssh\+git):\/\/$/i;

function redactUserinfo(_m: string, scheme: string, userinfo: string): string {
  if (sshSchemes.test(scheme) && !userinfo.includes(':')) return `${scheme}${userinfo}@`;
  return `${scheme}${REDACTED}@`;
}
/** Credential-bearing query parameters. */
const credentialQuery =
  /([?&](?:access_token|refresh_token|id_token|private_token|token|password|passwd|client_secret|api[_-]?key|key|sig|signature)=)[^&#\s]+/gi;
/** Header values; a well-known auth scheme (and its original spacing) is kept. */
const authorizationHeader =
  /\b((?:proxy-)?authorization[ \t]*[:=][ \t]*)((?:basic|bearer|token|digest|negotiate|ntlm|aws4-hmac-sha256)[ \t]+)?[^\r\n]*/gi;
/** Object keys whose values are credentials regardless of shape. */
const credentialKey =
  /^(?:authorization|proxy-authorization|password|passwd|passphrase|token|access_?token|refresh_?token|id_?token|private_?token|secret|client_?secret|cookie|set-cookie|api[-_]?key|private[-_]?key|credentials?)$/i;

/** Redacts one string: registered secrets first, then structural credential patterns. */
function redactString(text: string): string {
  return maskSecrets(text)
    .replace(urlCredentials, redactUserinfo)
    .replace(credentialQuery, `$1${REDACTED}`)
    .replace(
      authorizationHeader,
      (_m, prefix: string, scheme: string | undefined) => `${prefix}${scheme ?? ''}${REDACTED}`,
    );
}

function isPlainObject(value: object): value is Record<string, unknown> {
  const proto: unknown = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

function redactError(error: Error, depth: number, seen: WeakMap<object, unknown>): Error {
  const copy = new Error(redactString(error.message));
  seen.set(error, copy);
  copy.name = error.name;
  if (error.stack !== undefined) copy.stack = redactString(error.stack);
  for (const key of Object.keys(error)) {
    const value: unknown = Reflect.get(error, key);
    Reflect.set(copy, key, redactKeyed(key, value, depth + 1, seen));
  }
  const cause: unknown = Reflect.get(error, 'cause');
  if (cause !== undefined && !Object.keys(error).includes('cause')) {
    Reflect.set(copy, 'cause', redactValue(cause, depth + 1, seen));
  }
  return copy;
}

function redactKeyed(key: unknown, value: unknown, depth: number, seen: WeakMap<object, unknown>) {
  if (
    typeof key === 'string' &&
    credentialKey.test(key) &&
    value !== undefined &&
    value !== null &&
    value !== ''
  ) {
    return REDACTED;
  }
  return redactValue(value, depth, seen);
}

function redactValue(value: unknown, depth: number, seen: WeakMap<object, unknown>): unknown {
  if (typeof value === 'string') return redactString(value);
  if (typeof value !== 'object' || value === null) return value;
  const known = seen.get(value);
  if (known !== undefined) return known;
  if (depth >= MAX_DEPTH) return '[Truncated]';
  if (Array.isArray(value)) {
    const out: unknown[] = [];
    seen.set(value, out);
    for (const item of value) out.push(redactValue(item, depth + 1, seen));
    return out;
  }
  if (value instanceof Error) return redactError(value, depth, seen);
  if (value instanceof Map) {
    const out = new Map<unknown, unknown>();
    seen.set(value, out);
    for (const [k, v] of value) {
      out.set(redactValue(k, depth + 1, seen), redactKeyed(k, v, depth + 1, seen));
    }
    return out;
  }
  if (value instanceof Set) {
    const out = new Set<unknown>();
    seen.set(value, out);
    for (const v of value) out.add(redactValue(v, depth + 1, seen));
    return out;
  }
  if (isPlainObject(value)) {
    const out: Record<string, unknown> = {};
    seen.set(value, out);
    for (const key of Object.keys(value)) {
      out[key] = redactKeyed(key, value[key], depth + 1, seen);
    }
    return out;
  }
  // Class instances (signals, typed arrays, handles) are not data; they are passed through.
  return value;
}

/**
 * Returns a deep copy of `value` with credentials removed.
 *
 * Strings are scanned for registered secrets, URL userinfo, credential query parameters and
 * `Authorization` headers; plain objects, arrays, `Map`, `Set` and `Error` values are copied
 * recursively (cycles preserved, depth capped at 16) and credential-like keys are blanked.
 * Other objects are returned as they are. Never throws and never mutates its input.
 */
export const redact = (value: unknown): unknown => redactValue(value, 0, new WeakMap());

/** `redact` specialised to strings (internal; used by `AppError.create` and the logger). */
export const redactText = (text: string): string => redactString(text);
