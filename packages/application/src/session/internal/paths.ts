/**
 * Native path normalisation shared by the path classifier and the fingerprints.
 */

const windowsRoot = /^(?:[A-Za-z]:[\\/]|\\\\)/;

/** A path with unified separators (`text`, case kept) and its comparison key. */
export interface NormalPath {
  readonly text: string;
  /** `text`, lower-cased for Windows paths (case-insensitive file systems). */
  readonly key: string;
}

/** Whether `path` is a Windows drive (`C:\`, `C:/`) or UNC (`\\server`) path. */
export function isWindowsPath(path: string): boolean {
  return windowsRoot.test(path);
}

/**
 * Unifies separators to `/` for Windows paths, collapses duplicate separators (keeping a UNC
 * prefix) and drops a trailing separator. POSIX backslashes are file name characters and kept.
 */
export function normalisePath(path: string): NormalPath {
  const windows = isWindowsPath(path);
  let p = windows ? path.replaceAll('\\', '/') : path;
  const unc = windows && p.startsWith('//');
  p = p.replace(/\/{2,}/g, '/');
  if (unc) p = `/${p}`;
  if (p.length > 1) p = p.replace(/\/+$/, '');
  return { text: p, key: windows ? p.toLowerCase() : p };
}

/** The comparison key of a native path (see {@link normalisePath}). */
export function pathKey(path: string): string {
  return normalisePath(path).key;
}

/** `path` relative to the root key `rootKey` ('' for the root, case kept), else `undefined`. */
export function relativeTo(rootKey: string, path: NormalPath): string | undefined {
  if (path.key === rootKey) return '';
  const prefix = rootKey.endsWith('/') ? rootKey : `${rootKey}/`;
  if (!path.key.startsWith(prefix)) return undefined;
  return path.text.slice(prefix.length);
}
