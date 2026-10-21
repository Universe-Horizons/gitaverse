import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import {
  SteppingClock,
  batchOf,
  commitsOf,
  edgesAt,
  frozenClock,
  oidFor,
  snapshotRows,
  storeOf,
  syntheticHistory,
} from './__fixtures__/dag.js';
import { edgeContinuityViolations, laneUniquenessViolations } from './__fixtures__/invariants.js';

import {
  CommitGraphStore,
  EDGE_WORDS,
  LaneLayout,
  UNLOADED_ROW,
  edgeKinds,
  readEdge,
  rowEdges,
  type GraphStoreView,
  type LaneLayoutOptions,
  type LaneRows,
} from './index.js';

/** A GraphStoreView delegating to `store`, with `indexOf` (and optionally `parentsOf`) replaced. */
function viewOver(
  store: GraphStoreView,
  indexOf: (oid: Parameters<GraphStoreView['indexOf']>[0]) => number,
  parentsOf: (i: number) => Uint32Array = (i) => store.parentsOf(i),
): GraphStoreView {
  return {
    get length() {
      return store.length;
    },
    oidLen: store.oidLen,
    get bytes() {
      return store.bytes;
    },
    authors: store.authors,
    indexOf,
    oidAt: (i) => store.oidAt(i),
    parentsOf,
    parentOidAt: (i, slot) => store.parentOidAt(i, slot),
    authorAt: (i) => store.authorAt(i),
    timeAt: (i) => store.timeAt(i),
    subjectAt: (i) => store.subjectAt(i),
    isMergeAt: (i) => store.isMergeAt(i),
  };
}

async function layoutOf(
  store: GraphStoreView,
  opts: LaneLayoutOptions = { compact: false },
): Promise<LaneRows> {
  const r = await new LaneLayout(store, opts, frozenClock).extend(0, store.length);
  if (!r.ok) throw new Error(r.error.message.fallback);
  return r.value;
}

const merge = commitsOf(`
  m: c f
  f: e
  c: b
  e: b
  b: a
  a:
`);

