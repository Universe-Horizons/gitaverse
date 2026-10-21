import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  CommitGraphStore,
  UNLOADED_ROW,
  type Oid,
  type SyntheticRow,
  type LaneRows,
} from '@git-averse/domain';
import { FakeClock } from '@git-averse/testing';
import { arbCommitDag, dagOid, dagToCommits } from '@git-averse/testing/arb';

import { batchOf } from './__fixtures__/harness.js';
import { DomainGraphLayout } from './domain-graph-layout.js';
import { buildRows, locate, placeSynthetic, viewLength, viewOfStore } from './graph-rows.js';

interface Spec {
  readonly kind: 'wip' | 'stash';
  /** Index into the DAG's commits, or -1 for no parent / an unknown commit. */
  readonly parent: number;
}

const arbSpecs = fc.array(
  fc.record({
    kind: fc.constantFrom<'wip' | 'stash'>('wip', 'stash'),
    parent: fc.integer({ min: -1, max: 40 }),
  }),
  { maxLength: 8 },
);

async function laidOut(parents: readonly (readonly number[])[], take: number) {
  const commits = dagToCommits({ parents }).slice(0, take);
  const store = new CommitGraphStore({ oidLen: 20 });
  store.append(batchOf(commits));
  const layout = new DomainGraphLayout(store, { compact: false }, new FakeClock());
  const r = await layout.extend(store, 0, store.length, { compact: false });
  if (!r.ok) throw new Error(r.error.code);
  return { store, lanes: r.value };
}

function synthetic(specs: readonly Spec[], size: number): SyntheticRow[] {
  return specs.map((sp, i): SyntheticRow => {
    const parent: Oid | undefined =
      sp.parent < 0 ? undefined : dagOid(sp.parent < size ? sp.parent : 10_000 + sp.parent);
    if (sp.kind === 'wip') {
      return {
        kind: 'wip',
        id: `wip:${String(i)}`,
        worktreePath: `/w${String(i)}` as never,
        isMain: i === 0,
        ...(parent === undefined ? {} : { parent }),
      };
    }
    return {
      kind: 'stash',
      id: `stash:${String(i)}`,
      index: i,
      oid: dagOid(20_000 + i),
      parent: parent ?? dagOid(30_000 + i),
      message: `s${String(i)}`,
      time: i,
    };
  });
}

function toLanes(edges: readonly { toLane: number }[]): Set<number> {
  return new Set(edges.map((e) => e.toLane));
}

describe('graph rows with synthetic rows', () => {
  it('view rows are a bijection over store and synthetic rows; synthetic rows sit right above their parent', async () => {
    await fc.assert(
      fc.asyncProperty(
        arbCommitDag({ maxCommits: 30 }),
        arbSpecs,
        fc.nat(),
        async (dag, specs, cut) => {
          const n = dag.parents.length;
          const take = 1 + (cut % n);
          const { store } = await laidOut(dag.parents, take);
          const rows = synthetic(specs, n);
          const p = placeSynthetic(rows, (oid) => store.indexOf(oid), store.length);
          const total = viewLength({ laidOut: store.length, placement: p });
          const seenStore = new Set<number>();
          const seenSynthetic = new Set<number>();
          for (let v = 0; v < total; v++) {
            const at = locate(p, v);
            if (at.kind === 'store') {
              expect(viewOfStore(p, at.row)).toBe(v);
              seenStore.add(at.row);
            } else {
              seenSynthetic.add(at.index);
              if (p.anchored[at.index] === true) {
                // The first store row below is the parent.
                let w = v + 1;
                let below = locate(p, w);
                while (below.kind === 'synthetic') below = locate(p, ++w);
                expect(store.oidAt(below.row)).toBe(p.rows[at.index]?.parent);
              }
            }
          }
          expect(seenStore.size).toBe(store.length);
          expect(seenSynthetic.size).toBe(p.rows.length);
          // Only rows whose parent is laid out (or unborn WIP rows) are placed.
          for (const r of p.rows) {
            if (r.parent === undefined) expect(r.kind).toBe('wip');
            else expect(store.indexOf(r.parent)).toBeGreaterThanOrEqual(0);
          }
          expect(viewOfStore(p, UNLOADED_ROW)).toBe(UNLOADED_ROW);
        },
      ),
    );
  });

  it('edges go downwards, lines continue through synthetic rows and store edges are kept', async () => {
    await fc.assert(
      fc.asyncProperty(
        arbCommitDag({ maxCommits: 25, octopus: true }),
        arbSpecs,
        async (dag, specs) => {
          const { store, lanes } = await laidOut(dag.parents, dag.parents.length);
          const rows = synthetic(specs, dag.parents.length);
          const placement = placeSynthetic(rows, (oid) => store.indexOf(oid), store.length);
          const src = {
            store,
            lanes,
            laidOut: store.length,
            labels: new Map(),
            placement,
            nullOid: dagOid(-1),
          };
          const total = viewLength(src);
          const built = buildRows(src, 0, total).rows;
          expect(built).toHaveLength(total);
          built.forEach((row, v) => {
            for (const e of row.edges) {
              if (e.toRow !== UNLOADED_ROW) {
                expect(e.toRow).toBeGreaterThan(v);
                expect(e.toRow).toBeLessThan(total);
              }
            }
            const at = locate(placement, v);
            if (at.kind === 'store') {
              expect(row.edges).toHaveLength(edgeCount(lanes, at.row));
              expect(row.synthetic).toBeUndefined();
            } else {
              expect(row.synthetic).toBe(rows.find((r) => r === placement.rows[at.index]));
              if (v > 0) {
                // Every line arriving at a synthetic row continues below it.
                const from = new Set(row.edges.map((e) => e.fromLane));
                for (const lane of toLanes(built[v - 1]?.edges ?? []))
                  expect(from.has(lane)).toBe(true);
              }
              if (placement.anchored[at.index] === true) {
                expect(row.edges.some((e) => e.fromLane === row.lane)).toBe(true);
              }
            }
            // A store row right below synthetic rows receives their lines in its own lane or
            // in lanes that continue.
            if (at.kind === 'store' && v > 0 && locate(placement, v - 1).kind === 'synthetic') {
              const arriving = toLanes(built[v - 1]?.edges ?? []);
              const continuing = new Set(row.edges.map((e) => e.fromLane));
              for (const lane of arriving)
                expect(lane === row.lane || continuing.has(lane)).toBe(true);
            }
          });
        },
      ),
    );
  });
});

function edgeCount(lanes: LaneRows, r: number): number {
  return (lanes.edgeOffsets[r + 1] ?? 0) - (lanes.edgeOffsets[r] ?? 0);
}
