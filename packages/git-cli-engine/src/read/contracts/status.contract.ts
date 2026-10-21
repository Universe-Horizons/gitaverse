/** Contract of `StatusPort` (porcelain v2 status plus operation state). */
import { expect, it } from 'vitest';

import type { StatusEntry } from '@git-averse/domain';
import type { StatusPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  errCode,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

const brief = (e: StatusEntry): string => `${e.index}${e.worktree} ${e.path}`;

export const statusContract = defineContract<StatusPort, ReadSubject<StatusPort>>(
  'StatusPort',
  (make) => {
    it.each(allScenarios)('%s: status matches HEAD and the operation state', async (scenario) => {
      const { port, info } = await make(scenario);
      const r = await port.status(info, { untracked: 'all' });
      if (scenario === 'bare') {
        expect(errCode(r)).toBe('Unsupported');
        return;
      }
      const st = unwrapOk(r);
      expect(st.untrackedMode).toBe('all');
      expect(st.truncated).toBe(false);
      expect(st.operation.kind).toBe(scenario === 'conflict' ? 'merge' : 'none');
      if (scenario === 'empty') expect(st.head).toEqual({ kind: 'unborn', ref: 'refs/heads/main' });
      else if (scenario === 'detached') expect(st.head.kind).toBe('detached');
      else expect(st.head.kind).toBe('branch');
      const clean = [
        'basic',
        'detached',
        'sha256',
        'unicode-paths',
        'crlf',
        'octopus',
        'orphan',
        'large-tags',
        'hooks-reject',
        'index-locked',
        'binary',
        'renames',
        'shallow',
        'empty',
        'tracked-branch',
        'submodules',
        'worktrees',
      ];
      if (clean.includes(scenario)) expect(st.entries.map(brief)).toEqual([]);
    });

    it('dirty-tree: every kind of change, untracked and ignored files', async () => {
      const s = await make('dirty-tree');
      const all = unwrapOk(await s.port.status(s.info, { untracked: 'all', ignored: true }));
      expect(all.entries.map(brief).sort()).toEqual(
        [
          'A. added.txt',
          'D. gone.txt',
          '.D deleted.txt',
          'M. staged.txt',
          '.M tracked.txt',
          '?? .gitignore',
          '?? untracked.txt',
          '!! ignored.log',
        ].sort(),
      );
      const noUntracked = unwrapOk(await s.port.status(s.info, { untracked: 'no' }));
      expect(noUntracked.untrackedMode).toBe('no');
      expect(noUntracked.entries.map(brief).sort()).toEqual(
        ['A. added.txt', 'D. gone.txt', '.D deleted.txt', 'M. staged.txt', '.M tracked.txt'].sort(),
      );
      const scoped = unwrapOk(
        await s.port.status(s.info, { untracked: 'all', paths: [{ path: 'tracked.txt' }] }),
      );
      expect(scoped.entries.map(brief)).toEqual(['.M tracked.txt']);
      const modes = all.entries.find((e) => e.path === 'tracked.txt')?.modes;
      expect(modes).toEqual({ head: '100644', index: '100644', worktree: '100644' });
    });

    it('conflict: an unmerged entry with its conflict kind and the merge in progress', async () => {
      const s = await make('conflict');
      const st = unwrapOk(await s.port.status(s.info, { untracked: 'normal' }));
      expect(st.entries.map((e) => [e.path, e.conflict])).toEqual([
        ['conflict.txt', 'bothModified'],
      ]);
      expect(st.operation).toEqual({ kind: 'merge', heads: [s.oid('conflict-theirs')] });
    });

    it('tracked-branch: upstream with ahead/behind', async () => {
      const s = await make('tracked-branch');
      const st = unwrapOk(await s.port.status(s.info, { untracked: 'all' }));
      expect(st.upstream).toEqual({ ref: 'refs/remotes/origin/main', ahead: 1, behind: 0 });
      expect(st.head).toEqual({ kind: 'branch', ref: 'refs/heads/main', oid: s.oid('c') });
    });

    it('index-locked: status still reads while index.lock is held', async () => {
      const s = await make('index-locked');
      const st = unwrapOk(await s.port.status(s.info, { untracked: 'all' }));
      expect(st.head.kind).toBe('branch');
    });

    it('an unknown untracked mode is InvalidArgument; an aborted signal is Cancelled', async () => {
      const s = await make('basic');
      expect(
        errCode(
          await s.port.status(s.info, {
            // Deliberately invalid input from an untyped caller.
            untracked: 'some' as 'all',
          }),
        ),
      ).toBe('InvalidArgument');
      expect(
        errCode(await s.port.status(s.info, { untracked: 'all' }, { signal: abortedSignal() })),
      ).toBe('Cancelled');
    });
  },
);
