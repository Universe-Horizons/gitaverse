/**
 * CommitGraphStore properties: append/indexOf round-trip (sha1 and sha256), batch splitting
 * does not matter, and the memory budget (<= 48 bytes per row).
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { oidFromBytes } from '../model/index.js';

import { arbCommitDag, arbSplits, storeOf, syntheticHistory } from './__fixtures__/dag.js';

import { CommitGraphStore, UNLOADED_ROW, type ColumnarBatch } from './index.js';

function rawBatch(oids: readonly Uint8Array[], oidLen: 20 | 32): ColumnarBatch {
  const n = oids.length;
  const packed = new Uint8Array(n * oidLen);
  oids.forEach((o, i) => {
    packed.set(o, i * oidLen);
  });
  return {
    count: n,
    oidLen,
    oids: packed,
    parentOffsets: new Uint32Array(n + 1),
    parentOids: new Uint8Array(0),
    authorTimes: new Float64Array(n),
    authorNames: new Array<string>(n).fill('a'),
    authorEmails: new Array<string>(n).fill('e'),
    subjects: new Array<string>(n).fill('s'),
    isMerge: new Uint8Array(n),
  };
}

const distinctOids = (oidLen: 20 | 32): fc.Arbitrary<Uint8Array[]> =>
  fc.uniqueArray(fc.uint8Array({ minLength: oidLen, maxLength: oidLen }), {
    maxLength: 300,
    selector: (a) => Array.from(a).join(','),
  });

describe('CommitGraphStore properties', () => {
  for (const oidLen of [20, 32] as const) {
    it(`append/indexOf round-trip (${oidLen === 20 ? 'sha1' : 'sha256'})`, () => {
      fc.assert(
        fc.property(distinctOids(oidLen), fc.nat(), (oids, cut) => {
          const store = new CommitGraphStore({ oidLen, initialCapacity: 1 + (cut % 7) });
          const k = oids.length === 0 ? 0 : cut % oids.length;
          store.append(rawBatch(oids.slice(0, k), oidLen));
          store.append(rawBatch(oids.slice(k), oidLen));
          expect(store.length).toBe(oids.length);
          oids.forEach((o, i) => {
            const hex = oidFromBytes(o);
            expect(hex.ok).toBe(true);
            if (!hex.ok) return;
            expect(store.indexOf(o)).toBe(i);
            expect(store.indexOf(hex.value)).toBe(i);
            expect(store.oidAt(i)).toBe(hex.value);
          });
        }),
      );
    });
  }

  it('splitting the walk into pages does not change the store', () => {
    fc.assert(
      fc.property(
        arbCommitDag({ maxCommits: 60, octopus: true, crissCross: true }).chain((c) =>
          fc.tuple(fc.constant(c), arbSplits(c.length)),
        ),
        ([commits, splits]) => {
          const one = storeOf(commits);
          const paged = storeOf(commits, { splits, initialCapacity: 2 });
          expect(paged.length).toBe(one.length);
          for (let r = 0; r < one.length; r += 1) {
            expect(paged.oidAt(r)).toBe(one.oidAt(r));
            expect([...paged.parentsOf(r)]).toEqual([...one.parentsOf(r)]);
            expect(one.parentsOf(r).includes(UNLOADED_ROW)).toBe(false);
          }
          expect(paged.pendingParents()).toEqual([]);
        },
      ),
    );
  });

  it('store bytes per row <= 48 (sized to the walk)', () => {
    fc.assert(
      fc.property(arbCommitDag({ maxCommits: 200, octopus: false }), (commits) => {
        const store = storeOf(commits, { initialCapacity: commits.length });
        // A fixed allowance covers the minimum table sizes of tiny stores.
        expect(store.bytes).toBeLessThanOrEqual(48 * store.length + 1024);
      }),
    );
  });

  it('store bytes per row <= 48 on a 100k-commit history', () => {
    const commits = syntheticHistory(100_000, 42);
    const store = storeOf(commits, { initialCapacity: commits.length, splits: [2000, 50_000] });
    expect(store.length).toBe(100_000);
    expect(store.bytes / store.length).toBeLessThanOrEqual(48);
  }, 60_000);
});
