/** Minimal cross-platform path helpers: the core has no `node:path` (coding-standards §1). */
import type { Platform } from '@git-averse/ports';

/** The path separator of `platform`. */
export function separatorOf(platform: Platform): '/' | '\\' {
  return platform === 'win32' ? '\\' : '/';
}

/** Joins segments with the platform separator, avoiding doubled separators. Segments are not normalised. */
export function joinPath(platform: Platform, ...segments: readonly string[]): string {
  const sep = separatorOf(platform);
  let out = '';
  for (const raw of segments) {
    if (raw === '') continue;
    if (out === '') {
      out = raw;
      continue;
    }
    const left = out.endsWith('/') || out.endsWith('\\') ? out.slice(0, -1) : out;
    const right = raw.replace(/^[\\/]+/, '');
    out = `${left}${sep}${right}`;
  }
  return out;
}

/** True for a path that is absolute on `platform` (POSIX root, drive letter or UNC). */
export function isAbsolutePath(platform: Platform, path: string): boolean {
  if (platform === 'win32') return /^[A-Za-z]:[\\/]/.test(path) || /^\\\\[^\\]/.test(path);
  return path.startsWith('/');
}

/**
 * Entries of a `PATH`-like list: empty entries are skipped and, on Windows, surrounding double
 * quotes are removed (`PATH` entries may be quoted).
 */
export function splitPathList(value: string | undefined, separator: ':' | ';'): readonly string[] {
  if (value === undefined) return [];
  const out: string[] = [];
  for (const part of value.split(separator)) {
    const entry = separator === ';' ? part.trim().replace(/^"(.*)"$/, '$1') : part;
    if (entry !== '') out.push(entry);
  }
  return out;
}

/**
 * True for a Windows batch file (`.cmd`, `.bat`). Such files can only be started through
 * `cmd.exe`, whose argument parsing makes them unsafe for untrusted arguments (and Node refuses
 * to spawn them without a shell), so tools are never launched through them.
 */
export function isBatchFile(path: string): boolean {
  return /\.(?:cmd|bat)$/i.test(path);
}
