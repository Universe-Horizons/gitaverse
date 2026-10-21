/** Contract of {@link WorktreePort} (ADR-0003 layer C). */
import { mkdtemp, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { onTestFinished, expect, it } from 'vitest';

import { unsafeRepoPath, type RepoPath } from '@git-averse/domain';
import type { WorktreePort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  readWorktree,
  ref,
  rev,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

/** A fresh parent directory for new worktrees, removed after the test. */
async function parentDir(): Promise<string> {
  const dir = await realpath(await mkdtemp(join(tmpdir(), 'git-averse-wt-')));
  onTestFinished(async () => {
    await rm(dir, { recursive: true, force: true });
  });
  return dir;
}

const p = (s: string): RepoPath => unsafeRepoPath(s);

export const worktreeContract = defineContract<WorktreePort, WriteSubject<WorktreePort>>(
  'WorktreePort',
  (make) => {
    it('lists the main worktree first, then linked ones', async () => {
      const { port, info, repo } = await make('worktrees');
      const list = unwrap(await port.list(info));
      expect(list).toHaveLength(3);
      expect(list[0]?.isMain).toBe(true);
      expect(list[0]?.path).toBe(repo.path);
      expect(list.find((w) => w.branch === 'refs/heads/feature')?.head).toBe(repo.oid('b'));
      expect(list.filter((w) => w.isDetached)).toHaveLength(1);
    });

    it('adds worktrees with a new branch, an existing branch or detached', async () => {
      const { port, info, repo } = await make('basic');
      const dir = await parentDir();
      const a = unwrap(
        await port.add(info, {
          path: p(join(dir, 'new branch ✓')),
          newBranch: ref('refs/heads/wt-new'),
          commitish: rev(repo.oid('a')),
        }),
      );
      expect(a).toMatchObject({ branch: 'refs/heads/wt-new', head: repo.oid('a'), isMain: false });
      expect(a.path).toBe(join(dir, 'new branch ✓'));
      const b = unwrap(
        await port.add(info, { path: p(join(dir, 'existing')), branch: ref('refs/heads/feature') }),
      );
      expect(b.branch).toBe('refs/heads/feature');
      const c = unwrap(await port.add(info, { path: p(join(dir, 'detached')), detach: true }));
      expect(c).toMatchObject({ isDetached: true, head: repo.oid('c') });
      expect(unwrap(await port.list(info))).toHaveLength(4);
    });

    it('refuses a branch checked out elsewhere unless force', async () => {
      const { port, info } = await make('basic');
      const dir = await parentDir();
      const e = expectErr(
        await port.add(info, { path: p(join(dir, 'x')), branch: ref('refs/heads/main') }),
        'PreconditionFailed',
      );
      expect(e.details['reason']).toBe('branchCheckedOut');
      unwrap(
        await port.add(info, {
          path: p(join(dir, 'y')),
          branch: ref('refs/heads/main'),
          force: true,
        }),
      );
    });

    it('refuses relative paths and contradictory options', async () => {
      const { port, info } = await make('basic');
      // A relative path is exactly what the brand forbids; the engine must still refuse it.
      expectErr(await port.add(info, { path: 'relative/wt' as RepoPath }), 'InvalidArgument');
      const dir = await parentDir();
      expectErr(
        await port.add(info, {
          path: p(join(dir, 'z')),
          branch: ref('refs/heads/feature'),
          newBranch: ref('refs/heads/n'),
        }),
        'InvalidArgument',
      );
      expectErr(
        await port.add(info, {
          path: p(join(dir, 'z')),
          branch: ref('refs/heads/feature'),
          detach: true,
        }),
        'InvalidArgument',
      );
    });

    it('locks and unlocks with a reason; double lock and unlock are PreconditionFailed', async () => {
      const { port, info } = await make('basic');
      const dir = await parentDir();
      const path = p(join(dir, 'lockable'));
      unwrap(await port.add(info, { path, detach: true }));
      unwrap(await port.lock(info, path, 'on a USB disk ✓'));
      const locked = unwrap(await port.list(info)).find((w) => w.path === path);
      expect(locked?.locked).toEqual({ reason: 'on a USB disk ✓' });
      expectErr(await port.lock(info, path), 'PreconditionFailed');
      expectErr(await port.remove(info, path, { force: false }), 'PreconditionFailed');
      unwrap(await port.unlock(info, path));
      expect(unwrap(await port.list(info)).find((w) => w.path === path)?.locked).toBeUndefined();
      expectErr(await port.unlock(info, path), 'PreconditionFailed');
    });

    it('refuses to remove a dirty worktree unless force', async () => {
      const { port, info } = await make('basic');
      const dir = await parentDir();
      const path = p(join(dir, 'dirty'));
      unwrap(await port.add(info, { path, detach: true }));
      const { writeFile } = await import('node:fs/promises');
      await writeFile(join(path, 'README.md'), 'dirty\n');
      expectErr(await port.remove(info, path, { force: false }), 'UnstagedChanges');
      unwrap(await port.remove(info, path, { force: true }));
      expect(unwrap(await port.list(info))).toHaveLength(1);
    });

    it('removes a clean worktree; NotFound for an unknown path; main cannot be removed', async () => {
      const { port, info, repo } = await make('worktrees');
      const linked = unwrap(await port.list(info)).filter((w) => !w.isMain);
      const first = linked[0];
      if (first === undefined) throw new Error('fixture has linked worktrees');
      unwrap(await port.remove(info, first.path, { force: false }));
      expect(unwrap(await port.list(info))).toHaveLength(2);
      expectErr(await port.remove(info, p(join(repo.path, 'nope')), { force: false }), 'NotFound');
      expectErr(await port.remove(info, p(repo.path), { force: true }), 'PreconditionFailed');
    });

    it('prunes administrative data of deleted worktrees', async () => {
      const { port, info, repo } = await make('basic');
      const dir = await parentDir();
      const path = p(join(dir, 'gone'));
      unwrap(await port.add(info, { path, detach: true }));
      await rm(path, { recursive: true, force: true });
      expect(unwrap(await port.list(info)).find((w) => w.path === path)?.prunable).toBeDefined();
      unwrap(await port.prune(info));
      expect(unwrap(await port.list(info))).toHaveLength(1);
      expect(await readWorktree(repo, 'README.md')).toBe('hello world\n');
      expect(await git(repo, ['worktree', 'list', '--porcelain'])).not.toContain('gone');
    });
  },
);
