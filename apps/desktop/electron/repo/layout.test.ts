import type { CommitSummaryDto, RefDto, RefsViewDto, StatusDto } from '@git-averse/api';
import { describe, expect, it } from 'vitest';

import {
  laneColor,
  LANE_COLORS,
  buildSnapshot,
  conflictedPaths,
  initialsOf,
  MAX_MERGED_ROWS,
  operationOf,
  shortRef,
  wipFiles,
} from './layout.js';

const oid = (n: number): string => n.toString(16).padStart(40, '0');

let t = 1_700_000_000;
function c(
  n: number,
  parents: number[],
  subject = `c${n}`,
  email = 'ana@example.dev',
): CommitSummaryDto {
  t += 60;
  return {
    oid: oid(n),
    parents: parents.map(oid),
    author: {
      name: email === 'ana@example.dev' ? 'Ana Ruiz' : 'Kenji Mori',
      email,
      time: t,
      offsetMinutes: 0,
    },
    subject,
  };
}

function ref(name: string, n: number, extra: Partial<RefDto> = {}): RefDto {
  return { name, oid: oid(n), objectType: 'commit', isHead: false, ...extra };
}

function refsView(o: Partial<RefsViewDto>): RefsViewDto {
  return {
    head: { kind: 'branch', ref: 'refs/heads/main', oid: oid(1) },
    local: [],
    remotes: [],
    tags: [],
    stashes: [],
    counts: { local: 0, remote: 0, tags: 0, stashes: 0 },
    generations: { refs: 0, head: 0, stash: 0 },
    ...o,
  };
}

const cleanStatus: StatusDto = {
  head: { kind: 'branch', ref: 'refs/heads/main' },
  entries: [],
  operation: { kind: 'none' },
  untrackedMode: 'all',
  truncated: false,
};

type Entry = StatusDto['entries'][number];
const entry = (
  path: string,
  index: Entry['index'],
  worktree: Entry['worktree'],
  extra: Partial<Entry> = {},
): Entry => ({
  path,
  index,
  worktree,
  modes: { head: '100644', index: '100644', worktree: '100644' },
  pathLossy: false,
  ...extra,
});

/** Newest first, like `git log --date-order`. */
function history(...cs: CommitSummaryDto[]): CommitSummaryDto[] {
  return [...cs].reverse();
}

describe('helpers', () => {
  it('shortens ref names and builds initials', () => {
    expect(shortRef('refs/heads/feature/x')).toBe('feature/x');
    expect(shortRef('refs/remotes/origin/main')).toBe('origin/main');
    expect(shortRef('refs/tags/v1')).toBe('v1');
    expect(initialsOf('Ana Ruiz')).toBe('AR');
    expect(initialsOf('kenji.mori')).toBe('KM');
    expect(initialsOf('priya')).toBe('PR');
    expect(initialsOf('')).toBe('?');
  });

  it('gives trunk branches fixed colours and others a stable one', () => {
    expect(laneColor('main')).toBe(LANE_COLORS[0]);
    expect(laneColor('origin/master')).toBe(LANE_COLORS[0]);
    expect(laneColor('develop')).toBe(LANE_COLORS[1]);
    expect(laneColor('feature/x')).toBe(laneColor('feature/x'));
    expect([LANE_COLORS[0], LANE_COLORS[1]]).not.toContain(laneColor('feature/x'));
  });

  it('maps status entries to staged, unstaged and partial files', () => {
    const files = wipFiles({
      ...cleanStatus,
      entries: [
        entry('staged.ts', 'M', '.'),
        entry('both.ts', 'M', 'M'),
        entry('work.ts', '.', 'M'),
        entry('new.ts', '?', '?'),
        entry('added.ts', 'A', '.'),
        entry('gone.ts', '.', 'D'),
        entry('ignored.log', '!', '!'),
        entry('conflict.ts', 'U', 'U', { conflict: 'bothModified' }),
      ],
    });
    expect(files).toEqual([
      { p: 'staged.ts', s: 'M', st: 's' },
      { p: 'both.ts', s: 'M', st: 'partial' },
      { p: 'work.ts', s: 'M', st: 'u' },
      { p: 'new.ts', s: 'A', st: 'u' },
      { p: 'added.ts', s: 'A', st: 's' },
      { p: 'gone.ts', s: 'D', st: 'u' },
      { p: 'conflict.ts', s: 'C', st: 'u' },
    ]);
    expect(conflictedPaths({ ...cleanStatus, entries: [entry('x', 'U', 'U')] })).toEqual(['x']);
  });

  it('reports the operation in progress', () => {
    expect(operationOf(cleanStatus)).toEqual({ kind: 'none' });
    expect(
      operationOf({
        ...cleanStatus,
        operation: { kind: 'rebase', interactive: false, current: 2, total: 3, onto: 'abc' },
      }),
    ).toEqual({ kind: 'rebase', current: 2, total: 3, onto: 'abc' });
    expect(operationOf({ ...cleanStatus, operation: { kind: 'merge', heads: [] } })).toEqual({
      kind: 'merge',
    });
  });
});

