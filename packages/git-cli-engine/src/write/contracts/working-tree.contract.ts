/** Contract of {@link WorkingTreePort} (ADR-0003 layer C), bound to every implementation. */
import { describe, expect, it } from 'vitest';

import type { WorkingTreePort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  readWorktree,
  rev,
  spec,
  stagedPaths,
  status,
  unstagedPaths,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

const readmePatch = (from: string, to: string): string =>
  [
    'diff --git a/README.md b/README.md',
    '--- a/README.md',
    '+++ b/README.md',
    '@@ -1 +1 @@',
    `-${from}`,
    `+${to}`,
    '',
  ].join('\n');

export const workingTreeContract = defineContract<WorkingTreePort, WriteSubject<WorkingTreePort>>(
  'WorkingTreePort',
  (make) => {
    describe('stage', () => {
      it('stages a modified file and a deletion, leaving others alone', async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(await port.stage(info, [spec('tracked.txt'), spec('deleted.txt')]));
        const staged = await stagedPaths(repo);
        expect(staged).toEqual(expect.arrayContaining(['tracked.txt', 'deleted.txt']));
        expect(await unstagedPaths(repo)).toEqual([]);
        expect(await status(repo)).toContain('?? untracked.txt');
      });

      it("stages everything with 'all', untracked files included and ignored ones not", async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(await port.stage(info, 'all'));
        const st = await status(repo);
        expect(st.every((e) => e[1] === ' ')).toBe(true);
        expect(st).toContain('A  untracked.txt');
        expect(st.some((e) => e.includes('ignored.log'))).toBe(false);
      });

      it('does nothing for an empty selection', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const before = await status(repo);
        unwrap(await port.stage(info, []));
        expect(await status(repo)).toEqual(before);
      });

      it('takes paths literally: spaces, unicode and glob characters', async () => {
        const { port, info, repo } = await make('unicode-paths');
        await repo.writeFile('[glob]{set}.txt', 'changed\n');
        await repo.writeFile('g.txt', 'must not be matched by a glob\n');
        await repo.writeFile('with space/file name.txt', 'changed\n');
        await repo.writeFile('日本語/ファイル.md', 'changed\n');
        unwrap(
          await port.stage(info, [
            spec('[glob]{set}.txt'),
            spec('with space/file name.txt'),
            spec('日本語/ファイル.md'),
          ]),
        );
        expect((await stagedPaths(repo)).sort()).toEqual(
          ['[glob]{set}.txt', 'with space/file name.txt', '日本語/ファイル.md'].sort(),
        );
      });

      it('refuses an ignored path with PreconditionFailed', async () => {
        const { port, info } = await make('dirty-tree');
        expectErr(await port.stage(info, [spec('ignored.log')]), 'PreconditionFailed');
      });

      it('reports IndexLocked while index.lock exists', async () => {
        const { port, info, repo } = await make('index-locked');
        await repo.writeFile('README.md', 'changed\n');
        expectErr(await port.stage(info, [spec('README.md')]), 'IndexLocked');
      });
    });

    describe('unstage', () => {
      it('unstages selected paths only', async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(await port.unstage(info, [spec('staged.txt')]));
        const staged = await stagedPaths(repo);
        expect(staged).not.toContain('staged.txt');
        expect(staged).toContain('added.txt');
        expect(await readWorktree(repo, 'staged.txt')).toBe('one\nstaged change\n');
      });

      it("unstages everything with 'all'", async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(await port.unstage(info, 'all'));
        expect(await stagedPaths(repo)).toEqual([]);
      });

      it('works in a repository without commits', async () => {
        const { port, info, repo } = await make('empty');
        await repo.writeFile('a.txt', 'a\n');
        await repo.writeFile('b.txt', 'b\n');
        await repo.git(['add', '--', 'a.txt', 'b.txt']);
        unwrap(await port.unstage(info, [spec('a.txt')]));
        expect(await git(repo, ['ls-files'])).toBe('b.txt');
        unwrap(await port.unstage(info, 'all'));
        expect(await git(repo, ['ls-files'])).toBe('');
        expect(await readWorktree(repo, 'a.txt')).toBe('a\n');
      });

      it('does nothing for an empty selection', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const before = await stagedPaths(repo);
        unwrap(await port.unstage(info, []));
        expect(await stagedPaths(repo)).toEqual(before);
      });
    });

    describe('applyPatch', () => {
      it('applies to the index only, leaving the worktree', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.applyPatch(info, readmePatch('hello world', 'patched'), {
            index: true,
            worktree: false,
            reverse: false,
          }),
        );
        expect(await git(repo, ['show', ':README.md'])).toBe('patched');
        expect(await readWorktree(repo, 'README.md')).toBe('hello world\n');
      });

      it('applies to index and worktree together', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.applyPatch(info, readmePatch('hello world', 'both'), {
            index: true,
            worktree: true,
            reverse: false,
          }),
        );
        expect(await git(repo, ['show', ':README.md'])).toBe('both');
        expect(await readWorktree(repo, 'README.md')).toBe('both\n');
      });

      it('applies to the worktree only and in reverse', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.applyPatch(info, readmePatch('previous', 'hello world'), {
            index: false,
            worktree: true,
            reverse: true,
          }),
        );
        expect(await readWorktree(repo, 'README.md')).toBe('previous\n');
        expect(await git(repo, ['show', ':README.md'])).toBe('hello world');
      });

      it('only checks with check: true', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.applyPatch(info, readmePatch('hello world', 'x'), {
            index: true,
            worktree: true,
            reverse: false,
            check: true,
          }),
        );
        expect(await readWorktree(repo, 'README.md')).toBe('hello world\n');
        expect(await stagedPaths(repo)).toEqual([]);
      });

      it('is atomic: Conflict and nothing changes when one hunk does not apply', async () => {
        const { port, info, repo } = await make('basic');
        const patch =
          readmePatch('hello world', 'changed') +
          [
            'diff --git a/docs/guide.md b/docs/guide.md',
            '--- a/docs/guide.md',
            '+++ b/docs/guide.md',
            '@@ -1 +1 @@',
            '-# Not the content',
            '+# Other',
            '',
          ].join('\n');
        expectErr(
          await port.applyPatch(info, patch, { index: true, worktree: true, reverse: false }),
          'Conflict',
        );
        expect(await readWorktree(repo, 'README.md')).toBe('hello world\n');
        expect(await stagedPaths(repo)).toEqual([]);
      });

      it('refuses no target, an empty patch and garbage with InvalidArgument', async () => {
        const { port, info } = await make('basic');
        const p = readmePatch('hello world', 'x');
        expectErr(
          await port.applyPatch(info, p, { index: false, worktree: false, reverse: false }),
          'InvalidArgument',
        );
        expectErr(
          await port.applyPatch(info, '', { index: true, worktree: false, reverse: false }),
          'InvalidArgument',
        );
        expectErr(
          await port.applyPatch(info, 'not a patch\n', {
            index: true,
            worktree: false,
            reverse: false,
          }),
          'InvalidArgument',
        );
      });

      it('keeps CRLF line endings byte for byte', async () => {
        const { port, info, repo } = await make('crlf');
        const patch = [
          'diff --git a/windows.txt b/windows.txt',
          '--- a/windows.txt',
          '+++ b/windows.txt',
          '@@ -1,3 +1,3 @@',
          ' one\r',
          '-two\r',
          '+TWO\r',
          ' three\r',
          '',
        ].join('\n');
        unwrap(await port.applyPatch(info, patch, { index: true, worktree: true, reverse: false }));
        expect(await readWorktree(repo, 'windows.txt')).toBe('one\r\nTWO\r\nthree\r\n');
      });
    });

    describe('discard', () => {
      it('restores the worktree from the index (worktree only)', async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(
          await port.discard(info, [spec('tracked.txt'), spec('staged.txt')], {
            staged: false,
            worktree: true,
          }),
        );
        expect(await readWorktree(repo, 'tracked.txt')).toBe('one\n');
        // staged.txt had no unstaged change: the staged content stays in both.
        expect(await readWorktree(repo, 'staged.txt')).toBe('one\nstaged change\n');
        expect(await stagedPaths(repo)).toContain('staged.txt');
      });

      it('drops staged and unstaged changes together', async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(
          await port.discard(info, [spec('staged.txt'), spec('deleted.txt')], {
            staged: true,
            worktree: true,
          }),
        );
        expect(await readWorktree(repo, 'staged.txt')).toBe('one\n');
        expect(await readWorktree(repo, 'deleted.txt')).toBe('one\n');
        expect(await stagedPaths(repo)).not.toContain('staged.txt');
      });

      it('unstages only (staged side)', async () => {
        const { port, info, repo } = await make('dirty-tree');
        unwrap(await port.discard(info, [spec('staged.txt')], { staged: true, worktree: false }));
        expect(await stagedPaths(repo)).not.toContain('staged.txt');
        expect(await readWorktree(repo, 'staged.txt')).toBe('one\nstaged change\n');
      });

      it('keeps CRLF bytes when restoring', async () => {
        const { port, info, repo } = await make('crlf');
        await repo.writeFile('windows.txt', 'changed\r\n');
        unwrap(await port.discard(info, [spec('windows.txt')], { staged: true, worktree: true }));
        expect(await readWorktree(repo, 'windows.txt')).toBe('one\r\ntwo\r\nthree\r\n');
        expect(await readWorktree(repo, 'mixed.txt')).toBe('one\r\ntwo\nthree\r\n');
      });

      it('removes staged additions in a repository without commits', async () => {
        const { port, info, repo } = await make('empty');
        await repo.writeFile('new.txt', 'new\n');
        await repo.git(['add', '--', 'new.txt']);
        unwrap(await port.discard(info, [spec('new.txt')], { staged: true, worktree: true }));
        expect(await readWorktree(repo, 'new.txt')).toBeNull();
        expect(await git(repo, ['ls-files'])).toBe('');
      });

      it('refuses when neither side is chosen; empty paths do nothing', async () => {
        const { port, info } = await make('dirty-tree');
        expectErr(
          await port.discard(info, [spec('tracked.txt')], { staged: false, worktree: false }),
          'InvalidArgument',
        );
        unwrap(await port.discard(info, [], { staged: true, worktree: true }));
      });
    });

    describe('clean', () => {
      it('lists without removing on dryRun, ignored files only with ignored', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const listed = unwrap(
          await port.clean(info, undefined, { directories: true, ignored: false, dryRun: true }),
        );
        expect([...listed].sort()).toEqual(['.gitignore', 'untracked.txt']);
        const withIgnored = unwrap(
          await port.clean(info, undefined, { directories: true, ignored: true, dryRun: true }),
        );
        expect([...withIgnored].sort()).toEqual(['.gitignore', 'ignored.log', 'untracked.txt']);
        expect(await readWorktree(repo, 'untracked.txt')).toBe('untracked\n');
      });

      it('removes untracked files and directories, reporting them', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('new dir/ünï.txt', 'x\n');
        await repo.writeFile('q"uote.txt', 'x\n');
        await repo.writeFile('keep.txt', 'x\n');
        const removed = unwrap(
          await port.clean(info, [spec('new dir'), spec('q"uote.txt')], {
            directories: true,
            ignored: false,
          }),
        );
        expect([...removed].sort()).toEqual(['new dir', 'q"uote.txt']);
        expect(await readWorktree(repo, 'new dir/ünï.txt')).toBeNull();
        expect(await readWorktree(repo, 'keep.txt')).toBe('x\n');
        expect(unwrap(await port.clean(info, [], { directories: true, ignored: false }))).toEqual(
          [],
        );
      });
    });

    describe('restore', () => {
      it('restores paths from a revision to index and worktree', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.restore(info, rev(repo.oid('a')), [spec('README.md')], {
            staged: true,
            worktree: true,
          }),
        );
        expect(await readWorktree(repo, 'README.md')).toBe('hello\n');
        expect(await git(repo, ['show', ':README.md'])).toBe('hello');
      });

      it('restores only the staged side', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.restore(info, rev(repo.oid('a')), [spec('README.md')], {
            staged: true,
            worktree: false,
          }),
        );
        expect(await readWorktree(repo, 'README.md')).toBe('hello world\n');
        expect(await git(repo, ['show', ':README.md'])).toBe('hello');
      });

      it('removes a path the revision lacks; NotFound for an unknown path', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.restore(info, rev(repo.oid('a')), [spec('docs/guide.md')], {
            staged: true,
            worktree: true,
          }),
        );
        expect(await readWorktree(repo, 'docs/guide.md')).toBeNull();
        expectErr(
          await port.restore(info, rev(repo.oid('a')), [spec('nowhere.txt')], {
            staged: true,
            worktree: true,
          }),
          'NotFound',
        );
      });

      it('refuses no side with InvalidArgument; empty paths do nothing', async () => {
        const { port, info } = await make('basic');
        expectErr(
          await port.restore(info, rev('HEAD'), [spec('README.md')], {
            staged: false,
            worktree: false,
          }),
          'InvalidArgument',
        );
        unwrap(await port.restore(info, rev('HEAD'), [], { staged: true, worktree: true }));
      });
    });

    describe('removeFromIndex', () => {
      it('stops tracking a file and a directory but keeps them on disk', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.removeFromIndex(info, [spec('README.md'), spec('docs')], { cached: true }),
        );
        expect(await git(repo, ['ls-files'])).toBe('src/index.ts');
        expect(await readWorktree(repo, 'README.md')).toBe('hello world\n');
        expect(await readWorktree(repo, 'docs/guide.md')).toBe('# Guide\n');
        unwrap(await port.removeFromIndex(info, [], { cached: true }));
      });
    });
  },
);
