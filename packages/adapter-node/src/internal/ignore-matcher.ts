/**
 * Ignore patterns for worktree watching, with the semantics `@parcel/watcher` applies natively:
 * patterns are relative to the watched root; a pattern without glob characters names a path
 * (and everything below it); `*` and `?` stay within one segment, `**` spans segments. A path is
 * ignored when it or any of its ancestors matches.
 */

const globChars = /[*?[\]{}]/;

/** Converts one glob to an anchored regular expression over `/`-separated relative paths. */
export function globToRegExp(glob: string): RegExp {
  let out = '';
  for (let i = 0; i < glob.length; i++) {
    const c = glob.charAt(i);
    if (c === '*') {
      if (glob.charAt(i + 1) === '*') {
        const slashAfter = glob.charAt(i + 2) === '/';
        out += slashAfter ? '(?:.*/)?' : '.*';
        i += slashAfter ? 2 : 1;
      } else {
        out += '[^/]*';
      }
    } else if (c === '?') {
      out += '[^/]';
    } else {
      out += c.replace(/[.+^${}()|[\]\\]/g, '\\$&');
    }
  }
  return new RegExp(`^${out}$`);
}

/** Normalises a relative pattern or path: forward slashes, no leading `./` or `/`, no trailing `/`. */
export function normaliseRelative(p: string): string {
  let s = p.replace(/\\/g, '/');
  while (s.startsWith('./')) s = s.slice(2);
  while (s.startsWith('/')) s = s.slice(1);
  while (s.endsWith('/')) s = s.slice(0, -1);
  return s;
}

/** A compiled ignore list. */
export interface IgnoreMatcher {
  /** True when `relative` (forward slashes) or one of its ancestors is ignored. */
  ignores(relative: string): boolean;
}

/** Compiles `patterns` (empty patterns are skipped). */
export function compileIgnore(patterns: readonly string[]): IgnoreMatcher {
  const exact = new Set<string>();
  const regexps: RegExp[] = [];
  for (const raw of patterns) {
    const p = normaliseRelative(raw);
    if (p === '') continue;
    if (globChars.test(p)) regexps.push(globToRegExp(p));
    else exact.add(p);
  }
  return {
    ignores(relative) {
      const rel = normaliseRelative(relative);
      if (rel === '') return false;
      let prefix = '';
      for (const segment of rel.split('/')) {
        prefix = prefix === '' ? segment : `${prefix}/${segment}`;
        if (exact.has(prefix)) return true;
        for (const re of regexps) if (re.test(prefix)) return true;
      }
      return false;
    },
  };
}
