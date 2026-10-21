/** Contracts of {@link ResetPort} and {@link RevertPort} (ADR-0003 layer C). */
import { expect, it } from 'vitest';

import type { ResetPort, RevertPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  oid,
  readWorktree,
  rev,
  spec,
  stagedPaths,
  unstagedPaths,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

export const resetContract = defineContract<ResetPort, WriteSubject<ResetPort>>(
  'ResetPort',
  (make) => {
    it('soft keeps index and worktree', async () => {
      const { port, info, repo } = await make('basic');
      unwrap(await port.reset(info, { target: rev(repo.oid('b')), mode: 'soft' }));
      expect(await git(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('b'));
      expect(await stagedPaths(repo)).toEqual(['docs/guide.md']);
    });

    it('mixed resets the index and keeps the worktree', async () => {
      const { port, info, repo } = await make('basic');
      unwrap(await port.reset(info, { target: rev(repo.oid('b')), mode: 'mixed' }));
      expect(await stagedPaths(repo)).toEqual([]);
      expect(await readWorktree(repo, 'docs/guide.md')).toBe('# Guide\n');
    });

    it('hard resets everything', async () => {
      const { port, info, repo } = await make('dirty-tree');
      unwrap(await port.reset(info, { target: rev('HEAD'), mode: 'hard' }));
      expect(await stagedPaths(repo)).toEqual([]);
      expect(await unstagedPaths(repo)).toEqual([]);
      expect(await readWorktree(repo, 'tracked.txt')).toBe('one\n');
    });

    it('keep moves HEAD keeping unrelated local changes; WouldOverwrite otherwise', async () => {
      const { port, info, repo } = await make('basic');
      await repo.writeFile('src/index.ts', 'local\n');
      unwrap(await port.reset(info, { target: rev(repo.oid('b')), mode: 'keep' }));
      expect(await readWorktree(repo, 'src/index.ts')).toBe('local\n');
      await repo.writeFile('README.md', 'local readme\n');
      expectErr(
        await port.reset(info, { target: rev(repo.oid('a')), mode: 'keep' }),
        'WouldOverwrite',
      );
      expect(await git(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('b'));
    });

    it('resets index entries of paths (mixed only)', async () => {
      const { port, info, repo } = await make('dirty-tree');
      unwrap(
        await port.reset(info, { target: rev('HEAD'), mode: 'mixed', paths: [spec('staged.txt')] }),
      );
      const staged = await stagedPaths(repo);
      expect(staged).not.toContain('staged.txt');
      expect(staged).toContain('added.txt');
      expectErr(
        await port.reset(info, { target: rev('HEAD'), mode: 'hard', paths: [spec('staged.txt')] }),
        'InvalidArgument',
      );
    });

    it('reports UnknownRevision for an unknown target', async () => {
      const { port, info } = await make('basic');
      expectErr(
        await port.reset(info, { target: rev('no-such-rev'), mode: 'hard' }),
        'UnknownRevision',
      );
    });
  },
);

export const revertContract = defineContract<RevertPort, WriteSubject<RevertPort>>(
  'RevertPort',
  (make) => {
    it('creates an inverse commit', async () => {
      const { port, info, repo } = await make('basic');
      unwrap(await port.revert(info, { oids: [oid(repo.oid('b'))] }));
      expect(await readWorktree(repo, 'README.md')).toBe('hello\n');
      expect(await git(repo, ['rev-parse', 'HEAD^'])).toBe(repo.oid('c'));
      expect(await git(repo, ['log', '-1', '--format=%s'])).toContain('Revert');
    });

    it('reverts several commits, or stages only with noCommit', async () => {
      const { port, info, repo } = await make('basic');
      unwrap(
        await port.revert(info, { oids: [oid(repo.oid('c')), oid(repo.oid('b'))], noCommit: true }),
      );
      expect(await git(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('c'));
      expect((await stagedPaths(repo)).sort()).toEqual(['README.md', 'docs/guide.md']);
    });

    it('reports Conflict and leaves the revert in progress', async () => {
      const { port, info, repo } = await make('basic');
      await repo.writeFile('README.md', 'diverged\n');
      await repo.git(['commit', '-q', '-am', 'diverge']);
      expectErr(await port.revert(info, { oids: [oid(repo.oid('b'))] }), 'Conflict');
      expect(await git(repo, ['rev-parse', 'REVERT_HEAD'])).toBe(repo.oid('b'));
    });

    it('needs mainline for a merge', async () => {
      const { port, info, repo } = await make('octopus');
      const merge = oid(repo.oid('octopus'));
      expectErr(await port.revert(info, { oids: [merge] }), 'InvalidArgument');
      unwrap(await port.revert(info, { oids: [merge], mainline: 1 }));
      expect(await readWorktree(repo, 'one.txt')).toBeNull();
    });

    it('refuses an empty list and a bad mainline', async () => {
      const { port, info, repo } = await make('basic');
      expectErr(await port.revert(info, { oids: [] }), 'InvalidArgument');
      expectErr(
        await port.revert(info, { oids: [oid(repo.oid('b'))], mainline: 0 }),
        'InvalidArgument',
      );
      expectErr(
        await port.revert(info, { oids: [oid(repo.oid('b'))], mainline: 1.5 }),
        'InvalidArgument',
      );
    });
  },
);