describe('LaneLayout basics', () => {
  it('lays out an empty store', async () => {
    const store = new CommitGraphStore({ oidLen: 20 });
    const r = await new LaneLayout(store, { compact: false }, frozenClock).extend(0, 0);
    expect(r.ok && r.value.lane.length).toBe(0);
    expect(r.ok && [...r.value.edgeOffsets]).toEqual([0]);
  });

  it('puts a linear history in one lane with first-parent edges', async () => {
    const store = storeOf(commitsOf('c: b\nb: a\na:'));
    const rows = await layoutOf(store);
    expect([...rows.lane]).toEqual([0, 0, 0]);
    expect(new Set(rows.color).size).toBe(1);
    expect(rowEdges(rows, 0)).toEqual([{ fromLane: 0, toLane: 0, toRow: 1, kind: 'parent' }]);
    expect(rowEdges(rows, 2)).toEqual([]);
    expect(rows.edges.length).toBe(2 * EDGE_WORDS);
  });

  it('draws a merge as a merge edge to a new lane and converges at the fork point', async () => {
    const store = storeOf(merge);
    const rows = await layoutOf(store);
    expect([...rows.lane]).toEqual([0, 1, 0, 1, 0, 0]);
    expect(rowEdges(rows, 0)).toEqual([
      { fromLane: 0, toLane: 0, toRow: 2, kind: 'parent' },
      { fromLane: 0, toLane: 1, toRow: 1, kind: 'merge' },
    ]);
    // e (lane 1) and c's line both reach b at row 4 in lane 0.
    expect(rowEdges(rows, 3)).toEqual([
      { fromLane: 0, toLane: 0, toRow: 4, kind: 'parent' },
      { fromLane: 1, toLane: 0, toRow: 4, kind: 'parent' },
    ]);
    // The second-parent line keeps the merge colour distinct from the main line.
    expect(rows.color[1]).not.toBe(rows.color[0]);
  });

  it('joins a merge parent into a line that already waits for it', async () => {
    // Both x and m need b; m's second parent reuses x's line (a diagonal join).
    const store = storeOf(commitsOf('x: b\nm: c b\nc: b\nb:'));
    const rows = await layoutOf(store);
    expect([...rows.lane]).toEqual([0, 1, 1, 0]);
    expect(rowEdges(rows, 1)).toEqual([
      { fromLane: 0, toLane: 0, toRow: 3, kind: 'parent' },
      { fromLane: 1, toLane: 0, toRow: 3, kind: 'merge' },
      { fromLane: 1, toLane: 1, toRow: 2, kind: 'parent' },
    ]);
  });

  it('lines to parents that are not loaded have toRow UNLOADED_ROW', async () => {
    const store = storeOf(merge.slice(0, 2));
    const rows = await layoutOf(store);
    expect(rowEdges(rows, 1)).toEqual([
      { fromLane: 0, toLane: 0, toRow: UNLOADED_ROW, kind: 'parent' },
      { fromLane: 1, toLane: 1, toRow: UNLOADED_ROW, kind: 'parent' },
    ]);
  });

  it('exposes the edge kinds', () => {
    expect(edgeKinds).toEqual(['parent', 'merge']);
    const edges = new Uint32Array([3 | (5 << 16), 0x80000000 | 7]);
    expect(readEdge(edges, 0)).toEqual({ fromLane: 3, toLane: 5, toRow: 7, kind: 'merge' });
  });

  it('ignores a parent listed above its child (order violation) and a self-parent', async () => {
    // a is loaded before its child b: no line can be drawn upwards.
    const store = storeOf(commitsOf('a:\nb: a\nc: c'));
    const rows = await layoutOf(store);
    expect([...rows.lane]).toEqual([0, 0, 0]);
    expect(rows.edges.length).toBe(0);
  });

  it('starts a new lane for an orphan root and frees it after the root', async () => {
    const store = storeOf(commitsOf('x: w\ny:\nw:'));
    const rows = await layoutOf(store);
    expect([...rows.lane]).toEqual([0, 1, 0]);
    expect(rowEdges(rows, 1)).toEqual([{ fromLane: 0, toLane: 0, toRow: 2, kind: 'parent' }]);
  });

  it('clamps columns at maxLanes - 1', async () => {
    const store = storeOf(commitsOf('o: a b c d\nd:\nc:\nb:\na:'));
    const rows = await layoutOf(store, { compact: false, maxLanes: 2 });
    expect(Math.max(...rows.lane)).toBe(1);
    for (let r = 0; r < store.length; r += 1) {
      for (const e of edgesAt(rows, r)) expect(Math.max(e.fromLane, e.toLane)).toBeLessThan(2);
    }
    const wide = await layoutOf(store, { compact: false, maxLanes: 0 });
    expect(Math.max(...wide.lane)).toBe(0);
    const unclamped = await layoutOf(store, { compact: false, maxLanes: 1e9 });
    expect(Math.max(...unclamped.lane)).toBe(3);
  });

  it('compact mode closes the gap a finished line leaves', async () => {
    const commits = commitsOf('x2: x1\ny2: y1\nz2: z1\ny1:\nx1: x0\nz1: x0\nx0:');
    const loose = await layoutOf(storeOf(commits), { compact: false });
    const tight = await layoutOf(storeOf(commits), { compact: true });
    expect([...loose.lane]).toEqual([0, 1, 2, 1, 0, 2, 0]);
    expect([...tight.lane]).toEqual([0, 1, 2, 1, 0, 1, 0]);
  });

  it('pins a branch to column 0 even before its tip is loaded', async () => {
    const commits = commitsOf('x: b\np: b\nb:');
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append(batchOf(commits.slice(0, 1)));
    const layout = new LaneLayout(
      store,
      { compact: false, pinnedBranchTip: oidFor('p') },
      frozenClock,
    );
    expect((await layout.extend(0, 1)).ok).toBe(true);
    expect([...layout.rows.lane]).toEqual([1]);
    store.append(batchOf(commits.slice(1)));
    expect((await layout.extend(0, store.length)).ok).toBe(true);
    expect([...layout.rows.lane]).toEqual([1, 0, 0]);
    const fresh = await layoutOf(store, { compact: false, pinnedBranchTip: oidFor('p') });
    expect(snapshotRows(layout.rows)).toEqual(snapshotRows(fresh));
  });

  it('a pinned tip that is never loaded only reserves column 0', async () => {
    const store = storeOf(merge);
    const rows = await layoutOf(store, { compact: true, pinnedBranchTip: oidFor('nope') });
    expect(Math.min(...rows.lane)).toBe(1);
  });
});

