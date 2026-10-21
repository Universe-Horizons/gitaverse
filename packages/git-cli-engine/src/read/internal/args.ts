/** Validation of port arguments that the command builder cannot check (counts, keys, patterns). */
import type { Result } from '@git-averse/kernel';

import { engineErr } from './context.js';

/** Err with `InvalidArgument` unless `n` is absent or a non-negative safe integer. */
export function validCount(name: string, n: number | undefined): Result<never> | undefined {
  if (n === undefined) return undefined;
  if (!Number.isSafeInteger(n) || n < 0) {
    return engineErr('InvalidArgument', 'count', '{name} must be a non-negative integer.', {
      name,
    });
  }
  return undefined;
}

/** Err with `InvalidArgument` unless `t` is absent or an integer number of Unix seconds. */
export function validTime(name: string, t: number | undefined): Result<never> | undefined {
  if (t === undefined) return undefined;
  if (!Number.isSafeInteger(t)) {
    return engineErr('InvalidArgument', 'time', '{name} must be whole Unix seconds.', { name });
  }
  return undefined;
}

/** True when `s` contains NUL or another ASCII control character (TAB included). */
export function hasControlChar(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** Err with `InvalidArgument` for a positional pattern starting with `-` or with control chars. */
export function validPattern(kind: string, p: string): Result<never> | undefined {
  if (typeof p !== 'string' || p === '' || p.startsWith('-') || hasControlChar(p)) {
    return engineErr('InvalidArgument', 'pattern', 'The {kind} "{pattern}" is not allowed.', {
      kind,
      pattern: typeof p === 'string' ? p.slice(0, 200) : '',
    });
  }
  return undefined;
}

const sectionPattern = /^[A-Za-z0-9-]+$/;
const namePattern = /^[A-Za-z][A-Za-z0-9-]*$/;

/**
 * Err with `InvalidArgument` unless `key` is `section[.subsection].name` as git accepts it:
 * alphanumeric/`-` section, a subsection without NUL or newline, a name starting with a letter.
 * Keys starting with `-` or containing control characters are always refused.
 */
export function validConfigKey(key: string): Result<never> | undefined {
  const bad = (): Result<never> =>
    engineErr('InvalidArgument', 'configKey', 'The configuration key "{key}" is not valid.', {
      key: typeof key === 'string' ? key.slice(0, 200) : '',
    });
  if (typeof key !== 'string' || key.startsWith('-') || hasControlChar(key)) return bad();
  const first = key.indexOf('.');
  const last = key.lastIndexOf('.');
  if (first <= 0 || last === key.length - 1) return bad();
  if (!sectionPattern.test(key.slice(0, first))) return bad();
  if (!namePattern.test(key.slice(last + 1))) return bad();
  return undefined;
}

/** Escapes the metacharacters of a POSIX extended regular expression (for fixed-string search). */
export function escapeEre(text: string): string {
  return text.replace(/[\\.[\]()*+?{}|^$]/g, (c) => `\\${c}`);
}
