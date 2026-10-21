import { describe, expect, it } from 'vitest';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';

import { makeInfo } from './__fixtures__/harness.js';
import { PathClassifier } from './path-classifier.js';

const main = new PathClassifier(makeInfo());
const linked = new PathClassifier(
  makeInfo({ root: '/wt/a', gitDir: '/repo/.git/worktrees/a', commonDir: '/repo/.git' }),
);

describe('PathClassifier (main worktree)', () => {
  it.each([
    ['/repo/.git/HEAD', { area: 'head' }],
    ['/repo/.git/index', { area: 'index' }],
    ['/repo/.git/refs/heads/x', { area: 'refs', ref: 'refs/heads/x' }],
    [
      '/repo/.git/refs/heads/feature/deep/name',
      { area: 'refs', ref: 'refs/heads/feature/deep/name' },
    ],
    ['/repo/.git/refs/remotes/origin/main', { area: 'refs', ref: 'refs/remotes/origin/main' }],
    ['/repo/.git/refs/tags/v1.0.0', { area: 'refs', ref: 'refs/tags/v1.0.0' }],
    ['/repo/.git/refs/stash', { area: 'stash', ref: 'refs/stash' }],
    ['/repo/.git/refs', { area: 'refs' }],
    ['/repo/.git/refs/heads', { area: 'refs' }],
    ['/repo/.git/packed-refs', { area: 'refs' }],
    ['/repo/.git/reftable/tables.list', { area: 'refs' }],
    ['/repo/.git/reftable/0x000000000001-0x000000000002-abcd.ref', { area: 'refs' }],
    ['/repo/.git/reftable', { area: 'refs' }],
    ['/repo/.git/MERGE_HEAD', { area: 'opState' }],
    ['/repo/.git/CHERRY_PICK_HEAD', { area: 'opState' }],
    ['/repo/.git/REVERT_HEAD', { area: 'opState' }],
    ['/repo/.git/REBASE_HEAD', { area: 'opState' }],
    ['/repo/.git/BISECT_LOG', { area: 'opState' }],
    ['/repo/.git/rebase-merge', { area: 'opState' }],
    ['/repo/.git/rebase-merge/done', { area: 'opState' }],
    ['/repo/.git/rebase-apply/next', { area: 'opState' }],
    ['/repo/.git/sequencer/todo', { area: 'opState' }],
    ['/repo/.git/config', { area: 'config' }],
    ['/repo/.git/config.worktree', { area: 'config' }],
    ['/repo/.git/shallow', { area: 'objects' }],
    ['/repo/.git/info/exclude', { area: 'worktree' }],
    ['/repo/.git/info/sparse-checkout', { area: 'worktree' }],
    ['/repo/.git/worktrees/a/HEAD', { area: 'refs' }],
    ['/repo/src/a.ts', { area: 'worktree' }],
    ['/repo/dir with spaces/ünïcödé ✓.txt', { area: 'worktree' }],
    ['/repo/.gitignore', { area: 'worktree' }],
    ['/repo', { area: 'worktree' }],
    ['/repo//src///b.ts', { area: 'worktree' }],
    ['/repo/.git/refs/bisect/bad', { area: 'refs', ref: 'refs/bisect/bad' }],
  ])('%s', (path, expected) => {
    expect(main.classify(path)).toEqual(expected);
  });

  it.each([
    '/repo/.git/objects/ab/cdef0123',
    '/repo/.git/objects/pack/pack-1.pack',
    '/repo/.git/objects',
    '/repo/.git/logs/HEAD',
    '/repo/.git/logs/refs/heads/main',
    '/repo/.git/index.lock',
    '/repo/.git/HEAD.lock',
    '/repo/.git/refs/heads/main.lock',
    '/repo/.git/packed-refs.lock',
    '/repo/.git/config.lock',
    '/repo/.git/ORIG_HEAD',
    '/repo/.git/FETCH_HEAD',
    '/repo/.git/COMMIT_EDITMSG',
    '/repo/.git/hooks/pre-commit',
    '/repo/.git/modules/sub/HEAD',
    '/repo/.git/git-averse/journal',
    '/repo/.git/worktrees/a/index',
    '/repo/.git/worktrees/a',
    '/repo/.git/worktrees',
    '/repo/.git/info/attributes',
    '/repo/.git/config/odd',
    '/repo/.git/packed-refs/odd',
    '/repo/.git/shallow/odd',
    '/repo/.git',
    '/repo/.git/',
    '/elsewhere/file',
    '/repo2/file',
    '/rep',
  ])('%s is ignored', (path) => {
    expect(main.classify(path)).toBeNull();
  });

  it('reports a refs change without a name for an invalid ref file name', () => {
    expect(main.classify('/repo/.git/refs/heads/bad..name')).toEqual({ area: 'refs' });
  });
});