describe('LaneLayout incremental behaviour', () => {
  it('rejects bad ranges with InvalidArgument', async () => {
    const store = storeOf(merge);
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    for (const [from, to] of [
      [-1, 2],
      [3, 2],
      [0, 7],
      [0.5, 2],
      [0, Number.NaN],
    ] as const) {
      const r = await layout.extend(from, to);
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.code).toBe('InvalidArgument');
        expect(r.error.message.key).toBe('error.graph.layoutRange');
      }
    }
    expect(layout.length).toBe(0);
  });

  it('returns rows already laid out without recomputing', async () => {
    const store = storeOf(merge);
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    await layout.extend(0, 6);
    const again = await layout.extend(2, 4);
    expect(again.ok && again.value.lane.length).toBe(6);
  });

  it('returns Cancelled when the signal is already aborted', async () => {
    const store = storeOf(merge);
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    const ac = new AbortController();
    ac.abort();
    const r = await layout.extend(0, store.length, { signal: ac.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(layout.length).toBe(0);
  });

  it('reports Timeout when the signal aborted with a timeout reason', async () => {
    const store = storeOf(merge);
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    const ac = new AbortController();
    ac.abort(AppError.timeout(5));
    const r = await layout.extend(0, store.length, { signal: ac.signal });
    expect(!r.ok && r.error.code).toBe('Timeout');
  });

  it('honours timeoutMs on the injected clock and reports Timeout', async () => {
    const store = storeOf(syntheticHistory(400, 7));
    // A timeout of 0 aborts before any row is laid out.
    const none = new LaneLayout(store, { compact: false }, frozenClock);
    const r0 = await none.extend(0, store.length, { timeoutMs: 0 });
    expect(!r0.ok && r0.error.code).toBe('Timeout');
    expect(none.length).toBe(0);
    // 1 ms per now(): the layout yields after ~8 rows; the timeout timer was queued before that
    // yield's timer, so it fires first and the check after the pause sees the abort.
    const clock = new SteppingClock(1);
    const layout = new LaneLayout(store, { compact: false }, clock);
    const r = await layout.extend(0, store.length, { timeoutMs: 50 });
    expect(!r.ok && r.error.code).toBe('Timeout');
    expect(layout.length).toBeGreaterThan(0);
    expect(layout.length).toBeLessThan(store.length);
    // Without a timeout the same layout finishes, identically to an uninterrupted run.
    const done = await layout.extend(0, store.length);
    expect(done.ok).toBe(true);
    expect(snapshotRows(layout.rows)).toEqual(snapshotRows(await layoutOf(store)));
    // A timeout that does not fire is released when the call ends (no timer left behind).
    const quiet = new SteppingClock(1);
    const short = new LaneLayout(store, { compact: false }, quiet);
    expect((await short.extend(0, 5, { timeoutMs: 1000 })).ok).toBe(true);
    expect(quiet.timers).toBe(1);
    expect(quiet.released).toBe(1);
  });

  it('yields every ~8 ms of clock time and stops at a yield when cancelled', async () => {
    const commits = syntheticHistory(400, 7);
    const store = storeOf(commits);
    const ac = new AbortController();
    let timers = 0;
    // 1 ms per now(): a yield roughly every 8 rows.
    const clock = new SteppingClock(1, () => {
      timers += 1;
      if (timers === 3) ac.abort();
    });
    const layout = new LaneLayout(store, { compact: false }, clock);
    // A timeout that never fires is linked with the caller's signal: the abort is still Cancelled.
    const r = await layout.extend(0, store.length, {
      signal: ac.signal,
      timeoutMs: Number.POSITIVE_INFINITY,
    });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(layout.length).toBeGreaterThan(8);
    expect(layout.length).toBeLessThan(40);
    // Resuming later finishes the job with the same result as an uninterrupted run.
    const done = await layout.extend(0, store.length);
    expect(done.ok).toBe(true);
    expect(snapshotRows(layout.rows)).toEqual(snapshotRows(await layoutOf(store)));
    expect(clock.timers).toBeGreaterThan(400 / 16);
  });

  it('queues concurrent extends', async () => {
    const store = storeOf(syntheticHistory(300, 3));
    const layout = new LaneLayout(store, { compact: true }, new SteppingClock(4));
    const [a, b] = await Promise.all([layout.extend(0, 150), layout.extend(0, 300)]);
    expect(a.ok && b.ok).toBe(true);
    expect(layout.length).toBe(300);
    expect(snapshotRows(layout.rows)).toEqual(
      snapshotRows(await layoutOf(store, { compact: true })),
    );
  });

  it('a defect in one extend does not block later ones', async () => {
    const store = storeOf(merge);
    let fail = true;
    const flaky = viewOver(
      store,
      (oid) => store.indexOf(oid),
      (i) => {
        if (fail) throw new Error('boom');
        return store.parentsOf(i);
      },
    );
    const layout = new LaneLayout(flaky, { compact: false }, frozenClock);
    await expect(layout.extend(0, 6)).rejects.toThrow('boom');
    fail = false;
    layout.invalidateFrom(0);
    expect((await layout.extend(0, 6)).ok).toBe(true);
  });

  it('invalidateFrom recomputes from the nearest checkpoint', async () => {
    const store = storeOf(syntheticHistory(1200, 11));
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    await layout.extend(0, store.length);
    const before = snapshotRows(layout.rows);
    layout.invalidateFrom(5000); // beyond the laid-out rows: no-op
    expect(layout.length).toBe(1200);
    layout.invalidateFrom(700);
    expect(layout.length).toBe(512);
    await layout.extend(0, store.length);
    expect(snapshotRows(layout.rows)).toEqual(before);
    layout.invalidateFrom(512); // exactly at a checkpoint: that checkpoint is kept
    expect(layout.length).toBe(512);
    await layout.extend(0, store.length);
    expect(snapshotRows(layout.rows)).toEqual(before);
    layout.invalidateFrom(-3);
    expect(layout.length).toBe(0);
    await layout.extend(0, 10);
    expect([...layout.rows.lane]).toEqual(before.lane.slice(0, 10));
  });

  it('re-targets lines to parents that load later, also across checkpoints', async () => {
    const commits = syntheticHistory(1500, 5);
    const full = storeOf(commits);
    const expected = snapshotRows(await layoutOf(full));
    const store = new CommitGraphStore({ oidLen: 20 });
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    for (let at = 0; at < commits.length; at += 333) {
      store.append(batchOf(commits.slice(at, at + 333)));
      // Lay out a bit less than what is loaded, then everything.
      await layout.extend(0, Math.max(0, store.length - 100));
      const mid = layout.rows;
      expect(laneUniquenessViolations(mid)).toEqual([]);
      await layout.extend(0, store.length);
      expect(edgeContinuityViolations(store, layout.rows)).toEqual([]);
    }
    expect(snapshotRows(layout.rows)).toEqual(expected);
  });

  it('starts over after a prepend', async () => {
    const commits = commitsOf('n2: n1\nn1: m\nm: c f\nf: e\nc: b\ne: b\nb: a\na:');
    const store = storeOf(commits.slice(2));
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    await layout.extend(0, store.length);
    store.prepend(batchOf(commits.slice(0, 2)));
    await layout.extend(0, store.length);
    expect(snapshotRows(layout.rows)).toEqual(snapshotRows(await layoutOf(storeOf(commits))));
  });

  it('detects a prepend when the layout stopped short of the store end', async () => {
    // Not at the frontier: only the changed first row can reveal that every row moved.
    const commits = syntheticHistory(600, 13);
    const store = storeOf(commits);
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    await layout.extend(0, 300);
    const top = [
      { name: 'n2', parents: ['n1'] },
      { name: 'n1', parents: [commits[0]?.name ?? ''] },
    ];
    store.prepend(batchOf(top));
    await layout.extend(0, store.length);
    const fresh = await layoutOf(storeOf([...top, ...commits]));
    expect(snapshotRows(layout.rows)).toEqual(snapshotRows(fresh));
  });

  it('after a frontier invalidation, edges below the restored checkpoint still get their rows', async () => {
    // A chain c0..c299 where every 10th commit also merges a parent f<k> that loads only with
    // the second batch: 30 lines stay pending across the checkpoint at row 256, with edges in
    // rows 0..299 that must be patched once the parents load.
    const chain = Array.from({ length: 300 }, (_, i) => ({
      name: `c${i}`,
      parents: i % 10 === 0 ? [`c${i + 1}`, `f${i / 10}`] : [`c${i + 1}`],
    }));
    const roots = Array.from({ length: 30 }, (_, k) => ({ name: `f${k}`, parents: [] }));
    const commits = [...chain, { name: 'c300', parents: [] }, ...roots];
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append(batchOf(commits.slice(0, 300)));
    const layout = new LaneLayout(store, { compact: false }, frozenClock);
    await layout.extend(0, store.length); // row 299 is the store's last row: open frontier
    expect(store.pendingParents()).toHaveLength(31);
    store.append(batchOf(commits.slice(300)));
    await layout.extend(0, store.length);
    const rows = layout.rows;
    let unloaded = 0;
    for (let r = 0; r < rows.lane.length; r += 1) {
      for (const e of edgesAt(rows, r)) if (e.toRow === UNLOADED_ROW) unloaded += 1;
    }
    expect(unloaded).toBe(0);
    expect(edgeContinuityViolations(store, rows)).toEqual([]);
    expect(snapshotRows(rows)).toEqual(snapshotRows(await layoutOf(storeOf(commits))));
  });

  it('starts over when the pinned tip moves above the laid-out rows', async () => {
    const commits = commitsOf('t: m\nm: c f\nf: e\nc: b\ne: b\nb: a\na:');
    const store = storeOf(commits.slice(1));
    const opts = { compact: false, pinnedBranchTip: oidFor('t') };
    const layout = new LaneLayout(store, opts, frozenClock);
    await layout.extend(0, store.length);
    store.prepend(batchOf(commits.slice(0, 1)));
    await layout.extend(0, store.length);
    expect(layout.rows.lane[0]).toBe(0);
    expect(snapshotRows(layout.rows)).toEqual(snapshotRows(await layoutOf(storeOf(commits), opts)));
  });

  it('invalidating rows with lines to unloaded parents re-emits them identically', async () => {
    // Only the newest 700 commits are loaded: many lines wait for parents further down.
    const commits = syntheticHistory(3000, 9).slice(0, 700);
    const store = storeOf(commits);
    const layout = new LaneLayout(store, { compact: true }, frozenClock);
    await layout.extend(0, store.length);
    const before = snapshotRows(layout.rows);
    expect(store.pendingParents().length).toBeGreaterThan(0);
    layout.invalidateFrom(600);
    await layout.extend(0, store.length);
    expect(snapshotRows(layout.rows)).toEqual(before);
  });

  it('starts over when a view reports a pending parent above the laid-out rows', async () => {
    // A custom view whose history was rewritten in place (no prepend signature at row 0).
    const store = storeOf(commitsOf('x: gone\ny:'));
    let rewritten = false;
    const view: GraphStoreView = viewOver(store, (oid) =>
      rewritten && oid === oidFor('gone') ? 1 : store.indexOf(oid),
    );
    const layout = new LaneLayout(view, { compact: false }, frozenClock);
    await layout.extend(0, 2);
    rewritten = true;
    const r = await layout.extend(0, 2);
    expect(r.ok).toBe(true);
    expect(layout.length).toBe(2);
  });

  it('re-lays out rows when a pinned tip moves inside the laid-out rows', async () => {
    const store = storeOf(merge);
    let pinnedAt = 3;
    const view: GraphStoreView = viewOver(store, (oid) =>
      oid === oidFor('pin') ? pinnedAt : store.indexOf(oid),
    );
    const opts = { compact: false, pinnedBranchTip: oidFor('pin') };
    const layout = new LaneLayout(view, opts, frozenClock);
    await layout.extend(0, 6);
    expect(layout.rows.lane[3]).toBe(0);
    pinnedAt = -1;
    await layout.extend(0, 6);
    expect(layout.rows.lane[3]).not.toBe(0);
    pinnedAt = 1;
    await layout.extend(0, 6);
    expect(layout.rows.lane[1]).toBe(0);
  });

  it('handles a wide history (many live lines)', async () => {
    // 150 independent branches converging on one base commit.
    const tips = Array.from({ length: 150 }, (_, i) => `t${i}: base`).join('\n');
    const store = storeOf(commitsOf(`${tips}\nbase:`));
    const rows = await layoutOf(store);
    expect(Math.max(...rows.lane)).toBe(149);
    expect(laneUniquenessViolations(rows)).toEqual([]);
    expect(edgeContinuityViolations(store, rows)).toEqual([]);
  });
});
