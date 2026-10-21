import { describe, expect, it } from 'vitest';

import { CommitGraphStore, type SyntheticRow } from '@git-averse/domain';
import { FakeClock } from '@git-averse/testing';
import { dagOid, dagToCommits } from '@git-averse/testing/arb';

import { batchOf } from './__fixtures__/harness.js';
import { DomainGraphLayout } from './domain-graph-layout.js';
import {
  buildRows,
  emptyPlacement,
  locate,
  placeSynthetic,
  viewLength,
  viewOfStore,
} from './graph-rows.js';

/** Commits 0 (root), 1 (on 0), 2 (on 0), 3 = merge(1, 2): rows 3, 2, 1, 0 newest first. */
async function diamond() {
  const commits = dagToCommits({ parents: [[], [0], [0], [1, 2]] });
  const store = new CommitGraphStore({ oidLen: 20 });
  store.append(batchOf(commits));
  const layout = new DomainGraphLayout(store, { compact: false }, new FakeClock());
  const r = await layout.extend(store, 0, store.length, { compact: false });
  if (!r.ok) throw new Error(r.error.code);
  return { store, lanes: r.value };
}

function stash(index: number, parent: number): SyntheticRow {
  return {
    kind: 'stash',
    id: `stash:${String(index)}`,
    index,
    oid: dagOid(100 + index),
    parent: dagOid(parent),
    message: `stash ${String(index)}`,
    time: 1000 + index,
  };
}

describe('placeSynthetic / locate / viewOfStore', () => {
  it('without synthetic rows view rows are store rows', () => {
    expect(placeSynthetic([], () => 0, 5)).toBe(emptyPlacement);
    expect(locate(emptyPlacement, 3)).toEqual({ kind: 'store', row: 3 });
    expect(viewOfStore(emptyPlacement, 3)).toBe(3);
  });

  it('orders by parent row, keeping input order within a parent; drops unplaceable rows', () => {
    const rows: SyntheticRow[] = [
      stash(0, 2),
      { kind: 'wip', id: 'wip:/a', worktreePath: '/a' as never, isMain: true, parent: dagOid(3) },
      stash(1, 9),
      stash(2, 3),
      { kind: 'stash', id: 's', index: 3, oid: dagOid(7), parent: dagOid(8), message: '', time: 0 },
    ];
    const rowOf = new Map([
      [dagOid(3), 0],
      [dagOid(2), 1],
      [dagOid(9), 7],
    ]);
    const p = placeSynthetic(rows, (oid) => rowOf.get(oid) ?? -1, 4);
    expect(p.rows.map((r) => r.id)).toEqual(['wip:/a', 'stash:2', 'stash:0']);
    expect(p.at).toEqual([0, 0, 1]);
    expect(viewLength({ laidOut: 4, placement: p })).toBe(7);
    expect([0, 1, 2, 3, 4, 5, 6].map((v) => locate(p, v))).toEqual([
      { kind: 'synthetic', index: 0 },
      { kind: 'synthetic', index: 1 },
      { kind: 'store', row: 0 },
      { kind: 'synthetic', index: 2 },
      { kind: 'store', row: 1 },
      { kind: 'store', row: 2 },
      { kind: 'store', row: 3 },
    ]);
    expect([0, 1, 2, 3].map((s) => viewOfStore(p, s))).toEqual([2, 4, 5, 6]);
  });
});

describe('buildRows', () => {
  it('a synthetic row above a commit that a line already reaches takes a new column', async () => {
    const { store, lanes } = await diamond();
    const base = store.indexOf(dagOid(0));
    expect(base).toBe(3);
    const placement = placeSynthetic([stash(0, 0)], (oid) => store.indexOf(oid), store.length);
    const src = {
      store,
      lanes,
      laidOut: store.length,
      labels: new Map(),
      placement,
      nullOid: dagOid(-1),
    };
    const rows = buildRows(src, 0, viewLength(src)).rows;
    expect(rows.map((r) => r.synthetic?.kind ?? r.subject)).toEqual([
      'c3',
      'c2',
      'c1',
      'stash',
      'c0',
    ]);
    const s = rows[3];
    const rootLane = rows[4]?.lane ?? -1;
    const above = rows[2]?.edges.map((e) => e.toLane) ?? [];
    expect(above).toContain(rootLane);
    // The commit's column is busy: the stash row uses a column right of every busy one.
    expect(s?.lane).toBeGreaterThan(Math.max(...above));
    expect(s?.edges).toContainEqual({
      fromLane: s?.lane,
      toLane: rootLane,
      toRow: 4,
      kind: 'parent',
    });
    // Lines from row c1 pass through the stash row unchanged.
    for (const lane of above) {
      expect(s?.edges.some((e) => e.fromLane === lane && e.toLane === lane)).toBe(true);
    }
    expect(s).toMatchObject({ oid: dagOid(100), time: 1000, subject: 'stash 0', authorId: -1 });
  });

  it('a WIP row without parent goes above rows anchored at the first commit (regression)', async () => {
    const { store, lanes } = await diamond();
    const top = store.oidAt(0);
    const rows: SyntheticRow[] = [
      { kind: 'wip', id: 'wip:/a', worktreePath: '/a' as never, isMain: true, parent: top },
      { kind: 'wip', id: 'wip:/b', worktreePath: '/b' as never, isMain: false },
    ];
    const placement = placeSynthetic(rows, (oid) => store.indexOf(oid), store.length);
    expect(placement.rows.map((r) => r.id)).toEqual(['wip:/b', 'wip:/a']);
    const src = { store, lanes, laidOut: 4, labels: new Map(), placement, nullOid: dagOid(-1) };
    const built = buildRows(src, 0, 3).rows;
    expect(built[0]?.edges).toEqual([]);
    expect(built[1]?.edges).toEqual([
      { fromLane: built[2]?.lane, toLane: built[2]?.lane, toRow: 2, kind: 'parent' },
    ]);
  });

  it('rows without a layout yet have no edges and lane 0', async () => {
    const { store } = await diamond();
    const src = {
      store,
      lanes: undefined,
      laidOut: store.length,
      labels: new Map(),
      placement: placeSynthetic(
        [{ kind: 'wip', id: 'w', worktreePath: '/w' as never, isMain: true }],
        () => -1,
        4,
      ),
      nullOid: dagOid(-1),
    };
    const rows = buildRows(src, 0, 5).rows;
    expect(rows[0]).toMatchObject({ oid: dagOid(-1), lane: 0, edges: [], subject: '', time: 0 });
    expect(rows.slice(1).every((r) => r.edges.length === 0 && r.lane === 0)).toBe(true);
  });

  it('collects the authors of the window only', async () => {
    const { store, lanes } = await diamond();
    const src = {
      store,
      lanes,
      laidOut: 4,
      labels: new Map(),
      placement: emptyPlacement,
      nullOid: dagOid(-1),
    };
    const { authors, rows } = buildRows(src, 1, 2);
    expect(rows).toHaveLength(1);
    expect([...authors.keys()]).toEqual([rows[0]?.authorId]);
  });
});
