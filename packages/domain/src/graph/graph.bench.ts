/**
 * Graph engine benchmarks (testing.md §9). Targets, tracked by the bench job and never asserted
 * in unit tests: 100k rows layout < 1.5 s and < 40 MB; a 1M-row store <= 150 MB; the layout
 * yields to the event loop about every 8 ms.
 */
import { bench, describe } from 'vitest';

import { batchOf, frozenClock, syntheticHistory, type TestCommit } from './__fixtures__/dag.js';

import { CommitGraphStore, LaneLayout, type LaneRows } from './index.js';

const clock = { now: (): number => performance.now(), setTimeout: frozenClock.setTimeout };

function storeOf(commits: readonly TestCommit[], page = 2000): CommitGraphStore {
  const store = new CommitGraphStore({ oidLen: 20, initialCapacity: commits.length });
  for (let at = 0; at < commits.length; at += page) {
    store.append(batchOf(commits.slice(at, at + page)));
  }
  return store;
}

function rowBytes(rows: LaneRows): number {
  return (
    rows.lane.byteLength +
    rows.color.byteLength +
    rows.edgeOffsets.byteLength +
    rows.edges.byteLength
  );
}

const history100k = syntheticHistory(100_000, 2024, 24);
const store100k = storeOf(history100k);

describe('graph layout', () => {
  bench(
    '100k rows: full layout (target < 1.5 s, < 40 MB)',
    async () => {
      const layout = new LaneLayout(store100k, { compact: false }, clock);
      const r = await layout.extend(0, store100k.length);
      if (!r.ok) throw new Error(r.error.message.fallback);
      if (rowBytes(r.value) > 40 * 1024 * 1024) throw new Error('layout over 40 MB');
    },
    { iterations: 3, warmupIterations: 1 },
  );

  bench(
    '100k rows: paged layout, 2000 rows per extend',
    async () => {
      const layout = new LaneLayout(store100k, { compact: true }, clock);
      for (let to = 2000; to <= store100k.length; to += 2000) await layout.extend(0, to);
    },
    { iterations: 3, warmupIterations: 1 },
  );
});

describe('graph store', () => {
  bench(
    '1M rows: build the store from 2000-row pages (target <= 150 MB)',
    () => {
      const commits = syntheticHistory(1_000_000, 7, 24);
      const store = storeOf(commits);
      if (store.bytes > 150 * 1024 * 1024) throw new Error('store over 150 MB');
    },
    { iterations: 1, warmupIterations: 0 },
  );
});
