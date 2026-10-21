import { invariant, ok, type Brand, type Result } from '@git-averse/kernel';

import { hasControlChar, invalidArgument } from './errors.js';

/** A native, absolute file system path (POSIX or Windows style). */
export type RepoPath = Brand<string, 'RepoPath'>;

/** A path relative to a worktree root: forward slashes, no `.`/`..` segments, never absolute. */
export type RepoRelativePath = Brand<string, 'RepoRelativePath'>;

const windowsDrive = /^[A-Za-z]:[\\/]/;
const uncPath = /^\\\\[^\\/]+[\\/][^\\/]+/;

function isWindowsStyle(p: string): boolean {
  return windowsDrive.test(p) || uncPath.test(p);
}

/**
 * Parses an absolute native path. Accepts POSIX (`/a/b`), drive (`C:\a`, `C:/a`) and UNC
 * (`\\server\share`) forms.
 *
 * @returns Err with InvalidArgument when empty, relative, or containing NUL.
 */
export function parseRepoPath(s: string): Result<RepoPath> {
  if (s.includes('\0')) {
    return invalidArgument('error.repoPath.nul', 'A path must not contain NUL.', s);
  }
  if (!s.startsWith('/') && !isWindowsStyle(s)) {
    return invalidArgument('error.repoPath.notAbsolute', 'A repository path must be absolute.', s);
  }
  // Absolute and NUL-free is the RepoPath invariant.
  return ok(s as RepoPath);
}

/** Test-only counterpart of {@link parseRepoPath}; throws on invalid input. */
export function unsafeRepoPath(s: string): RepoPath {
  const r = parseRepoPath(s);
  invariant(r.ok, `unsafeRepoPath: invalid path ${JSON.stringify(s)}`);
  return r.value;
}

/** Options for {@link parseRepoRelativePath}. */
export interface ParseRepoRelativePathOptions {
  /**
   * Input comes from a Windows path: `\` is a separator and a drive prefix (`C:`) is rejected.
   * On POSIX a backslash is an ordinary file name character and is kept as is.
   */
  readonly windows?: boolean;
  /** Apply Unicode NFC normalisation (file names read from a file system, e.g. macOS NFD). */
  readonly nfc?: boolean;
}

/**
 * Normalises and validates a worktree-relative path: converts separators (Windows input), drops
 * `.` segments, empty segments and a trailing `/`. Idempotent: parsing a result returns it.
 *
 * @returns Err with InvalidArgument when the path is empty (or only `.`), absolute, has a `..`
 *   segment, or contains NUL.
 */
export function parseRepoRelativePath(
  s: string,
  o: ParseRepoRelativePathOptions = {},
): Result<RepoRelativePath> {
  if (s.includes('\0')) {
    return invalidArgument('error.repoRelativePath.nul', 'A path must not contain NUL.', s);
  }
  const windows = o.windows === true;
  let text = windows ? s.replaceAll('\\', '/') : s;
  if (windows && /^[A-Za-z]:/.test(text)) {
    return invalidArgument('error.repoRelativePath.absolute', 'A path must be relative.', s);
  }
  if (text.startsWith('/')) {
    return invalidArgument('error.repoRelativePath.absolute', 'A path must be relative.', s);
  }
  if (o.nfc === true) text = text.normalize('NFC');
  const segments: string[] = [];
  for (const seg of text.split('/')) {
    if (seg === '..') {
      return invalidArgument(
        'error.repoRelativePath.dotdot',
        'A path must not contain ".." segments.',
        s,
      );
    }
    if (seg !== '' && seg !== '.') segments.push(seg);
  }
  if (segments.length === 0) {
    return invalidArgument('error.repoRelativePath.empty', 'A path must not be empty.', s);
  }
  // Segments are non-empty, free of '.', '..' and NUL, joined with '/': the RepoRelativePath invariant.
  return ok(segments.join('/') as RepoRelativePath);
}

/** Test-only counterpart of {@link parseRepoRelativePath}; throws on invalid input. */
export function unsafeRepoRelativePath(s: string): RepoRelativePath {
  const r = parseRepoRelativePath(s);
  invariant(r.ok, `unsafeRepoRelativePath: invalid path ${JSON.stringify(s)}`);
  return r.value;
}

/**
 * Joins a worktree root and a relative path into a native path, using the root's own separator:
 * `\` when the root contains one (`C:\repo`, `\\server\share`), otherwise `/` (POSIX roots and
 * the forward-slash form git itself reports on Windows, e.g. `C:/repo` from `rev-parse
 * --show-toplevel`), so the result never mixes separator styles. Never produces a doubled
 * separator.
 */
export function joinRepoPath(base: RepoPath, rel: RepoRelativePath): RepoPath {
  const win = isWindowsStyle(base);
  const backslash = win && base.includes('\\');
  const trimmed = base.replace(win ? /[\\/]+$/ : /\/+$/, '');
  const tail = backslash ? rel.replaceAll('/', '\\') : rel;
  // A '/' root trims to '' and still yields '/<rel>'; otherwise base stays absolute.
  return `${trimmed}${backslash ? '\\' : '/'}${tail}` as RepoPath;
}

/** Opaque identifier of an open repository (stable per common git dir). */
export type RepoId = Brand<string, 'RepoId'>;

/**
 * Parses a repository id: non-empty, no control characters, no whitespace.
 *
 * @returns Err with InvalidArgument otherwise.
 */
export function parseRepoId(s: string): Result<RepoId> {
  if (s.length === 0 || /\s/.test(s) || hasControlChar(s)) {
    return invalidArgument(
      'error.repoId.invalid',
      'A repository id must be non-empty without whitespace.',
      s,
    );
  }
  // Checked above: the RepoId invariant.
  return ok(s as RepoId);
}

/** Test-only counterpart of {@link parseRepoId}; throws on invalid input. */
export function unsafeRepoId(s: string): RepoId {
  const r = parseRepoId(s);
  invariant(r.ok, `unsafeRepoId: invalid id ${JSON.stringify(s)}`);
  return r.value;
}
