/**
 * Path handling of the working-file service: native or absolute input becomes a
 * repository-relative path, anything that could reach outside the worktree or into git's own
 * directories is refused, and symbolic links are resolved before any read or write.
 */
import {
  joinRepoPath,
  parseRepoRelativePath,
  type RepoPath,
  type RepoRelativePath,
} from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import { filesFail } from './support.js';

/** A path inside a worktree. */
export interface WorktreePath {
  readonly root: RepoPath;
  /** Repository-relative, forward slashes. */
  readonly rel: RepoRelativePath;
  /** Native absolute path (the root's own separator style). */
  readonly abs: RepoPath;
  /** Whether the worktree root is a Windows path (case-insensitive names, `\`). */
  readonly windows: boolean;
}

function isWindowsRoot(p: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(p) || p.startsWith('\\\\');
}

function isAbsoluteInput(p: string): boolean {
  return p.startsWith('/') || isWindowsRoot(p);
}

/** `.git` in any spelling git itself treats as its directory (NTFS short name, trailing dots). */
function isGitDirName(segment: string): boolean {
  const s = segment.replace(/[. ]+$/, '').toLowerCase();
  return s === '.git' || s === 'git~1';
}

const windowsReserved = /^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\..*)?$/i;
// eslint-disable-next-line no-control-regex -- control characters are exactly what is refused
const windowsInvalid = /[<>:"|?*\u0000-\u001f]/;

function windowsProblem(segment: string): boolean {
  return windowsInvalid.test(segment) || /[. ]$/.test(segment) || windowsReserved.test(segment);
}

const outside = (input: string): Result<never> =>
  filesFail('InvalidArgument', 'path.outside', 'The path is outside the worktree.', {
    path: input,
  });

/**
 * Resolves `input` (relative, native absolute, or with Windows separators on a Windows
 * worktree) to a file path inside `root`.
 *
 * @returns Err with `InvalidArgument` for an empty path, NUL, `..` segments, absolute paths
 * outside the worktree, the worktree itself, a trailing separator (a directory), any `.git`
 * segment, and (on Windows worktrees) names Windows cannot hold.
 */
export function resolveWorktreePath(root: RepoPath | null, input: string): Result<WorktreePath> {
  if (root === null) {
    return filesFail('PreconditionFailed', 'bareRepository', 'The repository has no worktree.');
  }
  const windows = isWindowsRoot(root);
  let s = windows ? input.replace(/\\/g, '/') : input;
  if (s === '' || input.includes('\0')) {
    return filesFail('InvalidArgument', 'path.invalid', 'Not a path inside the worktree.', {
      path: input,
    });
  }
  if (isAbsoluteInput(s) || (windows && isAbsoluteInput(input))) {
    const base = (windows ? root.replace(/\\/g, '/') : root).replace(/\/+$/, '');
    const same = (a: string, b: string): boolean =>
      windows ? a.toLowerCase() === b.toLowerCase() : a === b;
    if (
      !same(s.slice(0, base.length), base) ||
      (s.length > base.length && s[base.length] !== '/')
    ) {
      return outside(input);
    }
    s = s.slice(base.length).replace(/^\/+/, '');
  }
  if (s.endsWith('/')) {
    return filesFail('InvalidArgument', 'path.directory', 'The path names a directory.', {
      path: input,
    });
  }
  const parsed = parseRepoRelativePath(s, windows ? { windows: true } : {});
  if (!parsed.ok) {
    return filesFail('InvalidArgument', 'path.invalid', 'Not a path inside the worktree.', {
      path: input,
    });
  }
  const segments = parsed.value.split('/');
  if (segments.some(isGitDirName)) {
    return filesFail('InvalidArgument', 'path.gitDir', 'Files inside .git cannot be accessed.', {
      path: input,
    });
  }
  if (windows && segments.some(windowsProblem)) {
    return filesFail('InvalidArgument', 'path.windowsName', 'The name is not valid on Windows.', {
      path: input,
    });
  }
  return ok({ root, rel: parsed.value, abs: joinRepoPath(root, parsed.value), windows });
}

function parentOf(path: string): string {
  const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  return cut <= 0 ? path.slice(0, cut + 1) : path.slice(0, cut);
}

function baseOf(path: string): string {
  return path.slice(Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1);
}

function normalizeForCompare(p: string, windows: boolean): string {
  const unified = windows ? p.replace(/\\/g, '/').toLowerCase() : p;
  return unified.length > 1 ? unified.replace(/\/+$/, '') : unified;
}

function isWithin(real: string, rootReal: string, windows: boolean): boolean {
  const r = normalizeForCompare(real, windows);
  const root = normalizeForCompare(rootReal, windows);
  if (r === root) return true;
  return r.startsWith(root.endsWith('/') ? root : `${root}/`);
}

const escapes = (p: WorktreePath) =>
  filesFail('InvalidArgument', 'path.escape', 'The path leads outside the worktree.', {
    path: p.rel,
  });

/** What {@link locate} found at the path. */
export interface Located {
  /** The path exists (after following links). */
  readonly exists: boolean;
  /** The final component is a symbolic link (to somewhere inside the worktree). */
  readonly symlink: boolean;
  /** Directories missing between the worktree and the file, outermost first (repo-relative). */
  readonly missingDirs: readonly string[];
}

/**
 * Checks that the file (or, when it does not exist, its closest existing ancestor) resolves
 * inside the worktree once symbolic links are followed, and reports whether the final component
 * is a link and which directories are missing.
 *
 * Races (a link swapped between this check and the access) are not closed here: the check runs
 * inside the repository write lock, and a process that can swap links in the worktree can
 * change the file itself.
 *
 * @returns Err with `InvalidArgument` (`files.path.escape`) when the target resolves outside.
 */
export async function locate(
  fs: FileSystemPort,
  p: WorktreePath,
  o?: CallOptions,
): AsyncResult<Located> {
  const rootReal = await fs.realpath(p.root, o);
  if (!rootReal.ok) return rootReal;
  const real = await fs.realpath(p.abs, o);
  if (real.ok) {
    if (!isWithin(real.value, rootReal.value, p.windows)) return escapes(p);
    const parentReal = await fs.realpath(parentOf(p.abs), o);
    if (!parentReal.ok) return parentReal;
    const direct = joinReal(parentReal.value, baseOf(p.abs));
    const exact =
      normalizeForCompare(direct, p.windows) === normalizeForCompare(real.value, p.windows);
    // A case-only difference is either a case-insensitive file system answering with the
    // on-disk spelling, or (case-sensitive) a link such as `readme.md -> README.md`: the
    // directory listing tells them apart.
    const symlink = exact
      ? false
      : direct.toLowerCase() !== real.value.toLowerCase() || (await isLinkEntry(fs, p, o));
    return ok({ exists: true, symlink, missingDirs: [] });
  }
  if (real.error.code !== 'NotFound') return real;
  // Missing target (or a dangling link): walk up to the closest existing ancestor. The worktree
  // root itself exists (its realpath succeeded above) and is inside itself.
  const segments = p.rel.split('/');
  const parentIndex = segments.length - 1;
  const missing: string[] = [];
  const finish = async (k: number): AsyncResult<Located> => {
    // A dangling symbolic link as the final component is neither a file nor free to create.
    if (k === parentIndex && (await isLinkEntry(fs, p, o))) return escapes(p);
    return ok({ exists: false, symlink: false, missingDirs: missing });
  };
  for (let k = parentIndex; k >= 1; k--) {
    const rel = segments.slice(0, k).join('/');
    // A prefix of a validated relative path is a valid relative path.
    const dir = joinRepoPath(p.root, rel as RepoRelativePath);
    const st = await fs.stat(dir, o);
    if (!st.ok) return st;
    if (st.value === null) {
      missing.unshift(rel);
      continue;
    }
    const dirReal = await fs.realpath(dir, o);
    if (!dirReal.ok) return dirReal;
    if (!isWithin(dirReal.value, rootReal.value, p.windows)) return escapes(p);
    return finish(k);
  }
  return finish(0);
}

function joinReal(dir: string, name: string): string {
  return dir.endsWith('/') || dir.endsWith('\\') ? `${dir}${name}` : `${dir}/${name}`;
}

/**
 * True when the final component is listed in its directory as a symbolic link (for a missing
 * target: a link `stat` cannot follow).
 */
async function isLinkEntry(fs: FileSystemPort, p: WorktreePath, o?: CallOptions): Promise<boolean> {
  const entries = await fs.readDir(parentOf(p.abs), o);
  if (!entries.ok) return false;
  const name = baseOf(p.abs);
  return entries.value.some(
    (e) =>
      e.kind === 'symlink' &&
      (p.windows ? e.name.toLowerCase() === name.toLowerCase() : e.name === name),
  );
}
