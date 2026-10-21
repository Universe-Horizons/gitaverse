import { describe, expect, it } from 'vitest';

import { oidToBytes } from '../model/index.js';

import { batchOf, commitsOf, oidBytesFor, oidFor, storeOf } from './__fixtures__/dag.js';

import { CommitGraphStore, UNLOADED_ROW, type ColumnarBatch } from './index.js';

const merge = commitsOf(`
  m: c f
  f: e
  c: b
  e: b
  b: a
  a:
`);

describe('CommitGraphStore', () => {
  it('stores rows in batch order and finds them by hex or raw OID', () => {
    const store = storeOf(merge);
    expect(store.length).toBe(6);
    expect(store.oidLen).toBe(20);
    merge.forEach((c, i) => {
      expect(store.oidAt(i)).toBe(oidFor(c.name));
      expect(store.indexOf(oidFor(c.name))).toBe(i);
      expect(store.indexOf(oidBytesFor(c.name))).toBe(i);
      expect([...store.oidBytesAt(i)]).toEqual([...oidBytesFor(c.name)]);
      expect(store.subjectAt(i)).toBe(c.name);
    });
    expect(store.indexOf(oidFor('missing'))).toBe(-1);
    expect(store.indexOf(oidFor('m', 32))).toBe(-1);
    expect(store.indexOf(new Uint8Array(19))).toBe(-1);
  });

  it('links parents by row, first parent first, and flags merges', () => {
    const store = storeOf(merge);
    expect([...store.parentsOf(0)]).toEqual([2, 1]);
    expect([...store.parentsOf(5)]).toEqual([]);
    expect(store.isMergeAt(0)).toBe(true);
    expect(store.isMergeAt(1)).toBe(false);
    expect(store.parentOidAt(0, 1)).toBe(oidFor('f'));
    expect(store.pendingParents()).toEqual([]);
  });

  it('works with sha256 object ids', () => {
    const store = storeOf(merge, { oidLen: 32 });
    expect(store.oidAt(0)).toHaveLength(64);
    expect(store.indexOf(oidFor('e', 32))).toBe(3);
    expect([...store.parentsOf(0)]).toEqual([2, 1]);
  });

  it('marks parents that are not loaded and resolves them on a later append', () => {
    const store = new CommitGraphStore({ oidLen: 20, initialCapacity: 2 });
    const first = store.append(batchOf(merge.slice(0, 3)));
    expect(first).toEqual({ from: 0, to: 3 });
    expect([...store.parentsOf(0)]).toEqual([2, 1]);
    expect([...store.parentsOf(1)]).toEqual([UNLOADED_ROW]);
    expect([...store.parentsOf(2)]).toEqual([UNLOADED_ROW]);
    expect(store.parentOidAt(1, 0)).toBe(oidFor('e'));
    expect(store.parentOidAt(2, 0)).toBe(oidFor('b'));
    expect([...store.pendingParents()].sort()).toEqual([oidFor('b'), oidFor('e')].sort());
    const second = store.append(batchOf(merge.slice(3)));
    expect(second).toEqual({ from: 3, to: 6 });
    expect([...store.parentsOf(1)]).toEqual([3]);
    expect([...store.parentsOf(2)]).toEqual([4]);
    expect(store.pendingParents()).toEqual([]);
  });

  it('groups slots waiting for the same parent', () => {
    const store = storeOf(commitsOf('x: p\ny: p\nz: q p'));
    expect(store.pendingParents()).toEqual([oidFor('p'), oidFor('q')]);
    store.append(batchOf(commitsOf('p:')));
    expect([...store.parentsOf(0)]).toEqual([3]);
    expect([...store.parentsOf(1)]).toEqual([3]);
    expect([...store.parentsOf(2)]).toEqual([UNLOADED_ROW, 3]);
    expect(store.pendingParents()).toEqual([oidFor('q')]);
  });

  it('resolves pending parents on prepend and shifts every row', () => {
    // Older part first (c's parent b loads with it), then the newest commits on top.
    const store = storeOf(merge.slice(2));
    expect([...store.parentsOf(0)]).toEqual([2]);
    const range = store.prepend(batchOf(merge.slice(0, 2)));
    expect(range).toEqual({ from: 0, to: 2 });
    expect(store.length).toBe(6);
    expect(store.indexOf(oidFor('c'))).toBe(2);
    expect([...store.parentsOf(0)]).toEqual([2, 1]);
    expect([...store.parentsOf(1)]).toEqual([3]);
    expect([...store.parentsOf(2)]).toEqual([4]);
    expect(store.subjectAt(0)).toBe('m');
    expect(store.subjectAt(5)).toBe('a');
  });

  it('keeps pending slots of old rows valid across a prepend', () => {
    const store = storeOf(commitsOf('c: b\nb: a'));
    store.prepend(batchOf(commitsOf('n: c')));
    expect([...store.parentsOf(2)]).toEqual([UNLOADED_ROW]);
    expect(store.parentOidAt(2, 0)).toBe(oidFor('a'));
    store.append(batchOf(commitsOf('a:')));
    expect([...store.parentsOf(2)]).toEqual([3]);
  });

  it('prepend can load parents that rows below were waiting for', () => {
    const store = storeOf(commitsOf('x: p'));
    store.prepend(batchOf(commitsOf('p:')));
    expect(store.oidAt(0)).toBe(oidFor('p'));
    // The parent now sits above its child: still linked (the layout ignores such lines).
    expect([...store.parentsOf(1)]).toEqual([0]);
    expect(store.pendingParents()).toEqual([]);
  });

  it('skips commits that are already loaded (overlapping pages and duplicates)', () => {
    const store = storeOf(merge.slice(0, 4));
    const r = store.append(batchOf([...merge.slice(2, 5), merge[4] ?? merge[0]!]));
    expect(r).toEqual({ from: 4, to: 5 });
    expect(store.length).toBe(5);
    expect(store.prepend(batchOf(merge.slice(0, 2)))).toEqual({ from: 0, to: 0 });
    expect(store.append(batchOf([]))).toEqual({ from: 5, to: 5 });
  });

  it('prepends a very large batch', () => {
    const n = 150_000;
    const commits = Array.from({ length: n }, (_, i) => ({
      name: `p${i}`,
      parents: i + 1 < n ? [`p${i + 1}`] : ['base'],
    }));
    const store = storeOf(commitsOf('base:'));
    expect(store.prepend(batchOf(commits))).toEqual({ from: 0, to: n });
    expect(store.length).toBe(n + 1);
    expect(store.subjectAt(n)).toBe('base');
    expect([...store.parentsOf(n - 1)]).toEqual([n]);
  }, 30_000);

  it('accepts count-long parent offsets', () => {
    const b = batchOf(commitsOf('x: y z\ny:'));
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append({ ...b, parentOffsets: b.parentOffsets.subarray(0, b.count) });
    expect([...store.parentsOf(0)]).toEqual([1, UNLOADED_ROW]);
    expect([...store.parentsOf(1)]).toEqual([]);
  });

  it('rejects malformed batches as defects', () => {
    const good = batchOf(merge);
    const store = new CommitGraphStore({ oidLen: 20 });
    const bad: Partial<ColumnarBatch>[] = [
      { oidLen: 32 },
      { count: -1 },
      { count: 1.5 },
      { oids: new Uint8Array(10) },
      { parentOffsets: new Uint32Array([0, 1]) },
      { parentOffsets: new Uint32Array([0, 2, 1, 3, 4, 5, 6]) },
      { parentOffsets: new Uint32Array([0, 2, 3, 4, 5, 6, 99]) },
      { parentOids: new Uint8Array(21) },
      { subjects: [] },
      { isMerge: new Uint8Array(0) },
    ];
    for (const patch of bad) expect(() => store.append({ ...good, ...patch })).toThrow();
    expect(() => store.prepend({ ...good, oidLen: 32 })).toThrow();
    expect(store.length).toBe(0);
    // An empty batch may have empty offsets.
    expect(store.append({ ...batchOf([]), parentOffsets: new Uint32Array(0) })).toEqual({
      from: 0,
      to: 0,
    });
  });

  it('treats out-of-range rows and slots as defects', () => {
    const store = storeOf(merge);
    expect(() => store.oidAt(6)).toThrow(/out of range/);
    expect(() => store.parentsOf(-1)).toThrow();
    expect(() => store.timeAt(1.5)).toThrow();
    expect(() => store.parentOidAt(0, 2)).toThrow(/no parent slot/);
    expect(() => store.parentOidAt(0, -1)).toThrow();
    expect(() => new CommitGraphStore({ oidLen: 21 as 20 })).toThrow();
  });

  it('stores times as clamped unsigned seconds', () => {
    const store = storeOf(
      commitsOf('a: b\nb: c\nc: d\nd:').map((c, i) => ({
        ...c,
        time: [1_700_000_000.9, -5, 2 ** 40, Number.NaN][i] ?? 0,
      })),
    );
    expect([0, 1, 2, 3].map((i) => store.timeAt(i))).toEqual([1_700_000_000, 0, 0xffffffff, 0]);
  });

  it('interns authors and keeps unicode subjects intact', () => {
    const store = storeOf([
      { name: 'a', parents: ['b'], author: 'Zoë', email: 'z@x', subject: '修正: emoji 🎉' },
      { name: 'b', parents: [], author: 'Zoë', email: 'z@x', subject: 'line\twith tab' },
      { name: 'c', parents: [], author: 'Zoë', email: 'other@x' },
    ]);
    expect(store.authorAt(0)).toBe(store.authorAt(1));
    expect(store.authorAt(2)).not.toBe(store.authorAt(0));
    expect(store.authors.get(store.authorAt(0))).toEqual({ name: 'Zoë', email: 'z@x' });
    expect(store.authors.size).toBe(2);
    expect(store.subjectAt(0)).toBe('修正: emoji 🎉');
    expect(store.subjectAt(1)).toBe('line\twith tab');
  });

  it('widens author ids past 65 536 distinct authors', () => {
    const n = 70_000;
    const commits = Array.from({ length: n }, (_, i) => ({
      name: `c${i}`,
      parents: [] as string[],
      author: `A${i}`,
      email: `${i}@x`,
    }));
    const store = new CommitGraphStore({ oidLen: 20, initialCapacity: 10 });
    store.append(batchOf(commits.slice(0, 1000)));
    store.append(batchOf(commits.slice(1000)));
    expect(store.authors.size).toBe(n);
    expect(store.authorAt(n - 1)).toBe(n - 1);
    expect(store.authors.get(store.authorAt(65_536))).toEqual({ name: 'A65536', email: '65536@x' });
    expect(store.authorAt(3)).toBe(3);
    // prepend after widening keeps the wide column
    store.prepend(batchOf([{ name: 'top', parents: ['c0'], author: 'A3', email: '3@x' }]));
    expect(store.authorAt(0)).toBe(3);
    expect(store.authorAt(n)).toBe(n - 1);
  }, 30_000);

  it('grows past its initial capacity and accounts for its bytes', () => {
    const store = new CommitGraphStore({ oidLen: 20, initialCapacity: 1 });
    const before = store.bytes;
    store.append(batchOf(merge));
    expect(store.length).toBe(6);
    expect(store.bytes).toBeGreaterThan(before);
    expect([...store.parentsOf(0)]).toEqual([2, 1]);
    const defaults = new CommitGraphStore({ oidLen: 32 });
    expect(defaults.bytes).toBeGreaterThan(1024 * 32);
  });

  it('compacts the pending table after many resolutions', () => {
    // 200 roots each waiting for its own parent; then load 150 of those parents.
    const kids = Array.from({ length: 200 }, (_, i) => ({ name: `k${i}`, parents: [`p${i}`] }));
    const store = storeOf(kids);
    expect(store.pendingParents()).toHaveLength(200);
    store.append(batchOf(Array.from({ length: 150 }, (_, i) => ({ name: `p${i}`, parents: [] }))));
    expect(store.pendingParents()).toHaveLength(50);
    expect(store.parentOidAt(199, 0)).toBe(oidFor('p199'));
    store.append(batchOf([{ name: 'p199', parents: [] }]));
    expect([...store.parentsOf(199)]).toEqual([store.indexOf(oidFor('p199'))]);
    expect(store.pendingParents()).toHaveLength(49);
    // pending slots stay correct across a prepend after compaction
    store.prepend(batchOf([{ name: 'top', parents: ['k0'] }]));
    expect(store.parentOidAt(151, 0)).toBe(oidFor('p150'));
    expect(store.indexOf(oidToBytes(oidFor('top')))).toBe(0);
  });
});