describe('PathClassifier (linked worktree)', () => {
  it.each([
    ['/repo/.git/worktrees/a/HEAD', { area: 'head' }],
    ['/repo/.git/worktrees/a/index', { area: 'index' }],
    ['/repo/.git/worktrees/a/MERGE_HEAD', { area: 'opState' }],
    ['/repo/.git/worktrees/a/rebase-merge/msgnum', { area: 'opState' }],
    ['/repo/.git/worktrees/a/config.worktree', { area: 'config' }],
    ['/repo/.git/worktrees/a/refs/bisect/good-1', { area: 'refs', ref: 'refs/bisect/good-1' }],
    ['/repo/.git/worktrees/b/HEAD', { area: 'refs' }],
    // The main worktree's HEAD: which branch is checked out there.
    ['/repo/.git/HEAD', { area: 'refs' }],
    ['/repo/.git/refs/heads/a', { area: 'refs', ref: 'refs/heads/a' }],
    ['/repo/.git/packed-refs', { area: 'refs' }],
    ['/repo/.git/config', { area: 'config' }],
    ['/wt/a/file.txt', { area: 'worktree' }],
  ])('%s', (path, expected) => {
    expect(linked.classify(path)).toEqual(expected);
  });

  it.each([
    // The main worktree's private files are not ours.
    '/repo/.git/HEAD.lock',
    '/repo/.git/index',
    '/repo/.git/MERGE_HEAD',
    '/repo/.git/worktrees/a/logs/HEAD',
    '/repo/.git/worktrees/a/index.lock',
    '/repo/.git/worktrees/a/gitdir',
    '/repo/.git/worktrees/a',
    '/wt/a/.git',
    '/repo/src/a.ts',
  ])('%s is ignored', (path) => {
    expect(linked.classify(path)).toBeNull();
  });
});

describe('PathClassifier (other layouts)', () => {
  it('handles Windows paths with either separator and any case', () => {
    const info: RepositoryInfo = {
      id: unsafeRepoId('w'),
      worktree: unsafeRepoPath('C:\\Users\\Me\\My Repo'),
      gitDir: unsafeRepoPath('C:\\Users\\Me\\My Repo\\.git'),
      commonDir: unsafeRepoPath('C:\\Users\\Me\\My Repo\\.git'),
      isBare: false,
      isShallow: false,
      objectFormat: 'sha1',
    };
    const c = new PathClassifier(info);
    expect(c.classify('C:\\Users\\Me\\My Repo\\.git\\HEAD')).toEqual({ area: 'head' });
    expect(c.classify('c:/users/me/my repo/.git/refs/heads/Feature')).toEqual({
      area: 'refs',
      ref: 'refs/heads/Feature',
    });
    expect(c.classify('C:\\Users\\Me\\My Repo\\src\\x.ts')).toEqual({ area: 'worktree' });
    expect(c.classify('C:\\Users\\Me\\My Repo\\.git\\objects\\ab\\cd')).toBeNull();
    expect(c.classify('D:\\Users\\Me\\My Repo\\x')).toBeNull();
  });

  it('handles UNC paths', () => {
    const info: RepositoryInfo = {
      id: unsafeRepoId('u'),
      worktree: unsafeRepoPath('\\\\server\\share\\repo'),
      gitDir: unsafeRepoPath('\\\\server\\share\\repo\\.git'),
      commonDir: unsafeRepoPath('\\\\server\\share\\repo\\.git'),
      isBare: false,
      isShallow: false,
      objectFormat: 'sha1',
    };
    const c = new PathClassifier(info);
    expect(c.classify('\\\\server\\share\\repo\\.git\\index')).toEqual({ area: 'index' });
    expect(c.classify('\\\\server\\share\\repo\\a.txt')).toEqual({ area: 'worktree' });
  });

  it('a bare repository has no worktree area', () => {
    const c = new PathClassifier(
      makeInfo({ root: '/srv/r.git', commonDir: '/srv/r.git', bare: true }),
    );
    expect(c.classify('/srv/r.git/HEAD')).toEqual({ area: 'head' });
    expect(c.classify('/srv/r.git/refs/heads/main')).toEqual({
      area: 'refs',
      ref: 'refs/heads/main',
    });
    expect(c.classify('/srv/other')).toBeNull();
  });

  it('a git dir outside the worktree (separate-git-dir) is still classified', () => {
    const c = new PathClassifier(makeInfo({ root: '/work', commonDir: '/store/repo.git' }));
    expect(c.classify('/store/repo.git/index')).toEqual({ area: 'index' });
    expect(c.classify('/work/a')).toEqual({ area: 'worktree' });
    expect(c.classify('/work/.git')).toBeNull();
  });

  it('a POSIX backslash is a file name character', () => {
    expect(main.classify('/repo/a\\b.txt')).toEqual({ area: 'worktree' });
  });
});
