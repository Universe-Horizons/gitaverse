import { describe, expect, it, vi } from 'vitest';

import { ByteBoundedLru, ByteBudget, type ByteConsumer } from './byte-budget.js';

const len = (s: string): number => s.length;

describe('ByteBudget', () => {
  it('splits the total by weight (floored)', () => {
    const budget = new ByteBudget(1000);
    const a = budget.reserve('a', 1);
    expect(a.limit).toBe(1000);
    const b = budget.reserve('b', 2);
    expect(a.limit).toBe(333);
    expect(b.limit).toBe(666);
    expect(budget.slices).toEqual([a, b]);
    expect(budget.totalBytes).toBe(1000);
  });

  it('redistributes on setWeight, release and resize', () => {
    const budget = new ByteBudget(900);
    const a = budget.reserve('a', 1);
    const b = budget.reserve('b', 1);
    const c = budget.reserve('c', 1);
    expect([a.limit, b.limit, c.limit]).toEqual([300, 300, 300]);
    a.setWeight(4);
    expect([a.limit, b.limit, c.limit]).toEqual([600, 150, 150]);
    expect(a.weight).toBe(4);
    b.release();
    expect(b.released).toBe(true);
    expect(b.limit).toBe(0);
    expect(b.weight).toBe(0);
    expect([a.limit, c.limit]).toEqual([720, 180]);
    budget.resize(100);
    expect([a.limit, c.limit]).toEqual([80, 20]);
    expect(budget.slices).toEqual([a, c]);
  });

  it('gives every slice 0 when all weights are 0', () => {
    const budget = new ByteBudget(100);
    const a = budget.reserve('a', 0);
    expect(a.limit).toBe(0);
    expect(a.acquire(1)).toBe(false);
    expect(a.acquire(0)).toBe(true);
  });

  it('setWeight with the same weight or after release is a no-op', () => {
    const budget = new ByteBudget(100);
    const a = budget.reserve('a', 1);
    a.setWeight(1);
    a.release();
    a.release();
    a.setWeight(5);
    expect(a.limit).toBe(0);
    expect(budget.slices).toEqual([]);
  });

  it.each([-1, Number.NaN, Number.POSITIVE_INFINITY])('rejects invalid numbers (%s)', (n) => {
    expect(() => new ByteBudget(n)).toThrow('Invariant failed');
    const budget = new ByteBudget(10);
    expect(() => budget.reserve('a', n)).toThrow('Invariant failed');
    const s = budget.reserve('s', 1);
    expect(() => {
      s.setWeight(n);
    }).toThrow('Invariant failed');
    expect(() => s.acquire(n)).toThrow('Invariant failed');
    expect(() => {
      s.free(n);
    }).toThrow('Invariant failed');
    expect(() => {
      budget.resize(n);
    }).toThrow('Invariant failed');
  });

  it('acquire refuses more than the limit and free never goes negative', () => {
    const budget = new ByteBudget(10);
    const s = budget.reserve('s', 1);
    expect(s.acquire(11)).toBe(false);
    expect(s.acquire(6)).toBe(true);
    expect(s.used).toBe(6);
    expect(s.acquire(5)).toBe(false); // nothing attached to evict
    s.free(100);
    expect(s.used).toBe(0);
    expect(budget.used).toBe(0);
  });

  it('a consumer that claims to evict without freeing cannot loop forever', () => {
    const budget = new ByteBudget(10);
    const s = budget.reserve('s', 1);
    expect(s.acquire(10)).toBe(true);
    const liar: ByteConsumer = { bytes: 10, evict: () => true };
    s.attach(liar);
    expect(s.acquire(1)).toBe(false);
    expect(s.acquire(1, liar)).toBe(false);
  });

  it('a requester that cannot evict falls back to the other consumers', () => {
    const budget = new ByteBudget(10);
    const s = budget.reserve('s', 1);
    const other = new ByteBoundedLru<string, string>(s, len);
    other.set('k', '12345678');
    const stuck: ByteConsumer = { bytes: 5, evict: () => false };
    s.attach(stuck);
    expect(s.acquire(4, stuck)).toBe(true);
    expect(other.size).toBe(0);
  });

  it('a disposed cache is emptied, detached and stores nothing more', () => {
    const budget = new ByteBudget(10);
    const s = budget.reserve('s', 1);
    const lru = new ByteBoundedLru<string, string>(s, len);
    lru.set('a', '1234567890');
    lru.dispose();
    lru.dispose();
    expect(s.used).toBe(0);
    // Bytes held by a detached cache could never be reclaimed by the slice, so none are taken.
    expect(lru.set('b', 'x')).toBe(false);
    expect(lru.has('b')).toBe(false);
    expect(s.used).toBe(0);
    expect(s.acquire(10)).toBe(true);
  });
});

