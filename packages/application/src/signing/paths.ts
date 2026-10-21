/** Native path helpers on strings (the core has no `node:path`). */
import type { Platform } from '@git-averse/ports';

/** Joins path segments with the platform separator. */
export function joinNative(platform: Platform, base: string, ...rest: readonly string[]): string {
  const sep = platform === 'win32' ? '\\' : '/';
  let out = base.replace(/[\\/]+$/, '');
  for (const r of rest) out += `${sep}${r}`;
  return out === '' ? sep : out;
}

/** True for `/x`, `C:\x`, `C:/x` and `\\server\share`. */
export function isAbsoluteNative(p: string): boolean {
  return p.startsWith('/') || p.startsWith('\\\\') || /^[A-Za-z]:[\\/]/.test(p);
}

/** The directory part of a native path (`/x` → `/`, `C:\x` → `C:\`, a bare name → `''`). */
export function parentDir(p: string): string {
  const i = Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\'));
  if (i < 0) return '';
  const root = i === 0 || /^[A-Za-z]:$/.test(p.slice(0, i));
  return root ? p.slice(0, i + 1) : p.slice(0, i);
}

/** Resolves a configured path: `~/x` against home, relative against `base`. */
export function resolveConfigured(
  platform: Platform,
  p: string,
  home: string,
  base: string,
): string {
  if (p === '~') return home;
  if (p.startsWith('~/') || p.startsWith('~\\')) return joinNative(platform, home, p.slice(2));
  return isAbsoluteNative(p) ? p : joinNative(platform, base, p);
}
