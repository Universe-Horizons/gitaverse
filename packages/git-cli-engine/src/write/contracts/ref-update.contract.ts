/** Contract of {@link RefUpdatePort} (ADR-0003 layer C). */
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import type { RefUpdatePort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  oid,
  ref,
  refValue,
  rel,
  rev,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

export const refUpdateContract = defineContract<RefUpdatePort, WriteSubject<RefUpdatePort>>(
  'RefUpdatePort',
  (make) => {
    describe('update', () => {
      it('moves a ref when the expected old value matches, with a reflog entry', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.update(
            info,
            ref('refs/heads/feature'),
            oid(repo.oid('a')),
            oid(repo.oid('b')),
            'undo: move feature',
          ),
        );
        expect(await refValue(repo, 'refs/heads/feature')).toBe(repo.oid('a'));
        expect(
          await git(repo, ['reflog', 'show', '-1', '--format=%gs', 'refs/heads/feature']),
        ).toBe('undo: move feature');
      });

      it('returns PreconditionFailed and changes nothing when the old value differs', async () => {
        const { port, info, repo } = await make('basic');
        const e = expectErr(
          await port.update(
            info,
            ref('refs/heads/feature'),
            oid(repo.oid('a')),
            oid(repo.oid('c')),
            'x',
          ),
          'PreconditionFailed',
        );
        expect(e.details['reason']).toBe('refChanged');
        expect(await refValue(repo, 'refs/heads/feature')).toBe(repo.oid('b'));
      });

      it('creates only when expectedOld is null, with a reflog', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.update(
            info,
            ref('refs/git-averse/snap/1'),
            oid(repo.oid('a')),
            null,
            'snapshot',
          ),
        );
        expect(await refValue(repo, 'refs/git-averse/snap/1')).toBe(repo.oid('a'));
        expect(await git(repo, ['reflog', 'show', '--format=%gs', 'refs/git-averse/snap/1'])).toBe(
          'snapshot',
        );
        expectErr(
          await port.update(info, ref('refs/heads/feature'), oid(repo.oid('a')), null, 'x'),
          'PreconditionFailed',
        );
      });

      it('updates unconditionally without expectedOld, and HEAD moves its branch', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.update(info, ref('refs/heads/feature'), oid(repo.oid('c')), undefined, 'x'),
        );
        expect(await refValue(repo, 'refs/heads/feature')).toBe(repo.oid('c'));
        unwrap(
          await port.update(info, 'HEAD', oid(repo.oid('a')), oid(repo.oid('c')), 'move head'),
        );
        expect(await refValue(repo, 'refs/heads/main')).toBe(repo.oid('a'));
        expect(await git(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/main');
      });

      it('expects a missing ref for a stale CAS on a deleted ref', async () => {
        const { port, info, repo } = await make('basic');
        await repo.git(['branch', '-D', 'feature']);
        expectErr(
          await port.update(
            info,
            ref('refs/heads/feature'),
            oid(repo.oid('a')),
            oid(repo.oid('b')),
            'x',
          ),
          'PreconditionFailed',
        );
      });

      it('refuses an empty reason and a bad ref name', async () => {
        const { port, info, repo } = await make('basic');
        expectErr(
          await port.update(info, ref('refs/heads/x'), oid(repo.oid('a')), null, ' '),
          'InvalidArgument',
        );
        expectErr(
          await port.update(info, 'refs/heads/a..b' as never, oid(repo.oid('a')), null, 'x'),
          'InvalidArgument',
        );
      });

      it('works with sha256 object ids', async () => {
        const { port, info, repo } = await make('sha256');
        unwrap(await port.update(info, ref('refs/heads/side'), oid(repo.oid('a')), null, 'create'));
        expect(await refValue(repo, 'refs/heads/side')).toBe(repo.oid('a'));
        unwrap(await port.delete(info, ref('refs/heads/side'), oid(repo.oid('a'))));
        expect(await refValue(repo, 'refs/heads/side')).toBeNull();
      });
    });

    describe('delete', () => {
      it('deletes with or without CAS; PreconditionFailed on mismatch; missing ref is fine', async () => {
        const { port, info, repo } = await make('basic');
        expectErr(
          await port.delete(info, ref('refs/heads/feature'), oid(repo.oid('a'))),
          'PreconditionFailed',
        );
        unwrap(await port.delete(info, ref('refs/heads/feature'), oid(repo.oid('b'))));
        expect(await refValue(repo, 'refs/heads/feature')).toBeNull();
        unwrap(await port.delete(info, ref('refs/heads/feature')));
        expectErr(
          await port.delete(info, ref('refs/heads/feature'), oid(repo.oid('b'))),
          'PreconditionFailed',
        );
      });
    });

    describe('symbolicUpdate', () => {
      it('points HEAD at another branch without touching the worktree', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(await port.symbolicUpdate(info, 'HEAD', ref('refs/heads/feature')));
        expect(await git(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/feature');
      });
    });

    describe('trees and objects', () => {
      it('writes the index as a tree', async () => {
        const { port, info, repo } = await make('basic');
        expect(unwrap(await port.writeTree(info))).toBe(
          await git(repo, ['rev-parse', 'HEAD^{tree}']),
        );
      });

      it('uses a separate index file without touching the real index', async () => {
        const { port, info, repo } = await make('dirty-tree');
        const indexFile = join(repo.gitDir, 'backup.index');
        unwrap(await port.readTree(info, rev(repo.oid('a')), { indexFile }));
        expect(unwrap(await port.writeTree(info, { indexFile }))).toBe(
          await git(repo, ['rev-parse', `${repo.oid('a')}^{tree}`]),
        );
        expect(unwrap(await port.writeTree(info))).not.toBe(
          await git(repo, ['rev-parse', 'HEAD^{tree}']),
        );
        expectErr(await port.writeTree(info, { indexFile: 'relative.index' }), 'InvalidArgument');
      });

      it('reads a tree into the index, discarding unmerged entries with reset', async () => {
        const { port, info, repo } = await make('conflict');
        expect(await git(repo, ['ls-files', '--unmerged'])).not.toBe('');
        unwrap(await port.readTree(info, rev('HEAD'), { reset: true }));
        expect(await git(repo, ['ls-files', '--unmerged'])).toBe('');
      });

      it('creates commits, trees and blobs', async () => {
        const { port, info, repo } = await make('basic');
        const blob = unwrap(
          await port.hashObject(info, new TextEncoder().encode('blob ✓\r\n'), { write: true }),
        );
        expect(await git(repo, ['cat-file', '-t', blob])).toBe('blob');
        expect(await git(repo, ['cat-file', 'blob', blob])).toBe('blob ✓');
        const tree = unwrap(
          await port.mktree(info, [
            { path: rel('file name ✓.txt'), mode: '100644', type: 'blob', oid: oid(blob) },
            {
              path: rel('src'),
              mode: '040000',
              type: 'tree',
              oid: oid(await git(repo, ['rev-parse', 'HEAD:src'])),
            },
          ]),
        );
        expect(
          await git(repo, ['-c', 'core.quotepath=false', 'ls-tree', '--name-only', tree]),
        ).toBe('file name ✓.txt\nsrc');
        const message = 'snapshot\n\nbody ✓\n';
        const commit = unwrap(
          await port.commitTree(info, oid(tree), [oid(repo.oid('c')), oid(repo.oid('a'))], message),
        );
        expect(await git(repo, ['rev-parse', `${commit}^1`, `${commit}^2`])).toBe(
          `${repo.oid('c')}\n${repo.oid('a')}`,
        );
        expect(await git(repo, ['log', '-1', '--format=%B', commit])).toBe(message.trim());
        const root = unwrap(await port.commitTree(info, oid(tree), [], 'root'));
        expect(await git(repo, ['rev-list', '--count', root])).toBe('1');
        expect(await refValue(repo, 'HEAD')).toBe(repo.oid('c'));
      });

      it('refuses multi-component and mismatched tree entries', async () => {
        const { port, info, repo } = await make('basic');
        const blob = oid(await git(repo, ['rev-parse', 'HEAD:README.md']));
        expectErr(
          await port.mktree(info, [{ path: rel('a/b'), mode: '100644', type: 'blob', oid: blob }]),
          'InvalidArgument',
        );
        expectErr(
          await port.mktree(info, [{ path: rel('a'), mode: '040000', type: 'blob', oid: blob }]),
          'InvalidArgument',
        );
        const empty = new TextDecoder().decode(
          (await repo.git(['hash-object', '-t', 'tree', '--stdin'], { stdin: '' })).stdout,
        );
        expect(unwrap(await port.mktree(info, []))).toBe(empty.trim());
      });

      it('refreshes the index without failing on dirty files', async () => {
        const { port, info } = await make('dirty-tree');
        unwrap(await port.updateIndexRefresh(info));
        const bare = await make('bare');
        unwrap(await port.updateIndexRefresh(bare.info));
      });

      it('hashes and commits in sha256 repositories', async () => {
        const { port, info, repo } = await make('sha256');
        const blob = unwrap(
          await port.hashObject(info, new Uint8Array([0, 1, 2]), { write: true }),
        );
        expect(blob).toMatch(/^[0-9a-f]{64}$/);
        const tree = unwrap(await port.writeTree(info));
        const c = unwrap(
          await port.commitTree(info, tree, [oid(repo.oid('b'))], 'sha256 snapshot'),
        );
        expect(c).toMatch(/^[0-9a-f]{64}$/);
      });
    });
  },
);
