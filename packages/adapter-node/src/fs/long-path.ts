/**
 * Windows long-path handling: Win32 APIs reject paths of `MAX_PATH` (260) characters or more
 * unless they carry the `\\?\` prefix (directories are limited to 248 so that an 8.3 file name
 * still fits). The prefix disables normalisation, so the path is normalised first.
 */
import { win32 } from 'node:path';

import type { Platform } from '@git-averse/ports';

/** Length from which the prefix is applied (directory limit: `MAX_PATH` minus 12). */
export const LONG_PATH_THRESHOLD = 248;

const verbatimPrefix = '\\\\?\\';
const devicePrefix = '\\\\.\\';
const uncVerbatimPrefix = '\\\\?\\UNC\\';

/**
 * The path to hand to Node's `fs` on `platform`: unchanged on POSIX and for short or
 * relative Windows paths; `\\?\C:\...` or `\\?\UNC\server\share\...` for long absolute ones.
 */
export function toNativePath(path: string, platform: Platform): string {
  if (platform !== 'win32') return path;
  if (path.startsWith(verbatimPrefix) || path.startsWith(devicePrefix)) return path;
  if (path.length < LONG_PATH_THRESHOLD || !win32.isAbsolute(path)) return path;
  const normalised = win32.normalize(path);
  // A drive-relative path such as `\foo` has no drive letter and cannot take the prefix.
  if (normalised.startsWith('\\\\')) return uncVerbatimPrefix + normalised.slice(2);
  if (/^[A-Za-z]:\\/.test(normalised)) return verbatimPrefix + normalised;
  return path;
}

/** Removes a `\\?\` prefix (as `realpath` returns it for prefixed input) on Windows. */
export function fromNativePath(path: string, platform: Platform): string {
  if (platform !== 'win32') return path;
  if (path.startsWith(uncVerbatimPrefix)) return `\\\\${path.slice(uncVerbatimPrefix.length)}`;
  if (path.startsWith(verbatimPrefix)) return path.slice(verbatimPrefix.length);
  return path;
}
