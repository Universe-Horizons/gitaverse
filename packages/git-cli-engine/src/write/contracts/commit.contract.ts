/** Contract of {@link CommitPort} (ADR-0003 layer C). */
import { describe, expect, it } from 'vitest';

import type { CommitPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  gitRaw,
  oid,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

export const commitContract = defineContract<CommitPort, WriteSubject<CommitPort>>(
  'CommitPort',
  (make) => {
    describe('commit', () => {
      it('commits the index and returns the new HEAD, message kept exactly', async () => {
        const { port, info, repo } = await make('basic');
        const parent = repo.oid('c');
        await repo.writeFile('README.md', 'changed\n');
        await repo.git(['add', '--', 'README.md']);
        const message = 'Subject with ünïcødé — and "quotes"\n\n#not a comment\nBody line\n';
        const created = unwrap(await port.commit(info, { message }));
        expect(created).toBe(await git(repo, ['rev-parse', 'HEAD']));
        expect(await git(repo, ['rev-parse', 'HEAD^'])).toBe(parent);
        expect(await gitRaw(repo, ['log', '-1', '--format=%B'])).toBe(`${message}\n`);
        expect(await git(repo, ['status', '--porcelain'])).toBe('');
      });

      it('makes the first commit of an unborn branch', async () => {
        const { port, info, repo } = await make('empty');
        await repo.writeFile('a.txt', 'a\n');
        await repo.git(['add', '--', 'a.txt']);
        const created = unwrap(await port.commit(info, { message: 'root' }));
        expect(await git(repo, ['rev-list', '--count', 'HEAD'])).toBe('1');
        expect(created).toBe(await git(repo, ['rev-parse', 'refs/heads/main']));
      });

      it('amends HEAD, keeping its parent', async () => {
        const { port, info, repo } = await make('basic');
        await repo.writeFile('README.md', 'amended\n');
        await repo.git(['add', '--', 'README.md']);
        const created = unwrap(await port.commit(info, { message: 'amended c', amend: true }));
        expect(created).not.toBe(repo.oid('c'));
        expect(await git(repo, ['rev-parse', 'HEAD^'])).toBe(repo.oid('b'));
        expect(await git(repo, ['log', '-1', '--format=%s'])).toBe('amended c');
      });

      it('sets the author and date, and resets the author on amend', async () => {
        const { port, info, repo } = await make('basic');
        unwrap(
          await port.commit(info, {
            message: 'authored',
            allowEmpty: true,
            author: { name: 'Ada Lovelace', email: 'ada@example.com' },
            date: '2020-01-02T03:04:05Z',
          }),
        );
        expect(await git(repo, ['log', '-1', '--format=%an <%ae> %aI'])).toBe(
          'Ada Lovelace <ada@example.com> 2020-01-02T03:04:05+00:00',
        );
        unwrap(
          await port.commit(info, {
            message: 'reset',
            amend: true,
            resetAuthor: true,
            allowEmpty: true,
          }),
        );
        expect(await git(repo, ['log', '-1', '--format=%an <%ae>'])).toBe(
          'Fixture User <fixture@example.com>',
        );
      });

      it('creates an empty commit only with allowEmpty', async () => {
        const { port, info, repo } = await make('basic');
        expectErr(await port.commit(info, { message: 'nothing' }), 'NothingToCommit');
        unwrap(await port.commit(info, { message: 'empty', allowEmpty: true }));
        expect(await git(repo, ['log', '-1', '--format=%s'])).toBe('empty');
      });

      it('commits unsigned with sign: false even when commit.gpgSign is set', async () => {
        const { port, info, repo } = await make('basic');
        await repo.git(['config', 'commit.gpgSign', 'true']);
        const created = unwrap(
          await port.commit(info, { message: 'unsigned', allowEmpty: true, sign: false }),
        );
        expect(await gitRaw(repo, ['cat-file', 'commit', created])).not.toContain('gpgsig');
      });

      it('refuses an empty message and resetAuthor without amend with InvalidArgument', async () => {
        const { port, info } = await make('basic');
        expectErr(await port.commit(info, { message: '  \n' }), 'InvalidArgument');
        expectErr(
          await port.commit(info, { message: 'x', allowEmpty: true, resetAuthor: true }),
          'InvalidArgument',
        );
      });

      it('reports HookRejected with the hook output, and skips hooks with noVerify', async () => {
        const { port, info, repo } = await make('hooks-reject');
        await repo.writeFile('README.md', 'changed\n');
        await repo.git(['add', '--', 'README.md']);
        const e = expectErr(await port.commit(info, { message: 'blocked' }), 'HookRejected');
        expect(String(e.details['hookOutput'])).toContain('rejected by hook');
        expect(await git(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('a'));
        unwrap(await port.commit(info, { message: 'skipped', noVerify: true }));
        expect(await git(repo, ['log', '-1', '--format=%s'])).toBe('skipped');
      });

      it('reports the commit-msg hook too', async () => {
        const { port, info, repo } = await make('hooks-reject');
        await repo.git(['config', 'core.hooksPath', 'custom-hooks']);
        await repo.writeFile(
          'custom-hooks/commit-msg',
          '#!/bin/sh\necho "message rejected" >&2\nexit 1\n',
        );
        const { chmod } = await import('node:fs/promises');
        const { join } = await import('node:path');
        await chmod(join(repo.path, 'custom-hooks/commit-msg'), 0o755);
        await repo.git(['add', '--', 'custom-hooks']);
        const e = expectErr(await port.commit(info, { message: 'blocked' }), 'HookRejected');
        expect(String(e.details['hookOutput'])).toContain('message rejected');
        expect(e.details['hooks']).toEqual(['commit-msg']);
      });

      it('reports Conflict with unmerged paths', async () => {
        const { port, info } = await make('conflict');
        expectErr(await port.commit(info, { message: 'merge' }), 'Conflict');
      });

      it('reports IndexLocked while index.lock exists', async () => {
        const { port, info } = await make('index-locked');
        expectErr(await port.commit(info, { message: 'x', allowEmpty: true }), 'IndexLocked');
      });

      it('commits in a sha256 repository', async () => {
        const { port, info, repo } = await make('sha256');
        await repo.writeFile('README.md', 'sha256\n');
        await repo.git(['add', '--', 'README.md']);
        const created = unwrap(await port.commit(info, { message: 'on sha256' }));
        expect(created).toMatch(/^[0-9a-f]{64}$/);
        expect(created).toBe(await git(repo, ['rev-parse', 'HEAD']));
      });
    });

    describe('verify', () => {
      it("reports state 'none' for an unsigned commit", async () => {
        const { port, info, repo } = await make('basic');
        expect(unwrap(await port.verify(info, oid(repo.oid('c'))))).toEqual({ state: 'none' });
      });

      it('reports NotFound for a commit that does not exist', async () => {
        const { port, info } = await make('basic');
        expectErr(
          await port.verify(info, oid('0123456789abcdef0123456789abcdef01234567')),
          'NotFound',
        );
      });
    });
  },
);