describe('ByteBoundedLru', () => {
  it('evicts least recently used entries to stay within the slice', () => {
    const budget = new ByteBudget(10);
    const onEvict = vi.fn();
    const lru = new ByteBoundedLru<string, string>(budget.reserve('s', 1), len, { onEvict });
    expect(lru.set('a', 'aaaa')).toBe(true);
    expect(lru.set('b', 'bbbb')).toBe(true);
    expect(lru.get('a')).toBe('aaaa');
    expect(lru.set('c', 'cccc')).toBe(true);
    expect(lru.has('b')).toBe(false);
    expect(lru.peek('a')).toBe('aaaa');
    expect(lru.bytes).toBe(8);
    expect(lru.size).toBe(2);
    expect(onEvict).toHaveBeenCalledWith('b', 'bbbb');
  });

  it('refuses values larger than the slice and drops the old value for that key', () => {
    const budget = new ByteBudget(5);
    const lru = new ByteBoundedLru<string, string>(budget.reserve('s', 1), len);
    lru.set('k', 'abc');
    expect(lru.set('k', 'abcdef')).toBe(false);
    expect(lru.has('k')).toBe(false);
    expect(lru.bytes).toBe(0);
  });

  it('overwrite replaces the bytes of the old value', () => {
    const budget = new ByteBudget(10);
    const slice = budget.reserve('s', 1);
    const lru = new ByteBoundedLru<string, string>(slice, len);
    lru.set('k', '123456');
    lru.set('k', '12');
    expect(lru.bytes).toBe(2);
    expect(slice.used).toBe(2);
  });

  it('zero-sized values are stored', () => {
    const lru = new ByteBoundedLru<string, string>(new ByteBudget(0).reserve('s', 1), len);
    expect(lru.set('e', '')).toBe(true);
    expect(lru.get('e')).toBe('');
    expect(lru.get('missing')).toBeUndefined();
  });

  it('rejects an invalid sizeOf result', () => {
    const lru = new ByteBoundedLru<string, number>(new ByteBudget(10).reserve('s', 1), (n) => n);
    expect(() => lru.set('a', -1)).toThrow('Invariant failed');
    expect(() => lru.set('a', Number.NaN)).toThrow('Invariant failed');
  });

  it('delete and clear return bytes to the slice', () => {
    const slice = new ByteBudget(10).reserve('s', 1);
    const lru = new ByteBoundedLru<string, string>(slice, len);
    lru.set('a', 'aa');
    lru.set('b', 'bbb');
    expect(lru.delete('a')).toBe(true);
    expect(lru.delete('a')).toBe(false);
    expect(slice.used).toBe(3);
    lru.clear();
    expect(slice.used).toBe(0);
    expect(lru.size).toBe(0);
    expect(lru.evict()).toBe(false);
  });

  it('two caches share one slice: the requester evicts itself first, then the largest other', () => {
    const slice = new ByteBudget(10).reserve('session', 1);
    const diffs = new ByteBoundedLru<string, string>(slice, len);
    const blobs = new ByteBoundedLru<string, string>(slice, len);
    diffs.set('d1', '1234');
    blobs.set('b1', '123');
    blobs.set('b2', '123');
    expect(slice.used).toBe(10);
    diffs.set('d2', '12'); // diffs evicts d1 (its own) first
    expect(diffs.has('d1')).toBe(false);
    expect(blobs.size).toBe(2);
    blobs.set('b3', '12345'); // blobs evicts b1, b2 then must take from diffs
    expect(blobs.has('b3')).toBe(true);
    expect(slice.used).toBeLessThanOrEqual(slice.limit);
    expect(diffs.bytes + blobs.bytes).toBe(slice.used);
  });

  it('shrinking a slice evicts until it fits again', () => {
    const budget = new ByteBudget(100);
    const a = budget.reserve('a', 1);
    const lru = new ByteBoundedLru<number, string>(a, len);
    for (let i = 0; i < 10; i++) lru.set(i, '0123456789');
    expect(a.used).toBe(100);
    const b = budget.reserve('b', 3);
    expect(a.limit).toBe(25);
    expect(a.used).toBeLessThanOrEqual(25);
    expect([...Array(10).keys()].filter((i) => lru.has(i))).toEqual([8, 9]);
    expect(b.limit).toBe(75);
  });

  it('releasing the slice empties its caches', () => {
    const budget = new ByteBudget(100);
    const s = budget.reserve('s', 1);
    const lru = new ByteBoundedLru<number, string>(s, len);
    lru.set(1, 'abc');
    s.release();
    expect(lru.size).toBe(0);
    expect(lru.set(2, 'x')).toBe(false);
  });
});

