import { describe, expect, it } from 'vitest';

import {
  unsafeRefName,
  unsafeRepoPath,
  unsafeRepoRelativePath,
  type StatusEntry,
  type WorkingTreeStatus,
  type Worktree,
} from '../model/index.js';

import { oidFor } from './__fixtures__/dag.js';

import { SyntheticRows, type WipRow } from './index.js';

function entry(
  path: string,
  index: StatusEntry['index'],
  worktree: StatusEntry['worktree'],
  extra: Partial<StatusEntry> = {},
): StatusEntry {
  return {
    path: unsafeRepoRelativePath(path),
    index,
    worktree,
    modes: { head: '100644', index: '100644', worktree: '100644' },
    pathLossy: false,
    ...extra,
  };
}

function status(entries: StatusEntry[], extra: Partial<WorkingTreeStatus> = {}): WorkingTreeStatus {
  return {
    head: { kind: 'branch', ref: unsafeRefName('refs/heads/main'), oid: oidFor('H') },
    entries,
    operation: { kind: 'none' },
    untrackedMode: 'normal',
    truncated: false,
    ...extra,
  };
}

function worktree(path: string, extra: Partial<Worktree> = {}): Worktree {
  return { path: unsafeRepoPath(path), isBare: false, isDetached: false, isMain: false, ...extra };
}

describe('SyntheticRows.wip', () => {
  it('one row per worktree with changes, main first, then by path', () => {
    const rows = SyntheticRows.wip([
      { worktree: worktree('/z/wt b'), status: status([entry('x', '.', 'M')]) },
      { worktree: worktree('/a/wt ü'), status: status([entry('y', 'A', '.')]) },
      {
        worktree: worktree('/repo', {
          isMain: true,
          head: oidFor('H'),
          branch: unsafeRefName('refs/heads/main'),
        }),
        status: status([entry('z', 'M', 'M')]),
      },
    ]);
    expect(rows.map((r) => r.id)).toEqual(['wip:/repo', 'wip:/a/wt ü', 'wip:/z/wt b']);
    const main = rows[0] as WipRow;
    expect(main).toMatchObject({
      kind: 'wip',
      isMain: true,
      parent: oidFor('H'),
      branch: 'refs/heads/main',
    });
    expect(main.counts).toEqual({ staged: 1, unstaged: 1, untracked: 0, conflicted: 0 });
  });

  it('counts staged, unstaged, untracked and conflicted entries; ignores ignored files', () => {
    const [row] = SyntheticRows.wip([
      {
        worktree: worktree('C:\\Users\\dev\\repo', { isMain: true }),
        status: status([
          entry('a', 'M', '.'),
          entry('b', '.', 'D'),
          entry('c', 'R', 'M'),
          entry('new file.txt', '?', '?'),
          entry('build/out', '!', '!'),
          entry('conf', 'U', 'U', { conflict: 'bothModified' }),
          entry('conf2', 'A', 'A', { conflict: 'bothAdded' }),
          entry('conf3', 'D', 'U'),
        ]),
      },
    ]);
    expect((row as WipRow).counts).toEqual({ staged: 2, unstaged: 2, untracked: 1, conflicted: 3 });
    expect((row as WipRow).worktreePath).toBe('C:\\Users\\dev\\repo');
  });

  it('skips clean worktrees and bare ones, keeps unknown status and in-progress operations', () => {
    const rows = SyntheticRows.wip([
      { worktree: worktree('/clean'), status: status([]) },
      { worktree: worktree('/ignored-only'), status: status([entry('x', '!', '!')]) },
      { worktree: worktree('/bare', { isBare: true }) },
      { worktree: worktree('/unknown', { head: oidFor('U') }) },
      {
        worktree: worktree('/merging'),
        status: status([], { operation: { kind: 'merge', heads: [oidFor('X')] } }),
      },
      {
        worktree: worktree('/unborn'),
        status: status([entry('a', 'A', '.')], {
          head: { kind: 'unborn', ref: unsafeRefName('refs/heads/main') },
        }),
      },
    ]);
    expect(rows.map((r) => r.id)).toEqual(['wip:/merging', 'wip:/unborn', 'wip:/unknown']);
    const [merging, unborn, unknown] = rows as WipRow[];
    expect(merging?.operation).toBe('merge');
    expect(merging?.counts).toEqual({ staged: 0, unstaged: 0, untracked: 0, conflicted: 0 });
    expect(unborn?.parent).toBeUndefined();
    expect(unknown?.counts).toBeUndefined();
    expect(unknown?.parent).toBe(oidFor('U'));
    expect(SyntheticRows.wip([])).toEqual([]);
  });

  it('takes the parent from the status HEAD, falling back to the worktree HEAD', () => {
    const rows = SyntheticRows.wip([
      { worktree: worktree('/a', { head: oidFor('old') }), status: status([entry('x', 'M', '.')]) },
      {
        worktree: worktree('/b', { head: oidFor('wt') }),
        status: status([entry('x', 'M', '.')], { head: { kind: 'detached' } }),
      },
    ]) as WipRow[];
    expect(rows.map((r) => r.parent)).toEqual([oidFor('H'), oidFor('wt')]);
  });
});

describe('SyntheticRows.stashes', () => {
  it('maps stashes to rows off their base commit, newest first', () => {
    const rows = SyntheticRows.stashes([
      {
        index: 2,
        oid: oidFor('s2'),
        baseOid: oidFor('b2'),
        indexOid: oidFor('i2'),
        message: 'two',
        time: 3,
      },
      {
        index: 0,
        oid: oidFor('s0'),
        baseOid: oidFor('b0'),
        indexOid: oidFor('i0'),
        untrackedOid: oidFor('u0'),
        message: 'On main: zero',
        time: 9,
      },
    ]);
    expect(rows).toEqual([
      {
        kind: 'stash',
        id: `stash:${oidFor('s0')}`,
        index: 0,
        oid: oidFor('s0'),
        parent: oidFor('b0'),
        message: 'On main: zero',
        time: 9,
      },
      {
        kind: 'stash',
        id: `stash:${oidFor('s2')}`,
        index: 2,
        oid: oidFor('s2'),
        parent: oidFor('b2'),
        message: 'two',
        time: 3,
      },
    ]);
    expect(SyntheticRows.stashes([])).toEqual([]);
  });
});