describe('buildSnapshot', () => {
  it('gives each branch a lane by first parents, oldest commits first', () => {
    // main: 1 - 2 - 5(merge of 4)   feature: 2 - 3 - 4
    const commits = history(
      c(1, []),
      c(2, [1]),
      c(3, [2]),
      c(4, [3]),
      c(5, [2, 4], 'Merge feature'),
    );
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/home/ana/code/demo',
      commits,
      complete: true,
      refs: refsView({
        head: { kind: 'branch', ref: 'refs/heads/main', oid: oid(5) },
        local: [ref('refs/heads/main', 5, { isHead: true }), ref('refs/heads/feature', 4)],
      }),
      status: cleanStatus,
    });
    expect(snap.name).toBe('demo');
    expect(snap.lanes.map((l) => l.name)).toEqual(['main', 'feature']);
    expect(snap.head).toBe(0);
    expect(snap.headName).toBe('main');
    const lane = (n: number): number | undefined => snap.commits.find((x) => x.id === oid(n))?.lane;
    expect([1, 2, 5].map(lane)).toEqual([0, 0, 0]);
    expect([3, 4].map(lane)).toEqual([1, 1]);
    expect(snap.commits.map((x) => x.col)).toEqual([0, 1, 2, 3, 4]);
    expect(snap.commits[0]?.ts).toBe(commits[4]!.author.time * 1000);
    expect(snap.authors['ana@example.dev']).toMatchObject({ name: 'Ana Ruiz', initials: 'AR' });
    expect(snap.complete).toBe(true);
    expect(snap.loaded).toBe(5);
  });

  it('places merged-and-deleted branches in packed "merged branches" rows', () => {
    // main: 1 - 2 - 4(merge of 3) - 5 - 7(merge of 6); 3 and 6 belong to deleted branches
    const commits = history(
      c(1, []),
      c(2, [1]),
      c(3, [2]),
      c(4, [2, 3]),
      c(5, [4]),
      c(6, [5]),
      c(7, [5, 6]),
    );
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      commits,
      complete: true,
      refs: refsView({
        head: { kind: 'branch', ref: 'refs/heads/main', oid: oid(7) },
        local: [ref('refs/heads/main', 7)],
      }),
      status: cleanStatus,
    });
    expect(snap.lanes.map((l) => l.name)).toEqual(['main', 'merged branches']);
    expect(snap.lanes[1]?.kind).toBe('merged');
    // Both side branches share one row: they do not overlap in time.
    expect(snap.commits.find((x) => x.id === oid(3))?.lane).toBe(1);
    expect(snap.commits.find((x) => x.id === oid(6))?.lane).toBe(1);
  });

  it('caps merged rows; overlapping chains still get a row', () => {
    // MAX_MERGED_ROWS + 1 side branches that all overlap: 1 is the base, each i merges at the end.
    const n = MAX_MERGED_ROWS + 1;
    const sides = Array.from({ length: n }, (_v, i) => c(10 + i, [1]));
    const merges: CommitSummaryDto[] = [];
    let prev = 1;
    sides.forEach((s, i) => {
      const m = c(100 + i, [prev, Number.parseInt(s.oid, 16)]);
      merges.push(m);
      prev = 100 + i;
    });
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      commits: history(c(1, []), ...sides, ...merges),
      complete: true,
      refs: refsView({
        head: { kind: 'branch', ref: 'refs/heads/main', oid: oid(prev) },
        local: [ref('refs/heads/main', prev)],
      }),
      status: cleanStatus,
    });
    expect(snap.lanes.filter((l) => l.kind === 'merged')).toHaveLength(MAX_MERGED_ROWS);
    expect(snap.commits.every((x) => x.lane >= 0 && x.lane < snap.lanes.length)).toBe(true);
  });

  it('orders primary branches first and shows tracked remotes as markers', () => {
    const commits = history(c(1, []), c(2, [1]), c(3, [2]), c(4, [1]));
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      commits,
      complete: false,
      refs: refsView({
        head: { kind: 'branch', ref: 'refs/heads/topic', oid: oid(4) },
        local: [
          ref('refs/heads/topic', 4, { isHead: true }),
          ref('refs/heads/main', 3, {
            upstream: 'refs/remotes/origin/main',
            track: { ahead: 1, behind: 0 },
          }),
        ],
        remotes: [
          {
            remote: 'origin',
            refs: [
              ref('refs/remotes/origin/main', 2),
              ref('refs/remotes/origin/HEAD', 2),
              ref('refs/remotes/origin/wip', 1),
            ],
          },
        ],
        tags: [ref('refs/tags/v1', 9, { objectType: 'tag', peeled: oid(2) })],
      }),
      status: cleanStatus,
    });
    expect(snap.lanes.map((l) => l.name)).toEqual(['main', 'topic']);
    expect(snap.head).toBe(1);
    expect(snap.lanes[0]).toMatchObject({
      up: 'origin/main',
      remote: oid(2),
      ahead: 1,
      behind: 0,
      kind: 'local',
    });
    // origin/wip points at a commit main already owns: a pill, not a lane.
    expect(snap.refs).toEqual([{ name: 'origin/wip', at: oid(1) }]);
    expect(snap.commits.find((x) => x.id === oid(2))?.tags).toEqual(['v1']);
    expect(snap.remotes).toEqual([
      {
        remote: 'origin',
        branches: [
          { name: 'origin/main', at: oid(2) },
          { name: 'origin/wip', at: oid(1) },
        ],
      },
    ]);
    expect(snap.complete).toBe(false);
    expect(snap.branches).toEqual([
      {
        name: 'main',
        at: oid(3),
        current: false,
        upstream: 'origin/main',
        ahead: 1,
        behind: 0,
        lane: 0,
      },
      { name: 'topic', at: oid(4), current: true, upstream: null, ahead: 0, behind: 0, lane: 1 },
    ]);
  });

  it('a branch whose tip another lane owns becomes a pill; the HEAD branch always has a lane', () => {
    const commits = history(c(1, []), c(2, [1]));
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      commits,
      complete: true,
      refs: refsView({
        head: { kind: 'branch', ref: 'refs/heads/new', oid: oid(2) },
        local: [
          ref('refs/heads/main', 2),
          ref('refs/heads/new', 2, { isHead: true }),
          ref('refs/heads/old', 1),
        ],
      }),
      status: cleanStatus,
    });
    // `main` (a primary branch) owns the history; `new` is checked out, so it keeps an (empty)
    // lane for the working changes; `old` points at a commit main owns.
    expect(snap.lanes.map((l) => l.name)).toEqual(['main', 'new']);
    expect(snap.head).toBe(1);
    expect(snap.refs.map((r) => r.name)).toEqual(['old']);
  });

  it('checking out another branch keeps the trunk and every lane colour', () => {
    // main: 1 - 2 - 4   feature: 2 - 3
    const commits = history(c(1, []), c(2, [1]), c(3, [2]), c(4, [2]));
    const at = (headRef: string) =>
      buildSnapshot({
        repoId: 'r1',
        path: '/x',
        commits,
        complete: true,
        refs: refsView({
          head: { kind: 'branch', ref: headRef, oid: oid(3) },
          local: [ref('refs/heads/main', 4), ref('refs/heads/feature', 3)],
        }),
        status: cleanStatus,
      });
    const onMain = at('refs/heads/main');
    const onFeature = at('refs/heads/feature');
    const laneName = (s: typeof onMain, n: number) =>
      s.lanes[s.commits.find((x) => x.id === oid(n))!.lane]?.name;
    for (const s of [onMain, onFeature]) {
      expect([1, 2, 4].map((n) => laneName(s, n))).toEqual(['main', 'main', 'main']);
      expect(laneName(s, 3)).toBe('feature');
    }
    const colors = (s: typeof onMain) => Object.fromEntries(s.lanes.map((l) => [l.name, l.color]));
    expect(colors(onFeature)).toEqual(colors(onMain));
    expect(onFeature.lanes[onFeature.head]?.name).toBe('feature');
  });

  it('detached HEAD gets its own lane', () => {
    const commits = history(c(1, []), c(2, [1]), c(3, [1]));
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      commits,
      complete: true,
      refs: refsView({
        head: { kind: 'detached', oid: oid(3) },
        local: [ref('refs/heads/main', 2)],
      }),
      status: { ...cleanStatus, head: { kind: 'detached', oid: oid(3) } },
    });
    expect(snap.headState).toBe('detached');
    expect(snap.lanes[snap.head]?.kind).toBe('detached');
    expect(snap.headName).toBe(oid(3).slice(0, 7));
  });

  it('an unborn repository has one empty lane', () => {
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      commits: [],
      complete: true,
      refs: refsView({ head: { kind: 'unborn', ref: 'refs/heads/main' } }),
      status: { ...cleanStatus, entries: [entry('a.txt', '?', '?')] },
    });
    expect(snap.lanes.map((l) => l.name)).toEqual(['main']);
    expect(snap.commits).toEqual([]);
    expect(snap.wip).toEqual([{ p: 'a.txt', s: 'A', st: 'u' }]);
  });

  it('caps branch lanes and keeps the rest as pills', () => {
    const tips = Array.from({ length: 30 }, (_v, i) => c(10 + i, [1]));
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      commits: history(c(1, []), ...tips),
      complete: true,
      refs: refsView({
        head: { kind: 'branch', ref: 'refs/heads/b0', oid: oid(10) },
        local: tips.map((tip, i) => ref(`refs/heads/b${i}`, Number.parseInt(tip.oid, 16))),
      }),
      status: cleanStatus,
    });
    expect(snap.lanes.filter((l) => l.kind === 'local').length).toBeLessThanOrEqual(16);
    expect(snap.refs.length).toBeGreaterThan(0);
    expect(snap.commits.every((x) => x.lane < snap.lanes.length)).toBe(true);
  });

  it('maps stashes and leaves their commits out of the history', () => {
    const snap = buildSnapshot({
      repoId: 'r1',
      path: '/x',
      // 50 is the stash commit, 51 its index commit, 52 its untracked-files commit.
      commits: history(c(1, []), c(51, [1]), c(52, []), c(50, [1, 51, 52])),
      complete: true,
      refs: refsView({
        local: [ref('refs/heads/main', 1)],
        stashes: [
          {
            index: 0,
            oid: oid(50),
            baseOid: oid(1),
            indexOid: oid(51),
            untrackedOid: oid(52),
            message: 'WIP on main',
            time: 1,
          },
        ],
      }),
      status: cleanStatus,
    });
    expect(snap.stashes).toEqual([{ base: oid(1), msg: 'WIP on main', files: [] }]);
    expect(snap.commits.map((x) => x.id)).toEqual([oid(1)]);
    expect(snap.lanes.map((l) => l.name)).toEqual(['main']);
  });
});
