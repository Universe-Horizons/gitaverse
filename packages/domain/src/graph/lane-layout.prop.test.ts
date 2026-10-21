/**
 * Lane layout properties over random commit DAGs (testing.md §6): incremental == batch, lane
 * uniqueness, edge continuity, pinned branch leftmost, prepend == rebuild.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  arbCommitDag,
  arbSplits,
  batchOf,
  frozenClock,
  oidFor,
  snapshotRows,
  storeOf,
  type TestCommit,
} from './__fixtures__/dag.js';
import {
  edgeContinuityViolations,
  firstParentChain,
  laneUniquenessViolations,
} from './__fixtures__/invariants.js';

import {
  CommitGraphStore,
  LaneLayout,
  type GraphStoreView,
  type LaneLayoutOptions,
  type LaneRows,
} from './index.js';

const dags = arbCommitDag({ maxCommits: 40, octopus: true, crissCross: true });

const arbOptions = (commits: readonly TestCommit[]): fc.Arbitrary<LaneLayoutOptions> =>
  fc
    .record({
      compact: fc.boolean(),
      pinned: fc.option(fc.nat({ max: commits.length - 1 }), { nil: undefined }),
    })
    .map(({ compact, pinned }) => {
      const tip = pinned === undefined ? undefined : commits[pinned];
      return tip === undefined ? { compact } : { compact, pinnedBranchTip: oidFor(tip.name) };
    });

async function layoutOnce(store: GraphStoreView, opts: LaneLayoutOptions): Promise<LaneRows> {
  const r = await new LaneLayout(store, opts, frozenClock).extend(0, store.length);
  if (!r.ok) throw new Error(r.error.message.fallback);
  return r.value;
}

const withOptions = dags.chain((commits) =>
  fc.tuple(fc.constant(commits), arbOptions(commits), arbSplits(commits.length)),
);

describe('LaneLayout properties', () => {
  it('incremental extend equals one batch extend (fixed store)', async () => {
    await fc.assert(
      fc.asyncProperty(withOptions, async ([commits, opts, cuts]) => {
        const store = storeOf(commits);
        const batch = snapshotRows(await layoutOnce(store, opts));
        const layout = new LaneLayout(store, opts, frozenClock);
        for (const c of [...cuts, store.length]) {
          const r = await layout.extend(0, Math.min(c, store.length));
          expect(r.ok).toBe(true);
        }
        expect(snapshotRows(layout.rows)).toEqual(batch);
      }),
    );
  });

  it('incremental extend equals batch while the store grows by append, lanes staying stable', async () => {
    await fc.assert(
      fc.asyncProperty(withOptions, fc.boolean(), async ([commits, opts, cuts], partial) => {
        const full = storeOf(commits);
        const batch = snapshotRows(await layoutOnce(full, opts));
        const growing = new CommitGraphStore({ oidLen: 20 });
        const layout = new LaneLayout(growing, opts, frozenClock);
        const pinnedRow = (): number =>
          opts.pinnedBranchTip === undefined ? -1 : growing.indexOf(opts.pinnedBranchTip);
        let at = 0;
        let stable: number[] = [];
        let pinnedBefore = pinnedRow();
        for (const c of [...cuts, commits.length]) {
          growing.append(batchOf(commits.slice(at, c)));
          at = Math.max(at, c);
          // Sometimes lay out only part of what is loaded.
          const to = partial ? Math.floor(growing.length / 2) : growing.length;
          expect((await layout.extend(0, to)).ok).toBe(true);
          // A commit's lane is stable while only ancestors are added (testing.md §6). The one
          // legitimate change is the pinned tip loading, which re-lays out rows from its row on.
          const pinnedNow = pinnedRow();
          const limit = pinnedNow === pinnedBefore ? Number.POSITIVE_INFINITY : pinnedNow;
          const n = Math.min(stable.length, layout.rows.lane.length, limit);
          expect([...layout.rows.lane.subarray(0, n)]).toEqual(stable.slice(0, n));
          stable = [...layout.rows.lane];
          pinnedBefore = pinnedNow;
        }
        expect((await layout.extend(0, growing.length)).ok).toBe(true);
        expect(snapshotRows(layout.rows)).toEqual(batch);
      }),
    );
  });

  it('no two live lanes share a column on the same row', async () => {
    await fc.assert(
      fc.asyncProperty(withOptions, async ([commits, opts]) => {
        const store = storeOf(commits);
        expect(laneUniquenessViolations(await layoutOnce(store, opts))).toEqual([]);
      }),
    );
  });

  it('every parent edge is continuous between rows (also on a partial load)', async () => {
    await fc.assert(
      fc.asyncProperty(withOptions, fc.nat(), async ([commits, opts], cut) => {
        const store = storeOf(commits);
        const rows = await layoutOnce(store, opts);
        expect(edgeContinuityViolations(store, rows)).toEqual([]);
        const prefix = storeOf(commits.slice(0, 1 + (cut % commits.length)));
        const partialRows = await layoutOnce(prefix, opts);
        expect(edgeContinuityViolations(prefix, partialRows)).toEqual([]);
        expect(laneUniquenessViolations(partialRows)).toEqual([]);
      }),
    );
  });

  it('the pinned branch stays leftmost and nothing else uses column 0', async () => {
    await fc.assert(
      fc.asyncProperty(dags, fc.nat(), fc.boolean(), async (commits, pick, compact) => {
        const tip = commits[pick % commits.length];
        if (tip === undefined) return;
        const store = storeOf(commits);
        const rows = await layoutOnce(store, { compact, pinnedBranchTip: oidFor(tip.name) });
        const chain = firstParentChain(store, store.indexOf(oidFor(tip.name)));
        for (let r = 0; r < store.length; r += 1) {
          expect(rows.lane[r] === 0).toBe(chain.has(r));
        }
        expect(laneUniquenessViolations(rows)).toEqual([]);
      }),
    );
  });

  it('prepending a descendant batch yields the same store and rows as a full rebuild', async () => {
    await fc.assert(
      fc.asyncProperty(dags, fc.nat(), fc.boolean(), async (commits, cut, compact) => {
        const k = cut % (commits.length + 1);
        const full = storeOf(commits);
        const store = new CommitGraphStore({ oidLen: 20, initialCapacity: 4 });
        store.append(batchOf(commits.slice(k)));
        const layout = new LaneLayout(store, { compact }, frozenClock);
        expect((await layout.extend(0, store.length)).ok).toBe(true);
        store.prepend(batchOf(commits.slice(0, k)));
        expect(store.length).toBe(full.length);
        for (let r = 0; r < full.length; r += 1) {
          expect(store.oidAt(r)).toBe(full.oidAt(r));
          expect([...store.parentsOf(r)]).toEqual([...full.parentsOf(r)]);
          expect(store.authors.get(store.authorAt(r))).toEqual(full.authors.get(full.authorAt(r)));
          expect(store.subjectAt(r)).toBe(full.subjectAt(r));
          expect(store.timeAt(r)).toBe(full.timeAt(r));
          expect(store.isMergeAt(r)).toBe(full.isMergeAt(r));
        }
        expect([...store.pendingParents()].sort()).toEqual([...full.pendingParents()].sort());
        const batch = snapshotRows(await layoutOnce(full, { compact }));
        // The layout notices the prepend (row 0 changed) and starts over.
        expect((await layout.extend(0, store.length)).ok).toBe(true);
        expect(snapshotRows(layout.rows)).toEqual(batch);
      }),
    );
  });
});
