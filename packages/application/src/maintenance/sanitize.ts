/**
 * Turns arbitrary runtime data into JSON-safe, redacted, bounded data for the diagnostics
 * bundle: secrets and credential URLs are redacted (kernel `redact`), the user's home directory
 * becomes `~`, long strings, wide arrays and deep objects are cut, cycles and exotic values are
 * replaced by markers. Pure; never throws.
 */
import { REDACTED, redact } from '@git-averse/kernel';

/** Token formats that are credentials wherever they appear in text. */
const knownTokens =
  /\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{16,}|xox[abprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{5,})/g;
/** `password=...`, `token: ...` and similar assignments in log lines. */
const credentialAssignment =
  /\b((?:access[_-]?|refresh[_-]?|auth[_-]?)?token|password|passwd|passphrase|secret|api[_-]?key)(\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,;&]+)/gi;

/**
 * Redacts credentials inside free text: the kernel's patterns (registered secrets, URL
 * userinfo, credential query parameters, `Authorization` headers) plus well-known token formats
 * and `password=...` style assignments, which diagnostics shared outside the machine must not
 * carry.
 */
export function redactString(s: string): string {
  const r = redact(s);
  const text = typeof r === 'string' ? r : REDACTED;
  return text
    .replace(knownTokens, REDACTED)
    .replace(credentialAssignment, (_m, k: string, sep: string) => `${k}${sep}${REDACTED}`);
}

/** Limits applied by {@link sanitize}. */
export interface SanitizeLimits {
  readonly maxString: number;
  readonly maxArray: number;
  readonly maxKeys: number;
  readonly maxDepth: number;
  /** Total containers visited (bounds shared-reference blow-up). */
  readonly maxNodes: number;
}

/** Defaults: generous for logs, small enough to keep a bundle shareable. */
export const defaultSanitizeLimits: SanitizeLimits = {
  maxString: 2000,
  maxArray: 200,
  maxKeys: 100,
  maxDepth: 8,
  maxNodes: 50_000,
};

/** A value after sanitising. */
export type Safe =
  string | number | boolean | null | readonly Safe[] | { readonly [k: string]: Safe };

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * A function replacing `home` (and its forward/backslash spellings) by `~` in text. Matches on
 * a path boundary only (`/home/a` does not match `/home/ab`).
 */
export function homeScrubber(home: string | undefined): (s: string) => string {
  if (home === undefined) return (s) => s;
  const trimmed = home.replace(/[\\/]+$/, '');
  if (trimmed.length < 2) return (s) => s;
  const variants = new Set([trimmed, trimmed.replace(/\\/g, '/'), trimmed.replace(/\//g, '\\')]);
  const re = new RegExp(
    `(?:${[...variants].map(escapeRegExp).join('|')})(?=$|[\\\\/\\s"'\`:;,)\\]])`,
    /^[A-Za-z]:|\\/.test(trimmed) ? 'gi' : 'g',
  );
  return (s) => s.replace(re, '~');
}

/** Cuts `s` to `max` UTF-16 units without splitting a surrogate pair. */
export function truncate(s: string, max: number): string {
  if (s.length <= max) return s;
  let end = max;
  const c = s.charCodeAt(end - 1);
  if (c >= 0xd800 && c <= 0xdbff) end--;
  return `${s.slice(0, end)}… [+${s.length - end} chars]`;
}

/** Sanitises `value` (see the module comment). */
export function sanitize(
  value: unknown,
  o: { readonly home?: string | undefined; readonly limits?: Partial<SanitizeLimits> } = {},
): Safe {
  const limits = { ...defaultSanitizeLimits, ...o.limits };
  const scrub = homeScrubber(o.home);
  const text = (s: string): string => truncate(scrub(redactString(s)), limits.maxString);
  const seen = new WeakSet();
  let nodes = 0;
  const walk = (v: unknown, depth: number): Safe => {
    switch (typeof v) {
      case 'string':
        return text(v);
      case 'number':
        // `-0` would not survive JSON (it serialises as `0`).
        return Number.isFinite(v) ? (v === 0 ? 0 : v) : String(v);
      case 'boolean':
        return v;
      case 'bigint':
        return v.toString();
      case 'undefined':
      case 'function':
      case 'symbol':
        return null;
      case 'object':
        break;
    }
    if (v === null) return null;
    const obj = v;
    if (seen.has(obj)) return '[Circular]';
    if (++nodes > limits.maxNodes) return '[Truncated: too large]';
    if (depth >= limits.maxDepth) return '[Truncated: too deep]';
    if (obj instanceof Error) {
      return { name: text(obj.name), message: text(obj.message) };
    }
    if (obj instanceof Uint8Array) return `[${obj.byteLength} bytes]`;
    if (obj instanceof Date) return Number.isNaN(obj.getTime()) ? null : obj.toISOString();
    seen.add(obj);
    try {
      if (Array.isArray(obj)) {
        const out: Safe[] = obj.slice(0, limits.maxArray).map((x) => walk(x, depth + 1));
        if (obj.length > limits.maxArray) out.push(`[+${obj.length - limits.maxArray} more]`);
        return out;
      }
      const out: Record<string, Safe> = {};
      let n = 0;
      for (const [k, x] of Object.entries(obj)) {
        if (++n > limits.maxKeys) {
          out['…'] = `[+more keys]`;
          break;
        }
        // `__proto__` as an own key would otherwise rewrite the prototype of `out`.
        Object.defineProperty(out, text(k), {
          value: walk(x, depth + 1),
          enumerable: true,
          writable: true,
          configurable: true,
        });
      }
      return out;
    } finally {
      seen.delete(obj);
    }
  };
  // Key-based redaction (`token`, `password`, ...) first; walking then bounds and scrubs text.
  let pre: unknown;
  try {
    pre = redact(value);
  } catch {
    pre = '[unserializable]';
  }
  try {
    return walk(pre, 0);
  } catch {
    return '[unserializable]';
  }
}
