/**
 * Path input of the services: native or absolute paths (Windows backslashes, drive letters,
 * paths inside the worktree) become the repository-relative forward-slash form commands take.
 */
import type { RepositoryInfo } from '@git-averse/domain';
import { ok, type Result } from '@git-averse/kernel';

import { isRelativePath, localFail } from './support.js';

function isWindowsPath(p: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(p) || p.startsWith('\\\\');
}

function isAbsolute(p: string): boolean {
  return p.startsWith('/') || isWindowsPath(p);
}

/**
 * Converts `input` to a repository-relative path of `info`'s worktree. On a Windows worktree
 * backslashes are separators and absolute paths compare case-insensitively.
 *
 * @returns Err with `InvalidArgument` for paths outside the worktree, the worktree itself,
 * `..` segments, NUL or empty input.
 */
export function toRepoRelative(
  info: Pick<RepositoryInfo, 'worktree'>,
  input: string,
): Result<string> {
  const root = info.worktree;
  const windows = root !== null && isWindowsPath(root);
  let s = windows ? input.replace(/\\/g, '/') : input;
  if (isAbsolute(s) || (windows && isAbsolute(input))) {
    if (root === null) {
      return localFail('InvalidArgument', 'path.outside', 'The path is outside the worktree.', {
        path: input,
      });
    }
    const base = (windows ? root.replace(/\\/g, '/') : root).replace(/\/+$/, '');
    const same = (a: string, b: string): boolean =>
      windows ? a.toLowerCase() === b.toLowerCase() : a === b;
    const head = s.slice(0, base.length);
    if (!same(head, base) || (s.length > base.length && s[base.length] !== '/')) {
      return localFail('InvalidArgument', 'path.outside', 'The path is outside the worktree.', {
        path: input,
      });
    }
    s = s.slice(base.length).replace(/^\/+/, '');
  }
  if (s.startsWith('./')) s = s.slice(2);
  if (!isRelativePath(s)) {
    return localFail('InvalidArgument', 'path.invalid', 'Not a path inside the worktree.', {
      path: input,
    });
  }
  return ok(s);
}

/** {@link toRepoRelative} over a list (`'all'` stays `'all'`). */
export function toRepoRelativeList(
  info: Pick<RepositoryInfo, 'worktree'>,
  inputs: readonly string[] | 'all',
): Result<readonly string[] | 'all'> {
  if (inputs === 'all') return ok('all');
  const out: string[] = [];
  for (const i of inputs) {
    const r = toRepoRelative(info, i);
    if (!r.ok) return r;
    out.push(r.value);
  }
  return ok(out);
}
