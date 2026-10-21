/** Contract of {@link StashPort} (ADR-0003 layer C). */
import { describe, expect, it } from 'vitest';

import type { Repo } from '@git-averse/git-fixtures';
import type { StashPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  oid,
  readWorktree,
  refValue,
  spec,
  stagedPaths,
  status,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

/** `stash list` as `<oid> <subject>` lines, newest first. */
async function stashes(repo: Repo): Promise<string[]> {
  const out = await git(repo, ['stash', 'list', '--format=%H %gs']);
  return out === '' ? [] : out.split('\n');
}

/** Pushes three entries (`one` oldest … `three` newest) touching README.md. */
async function threeStashes(repo: Repo): Promise<void> {
  for (const m of ['one', 'two', 'three']) {
    await repo.writeFile('README.md', `${m}\n`);
    await repo.git(['stash', 'push', '-q', '-m', m]);
  }
}

export const stashContract = defineContract<StashPort, WriteSubject<StashPort>>(
  'StashPort',
  (make) => {
    describe('push', () => {
      it('stashes local changes and returns stash@{0}', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const entry = unwrap(await port.push(info, { message: 'wip ✓' }));
        expect(entry).not.toBeNull();
        expect(entry?.index).toBe(0);
        expect(entry?.message).toBe('On main: wip ✓');
        expect(entry?.baseOid).toBe(repo.oid('a'));
        expect(entry?.oid).toBe(await refValue(repo, 'refs/stash'));
        expect(await stagedPaths(repo)).toEqual([]);
        expect(await readWorktree(repo, 'tracked.txt')).toBe('one\n');
        expect(await readWorktree(repo, 'untracked.txt')).toBe('untracked\n');
      });

      it('returns null when there is nothing to stash', async () => {
        const { port, info, repo } = await make('basic');
        expect(unwrap(await port.push(info, {}))).toBeNull();
        expect(await stashes(repo)).toEqual([]);
      });

      it('stashes only the given paths', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const entry = unwrap(
          await port.push(info, { paths: [spec('tracked.txt')], message: 'partial' }),
        );
        expect(entry?.message).toBe('On main: partial');
        expect(await readWorktree(repo, 'tracked.txt')).toBe('one\n');
        expect(await readWorktree(repo, 'staged.txt')).toBe('one\nstaged change\n');
        expect(await stagedPaths(repo)).toContain('staged.txt');
      });

      it('includes and removes untracked files with includeUntracked', async () => {
        const { port, info, repo } = await make('dirty-tree');
        await repo.writeFile('new dir/nested.txt', 'nested\n');
        const entry = unwrap(await port.push(info, { includeUntracked: true }));
        expect(entry?.untrackedOid).toBeDefined();
        expect(await readWorktree(repo, 'untracked.txt')).toBeNull();
        expect(await readWorktree(repo, 'new dir/nested.txt')).toBeNull();
        expect(await readWorktree(repo, 'ignored.log')).toBe('ignored\n');
        unwrap(await port.pop(info, 0, {}));
        expect(await readWorktree(repo, 'untracked.txt')).toBe('untracked\n');
        expect(await readWorktree(repo, 'new dir/nested.txt')).toBe('nested\n');
      });

      it('keeps the index with keepIndex and stashes only staged changes with staged', async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(await port.push(info, { keepIndex: true }));
        expect(await stagedPaths(repo)).toContain('staged.txt');
        expect(await readWorktree(repo, 'tracked.txt')).toBe('one\n');

        const second = await make('dirty-tree');
        unwrap(await second.port.push(second.info, { staged: true }));
        expect(await stagedPaths(second.repo)).toEqual([]);
        expect(await readWorktree(second.repo, 'tracked.txt')).toBe('one\nunstaged change\n');
      });

      it('refuses staged together with includeUntracked, changing nothing', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const before = await status(repo);
        expectErr(
          await port.push(info, { staged: true, includeUntracked: true }),
          'InvalidArgument',
        );
        expect(await status(repo)).toEqual(before);
      });
    });

    describe('apply, pop and drop', () => {
      it('applies an entry by index and keeps it', async () => {
        const { port, info, repo } = await make('basic');
        await threeStashes(repo);
        unwrap(await port.apply(info, 1, {}));
        expect(await readWorktree(repo, 'README.md')).toBe('two\n');
        expect(await stashes(repo)).toHaveLength(3);
      });

      it('restores the index with reinstateIndex', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('README.md', 'staged\n');
        await repo.git(['add', '--', 'README.md']);
        await repo.git(['stash', 'push', '-q']);
        unwrap(await port.apply(info, 0, { reinstateIndex: true }));
        expect(await stagedPaths(repo)).toEqual(['README.md']);
      });

      it('pops (apply + drop)', async () => {
        const { port, info, repo } = await make('basic');
        await threeStashes(repo);
        unwrap(await port.pop(info, 0, {}));
        expect(await readWorktree(repo, 'README.md')).toBe('three\n');
        expect((await stashes(repo)).map((l) => l.split(' ').slice(1).join(' '))).toEqual([
          'On main: two',
          'On main: one',
        ]);
      });

      it('reports Conflict and keeps the entry when the apply conflicts', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('README.md', 'stashed\n');
        await repo.git(['stash', 'push', '-q']);
        await repo.writeFile('README.md', 'committed\n');
        await repo.git(['commit', '-q', '-am', 'diverge']);
        expectErr(await port.pop(info, 0, {}), 'Conflict');
        expect(await stashes(repo)).toHaveLength(1);
      });

      it('reports WouldOverwrite when local changes block the apply', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('README.md', 'stashed\n');
        await repo.git(['stash', 'push', '-q']);
        await repo.writeFile('README.md', 'local\n');
        expectErr(await port.apply(info, 0, {}), 'WouldOverwrite');
      });

      it('drops by index', async () => {
        const { port, info, repo } = await make('basic');
        await threeStashes(repo);
        unwrap(await port.drop(info, 1));
        expect((await stashes(repo)).map((l) => l.split(' ').slice(1).join(' '))).toEqual([
          'On main: three',
          'On main: one',
        ]);
      });

      it('reports NotFound for a missing index and InvalidArgument for a bad one', async () => {
        const { port, info, repo } = await make('basic');
        expectErr(await port.apply(info, 0, {}), 'NotFound');
        await threeStashes(repo);
        expectErr(await port.apply(info, 7, {}), 'NotFound');
        expectErr(await port.pop(info, 3, {}), 'NotFound');
        expectErr(await port.drop(info, 3), 'NotFound');
        expectErr(await port.drop(info, -1), 'InvalidArgument');
        expectErr(await port.apply(info, 1.5, {}), 'InvalidArgument');
      });
    });

    describe('applyPaths', () => {
      it('restores one file from a stash to the worktree only', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('README.md', 'from stash\n');
        await repo.writeFile('docs/guide.md', 'also stashed\n');
        await repo.git(['stash', 'push', '-q']);
        unwrap(await port.applyPaths(info, 0, [spec('README.md')], {}));
        expect(await readWorktree(repo, 'README.md')).toBe('from stash\n');
        expect(await readWorktree(repo, 'docs/guide.md')).toBe('# Guide\n');
        expect(await stagedPaths(repo)).toEqual([]);
        expect(await stashes(repo)).toHaveLength(1);
      });

      it('also stages with staged: true', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('README.md', 'from stash\n');
        await repo.git(['stash', 'push', '-q']);
        unwrap(await port.applyPaths(info, 0, [spec('README.md')], { staged: true }));
        expect(await stagedPaths(repo)).toEqual(['README.md']);
      });

      it('restores a file from the untracked part of a stash', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('README.md', 'tracked change\n');
        await repo.writeFile('extra.txt', 'untracked\n');
        await repo.git(['stash', 'push', '-q', '--include-untracked'], {});
        await repo.git(['clean', '-fdq']);
        unwrap(await port.applyPaths(info, 0, [spec('extra.txt'), spec('README.md')], {}));
        expect(await readWorktree(repo, 'extra.txt')).toBe('untracked\n');
        expect(await readWorktree(repo, 'README.md')).toBe('tracked change\n');
        expect(await status(repo)).toContain('?? extra.txt');
      });

      it('reports NotFound for a path the stash lacks or a missing entry', async () => {
        const { port, info, repo } = await make('basic');
        await threeStashes(repo);
        expectErr(await port.applyPaths(info, 0, [spec('nope.txt')], {}), 'NotFound');
        expectErr(await port.applyPaths(info, 9, [spec('README.md')], {}), 'NotFound');
        unwrap(await port.applyPaths(info, 0, [], {}));
      });
    });

    describe('rename', () => {
      it('changes one message keeping every index, oid and the other messages', async () => {
        const { port, info, repo } = await make('basic');
        await threeStashes(repo);
        const before = await stashes(repo);
        const renamed = unwrap(await port.rename(info, 1, 'renamed ✓'));
        expect(renamed.index).toBe(1);
        expect(renamed.message).toBe('renamed ✓');
        const after = await stashes(repo);
        expect(after).toHaveLength(3);
        expect(after[0]).toBe(before[0]);
        expect(after[2]).toBe(before[2]);
        expect(after[1]).toBe(`${(before[1] ?? '').split(' ')[0] ?? ''} renamed ✓`);
      });

      it('renames the newest and the oldest entry', async () => {
        const { port, info, repo } = await make('basic');
        await threeStashes(repo);
        unwrap(await port.rename(info, 0, 'newest'));
        unwrap(await port.rename(info, 2, 'oldest'));
        expect((await stashes(repo)).map((l) => l.split(' ').slice(1).join(' '))).toEqual([
          'newest',
          'On main: two',
          'oldest',
        ]);
      });

      it('reports NotFound for a missing entry and InvalidArgument for an empty message', async () => {
        const { port, info, repo } = await make('basic');
        await threeStashes(repo);
        expectErr(await port.rename(info, 3, 'x'), 'NotFound');
        expectErr(await port.rename(info, 0, '  '), 'InvalidArgument');
        expect(await stashes(repo)).toHaveLength(3);
      });
    });

    describe('create and store', () => {
      it('creates a stash commit without touching the worktree or the stash list', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const before = await status(repo);
        const created = unwrap(await port.create(info));
        expect(created).toMatch(/^[0-9a-f]{40}$/);
        expect(await status(repo)).toEqual(before);
        expect(await stashes(repo)).toEqual([]);
        unwrap(await port.store(info, oid(created ?? ''), 'stored'));
        expect(await stashes(repo)).toEqual([`${created ?? ''} stored`]);
      });

      it('returns null without changes', async () => {
        const { port, info } = await make('basic');
        expect(unwrap(await port.create(info))).toBeNull();
        expect(unwrap(await port.create(info, [spec('README.md')]))).toBeNull();
      });

      it('restricts the stash commit to paths', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const before = await status(repo);
        const created = unwrap(await port.create(info, [spec('staged.txt'), spec('tracked.txt')]));
        expect(created).not.toBeNull();
        const c = created ?? '';
        expect(await status(repo)).toEqual(before);
        expect(await git(repo, ['rev-parse', `${c}^1`])).toBe(repo.oid('a'));
        expect(await git(repo, ['show', `${c}^2:staged.txt`])).toBe('one\nstaged change');
        expect(await git(repo, ['show', `${c}^2:tracked.txt`])).toBe('one');
        expect(await git(repo, ['show', `${c}:tracked.txt`])).toBe('one\nunstaged change');
        // Paths outside the selection keep their HEAD content.
        expect(await git(repo, ['show', `${c}:gone.txt`])).toBe('one');
        expect(await git(repo, ['ls-tree', '--name-only', c])).not.toContain('added.txt');
        // The result is a valid stash: it can be stored and applied.
        unwrap(await port.store(info, oid(c), 'partial'));
        await repo.git(['reset', '-q', '--hard']);
        unwrap(await port.apply(info, 0, { reinstateIndex: true }));
        expect(await readWorktree(repo, 'tracked.txt')).toBe('one\nunstaged change\n');
        expect(await stagedPaths(repo)).toEqual(['staged.txt']);
      });

      it('fails on an unborn branch', async () => {
        const { port, info, repo } = await make('empty');
        await repo.writeFile('a.txt', 'a\n');
        await repo.git(['add', '--', 'a.txt']);
        expectErr(await port.create(info, [spec('a.txt')]), 'PreconditionFailed');
        expectErr(await port.create(info), 'PreconditionFailed');
      });
    });
  },
);
