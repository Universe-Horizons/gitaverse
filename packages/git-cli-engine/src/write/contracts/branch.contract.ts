/** Contract of {@link BranchPort} (ADR-0003 layer C). */
import { describe, expect, it } from 'vitest';

import type { BranchPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  readWorktree,
  ref,
  refValue,
  rev,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

export const branchContract = defineContract<BranchPort, WriteSubject<BranchPort>>(
  'BranchPort',
  (make) => {
    describe('create', () => {
      it('creates at a start point and returns the ref', async () => {
        const { port, info, repo } = await make('basic');
        const created = unwrap(
          await port.create(info, {
            name: ref('refs/heads/topic'),
            startPoint: rev(repo.oid('a')),
          }),
        );
        expect(created.name).toBe('refs/heads/topic');
        expect(created.oid).toBe(repo.oid('a'));
        expect(created.objectType).toBe('commit');
        expect(await git(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/main');
      });

      it('creates at HEAD and checks out when asked', async () => {
        const { port, info, repo } = await make('basic');
        const created = unwrap(
          await port.create(info, { name: ref('refs/heads/nested/topic'), checkout: true }),
        );
        expect(created.oid).toBe(repo.oid('c'));
        expect(created.isHead).toBe(true);
        expect(await git(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/nested/topic');
      });

      it('refuses an existing name unless force; force cannot move the checked-out branch', async () => {
        const { port, info, repo } = await make('basic');
        expectErr(
          await port.create(info, { name: ref('refs/heads/feature') }),
          'PreconditionFailed',
        );
        const moved = unwrap(
          await port.create(info, {
            name: ref('refs/heads/feature'),
            startPoint: rev(repo.oid('a')),
            force: true,
          }),
        );
        expect(moved.oid).toBe(repo.oid('a'));
        expectErr(
          await port.create(info, {
            name: ref('refs/heads/main'),
            startPoint: rev(repo.oid('a')),
            force: true,
          }),
          'PreconditionFailed',
        );
      });

      it('sets the upstream with track from a remote branch', async () => {
        const { port, info, repo } = await make('tracked-branch');
        const created = unwrap(
          await port.create(info, {
            name: ref('refs/heads/tracking'),
            startPoint: rev('refs/remotes/origin/main'),
            track: true,
          }),
        );
        expect(created.upstream).toBe('refs/remotes/origin/main');
        expect(await git(repo, ['config', 'branch.tracking.merge'])).toBe('refs/heads/main');
      });

      it('refuses names outside refs/heads/ and unknown start points', async () => {
        const { port, info } = await make('basic');
        expectErr(await port.create(info, { name: ref('refs/tags/x') }), 'InvalidArgument');
        expectErr(
          await port.create(info, { name: ref('refs/heads/x'), startPoint: rev('no-such-rev') }),
          'UnknownRevision',
        );
      });
    });

    describe('delete', () => {
      it('deletes a merged branch', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(await port.delete(info, { name: ref('refs/heads/feature') }));
        expect(await refValue(repo, 'refs/heads/feature')).toBeNull();
      });

      it('refuses an unmerged branch unless force', async () => {
        const { port, info, repo } = await make('orphan');
        await repo.git(['checkout', '-q', 'main']);
        const e = expectErr(
          await port.delete(info, { name: ref('refs/heads/orphan-branch') }),
          'PreconditionFailed',
        );
        expect(e.details['reason']).toBe('notFullyMerged');
        unwrap(await port.delete(info, { name: ref('refs/heads/orphan-branch'), force: true }));
        expect(await refValue(repo, 'refs/heads/orphan-branch')).toBeNull();
      });

      it('refuses the checked-out branch; NotFound for a missing one', async () => {
        const { port, info } = await make('basic');
        expectErr(
          await port.delete(info, { name: ref('refs/heads/main'), force: true }),
          'PreconditionFailed',
        );
        expectErr(await port.delete(info, { name: ref('refs/heads/missing') }), 'NotFound');
      });
    });

    describe('rename', () => {
      it('renames a branch, also the checked-out one', async () => {
        const { port, info, repo } = await make('basic');
        const renamed = unwrap(
          await port.rename(info, {
            from: ref('refs/heads/feature'),
            to: ref('refs/heads/renamed'),
          }),
        );
        expect(renamed.name).toBe('refs/heads/renamed');
        expect(renamed.oid).toBe(repo.oid('b'));
        unwrap(
          await port.rename(info, { from: ref('refs/heads/main'), to: ref('refs/heads/trunk') }),
        );
        expect(await git(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/trunk');
      });

      it('refuses an existing target unless force', async () => {
        const { port, info, repo } = await make('basic');
        await repo.git(['branch', 'other', repo.oid('a')]);
        expectErr(
          await port.rename(info, { from: ref('refs/heads/feature'), to: ref('refs/heads/other') }),
          'PreconditionFailed',
        );
        const r = unwrap(
          await port.rename(info, {
            from: ref('refs/heads/feature'),
            to: ref('refs/heads/other'),
            force: true,
          }),
        );
        expect(r.oid).toBe(repo.oid('b'));
      });
    });

    describe('checkout', () => {
      it('switches to a branch by full name', async () => {
        const { port, info, repo } = await make('basic');
        const head = unwrap(await port.checkout(info, { target: ref('refs/heads/feature') }));
        expect(head).toEqual({ kind: 'branch', ref: 'refs/heads/feature', oid: repo.oid('b') });
        expect(await readWorktree(repo, 'docs/guide.md')).toBeNull();
      });

      it('detaches at a commit or with detach', async () => {
        const { port, info, repo } = await make('basic');
        const h1 = unwrap(await port.checkout(info, { target: rev(repo.oid('a')) }));
        expect(h1).toEqual({ kind: 'detached', oid: repo.oid('a') });
        const h2 = unwrap(
          await port.checkout(info, { target: ref('refs/heads/feature'), detach: true }),
        );
        expect(h2).toEqual({ kind: 'detached', oid: repo.oid('b') });
      });

      it('creates and switches with createBranch', async () => {
        const { port, info, repo } = await make('basic');
        const head = unwrap(
          await port.checkout(info, {
            target: rev(repo.oid('a')),
            createBranch: ref('refs/heads/new'),
          }),
        );
        expect(head).toEqual({ kind: 'branch', ref: 'refs/heads/new', oid: repo.oid('a') });
      });

      it('refuses with WouldOverwrite when local changes block, discards them with force', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('docs/guide.md', 'local edit\n');
        expectErr(
          await port.checkout(info, { target: ref('refs/heads/feature') }),
          'WouldOverwrite',
        );
        expect(await git(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/main');
        expect(await readWorktree(repo, 'docs/guide.md')).toBe('local edit\n');
        unwrap(await port.checkout(info, { target: ref('refs/heads/feature'), force: true }));
        expect(await git(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/feature');
      });

      it('carries compatible local changes over with merge', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('src/index.ts', 'export const x = 1;\n');
        unwrap(await port.checkout(info, { target: ref('refs/heads/feature'), merge: true }));
        expect(await readWorktree(repo, 'src/index.ts')).toBe('export const x = 1;\n');
      });

      it('refuses force with merge, detach with createBranch, and unknown targets', async () => {
        const { port, info } = await make('basic');
        expectErr(
          await port.checkout(info, {
            target: ref('refs/heads/feature'),
            force: true,
            merge: true,
          }),
          'InvalidArgument',
        );
        expectErr(
          await port.checkout(info, {
            target: rev('HEAD'),
            detach: true,
            createBranch: ref('refs/heads/y'),
          }),
          'InvalidArgument',
        );
        expectErr(await port.checkout(info, { target: rev('no-such-rev') }), 'UnknownRevision');
      });
    });

    describe('setUpstream', () => {
      it('sets and unsets the upstream (unset is idempotent)', async () => {
        const { port, info, repo } = await make('tracked-branch');
        unwrap(
          await port.setUpstream(info, {
            branch: ref('refs/heads/feature'),
            upstream: ref('refs/remotes/origin/main'),
          }),
        );
        expect(await git(repo, ['config', 'branch.feature.remote'])).toBe('origin');
        expect(await git(repo, ['config', 'branch.feature.merge'])).toBe('refs/heads/main');
        unwrap(await port.setUpstream(info, { branch: ref('refs/heads/feature'), upstream: null }));
        const r = await repo.git(['config', 'branch.feature.merge'], { expectFail: true });
        expect(r.code).toBe(1);
        unwrap(await port.setUpstream(info, { branch: ref('refs/heads/feature'), upstream: null }));
      });

      it('reports NotFound for a missing upstream', async () => {
        const { port, info } = await make('basic');
        const e = expectErr(
          await port.setUpstream(info, {
            branch: ref('refs/heads/feature'),
            upstream: ref('refs/remotes/origin/none'),
          }),
          'NotFound',
        );
        expect(e.details['reason']).toBe('upstreamMissing');
      });
    });
  },
);