describe('ByteBudget details', () => {
  it('invariant messages name the offending input', () => {
    expect(() => new ByteBudget(-1)).toThrow('ByteBudget totalBytes must be');
    const budget = new ByteBudget(10);
    expect(() => budget.reserve('a', -1)).toThrow('ByteBudget weight must be');
    const s = budget.reserve('s', 1);
    expect(() => s.acquire(-1)).toThrow('Acquired bytes must be');
    expect(() => {
      s.free(-1);
    }).toThrow('Freed bytes must be');
    const lru = new ByteBoundedLru<string, number>(s, (n) => n);
    expect(() => lru.set('x', -1)).toThrow('ByteBoundedLru sizeOf() must be');
  });

  it('a released attachment is never asked to evict', () => {
    const s = new ByteBudget(10).reserve('s', 1);
    let asked = 0;
    const consumer: ByteConsumer = {
      bytes: 10,
      evict: () => {
        asked++;
        return false;
      },
    };
    s.attach(consumer).release();
    expect(s.acquire(10)).toBe(true);
    expect(s.acquire(1)).toBe(false);
    expect(asked).toBe(0);
  });

  it('an oversized acquire evicts nothing', () => {
    const s = new ByteBudget(10).reserve('s', 1);
    const lru = new ByteBoundedLru<string, string>(s, len);
    lru.set('a', '12345');
    expect(s.acquire(11, lru)).toBe(false);
    expect(lru.has('a')).toBe(true);
  });

  it('without a requester, the largest consumer is evicted first', () => {
    const s = new ByteBudget(12).reserve('s', 1);
    const small = new ByteBoundedLru<string, string>(s, len);
    const big = new ByteBoundedLru<string, string>(s, len);
    const mid = new ByteBoundedLru<string, string>(s, len);
    small.set('s', '12');
    big.set('b1', '1234');
    big.set('b2', '1234');
    mid.set('m', '12');
    expect(s.acquire(3)).toBe(true);
    expect(big.has('b1')).toBe(false);
    expect(big.has('b2')).toBe(true);
    expect(small.size + mid.size).toBe(2);
  });

  it('budget.used sums the slices', () => {
    const budget = new ByteBudget(100);
    const a = new ByteBoundedLru<string, string>(budget.reserve('a', 1), len);
    const b = new ByteBoundedLru<string, string>(budget.reserve('b', 1), len);
    a.set('x', '123');
    b.set('y', '12345');
    expect(budget.used).toBe(8);
  });

  it('peek of a missing key is undefined', () => {
    const lru = new ByteBoundedLru<string, string>(new ByteBudget(1).reserve('s', 1), len);
    expect(lru.peek('nope')).toBeUndefined();
  });

  it('shrinks before it grows, so limits never exceed the total even during eviction', () => {
    const budget = new ByteBudget(100);
    const a = budget.reserve('a', 1);
    const sums: number[] = [];
    const lru = new ByteBoundedLru<number, number>(a, (n) => n, {
      onEvict: () => sums.push(budget.slices.reduce((n, s) => n + s.limit, 0)),
    });
    for (let i = 0; i < 10; i++) lru.set(i, 10);
    budget.reserve('b', 9); // a shrinks to 10, b grows to 90
    expect(sums.length).toBeGreaterThan(0);
    for (const sum of sums) expect(sum).toBeLessThanOrEqual(100);
  });

  it('shrinks a slice before growing one that was reserved earlier', () => {
    const budget = new ByteBudget(100);
    const a = budget.reserve('a', 1);
    const b = budget.reserve('b', 1);
    // At every eviction from b, a's allotment plus the bytes b still holds must fit in the total.
    const held: number[] = [];
    const lru = new ByteBoundedLru<number, number>(b, (n) => n, {
      onEvict: () => held.push(a.limit + b.used),
    });
    for (let i = 0; i < 5; i++) lru.set(i, 10);
    a.setWeight(9); // a grows to 90, b shrinks to 10
    expect(held).toHaveLength(4);
    for (const bytes of held) expect(bytes).toBeLessThanOrEqual(100);
    expect([a.limit, b.limit, b.used]).toEqual([90, 10, 10]);
  });

  it('a shrinking slice evicts past zero-sized entries at the head of the LRU', () => {
    // Found by the random-ops property: evicting a zero-sized entry frees nothing, which must
    // not be mistaken for a consumer that cannot evict.
    const budget = new ByteBudget(2);
    const a = budget.reserve('a', 1);
    const b = budget.reserve('b', 2); // limits: a 0, b 1
    const evicted: number[] = [];
    const lru = new ByteBoundedLru<number, number>(b, (n) => n, {
      onEvict: (key) => evicted.push(key),
    });
    expect(lru.set(0, 0)).toBe(true);
    expect(lru.set(1, 1)).toBe(true);
    a.setWeight(3); // b shrinks to 0 while holding 1 byte behind a zero-sized head
    expect([b.limit, b.used, lru.size]).toEqual([0, 0, 0]);
    expect(evicted).toEqual([0, 1]);
  });

  it('evict() frees bytes or empties the cache', () => {
    const lru = new ByteBoundedLru<number, number>(new ByteBudget(10).reserve('s', 1), (n) => n);
    lru.set(0, 0);
    lru.set(1, 0);
    lru.set(2, 3);
    lru.set(3, 0);
    expect(lru.evict()).toBe(true); // evicts 0, 1 and 2
    expect([lru.size, lru.bytes]).toEqual([1, 0]);
    expect(lru.evict()).toBe(false); // only a zero-sized entry was left
    expect(lru.size).toBe(0);
  });

  it('empties a released slice before the others grow into its bytes', () => {
    const budget = new ByteBudget(100);
    const a = budget.reserve('a', 1);
    const b = budget.reserve('b', 1);
    const held: number[] = [];
    const lru = new ByteBoundedLru<number, number>(b, (n) => n, {
      onEvict: () => held.push(a.limit + b.used),
    });
    for (let i = 0; i < 5; i++) lru.set(i, 10);
    b.release();
    expect(held).toHaveLength(5);
    for (const bytes of held) expect(bytes).toBeLessThanOrEqual(100);
    expect([a.limit, b.limit, lru.size]).toEqual([100, 0, 0]);
  });
});
