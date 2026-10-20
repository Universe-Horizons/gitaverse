import { describe, expect, it, vi } from 'vitest';

import { Lru } from './lru.js';

describe('Lru', () => {
  it('evicts the least recently used entry beyond max', () => {
    const onEvict = vi.fn();
    const lru = new Lru<string, number>(2, { onEvict });
    lru.set('a', 1).set('b', 2);
    expect(lru.get('a')).toBe(1); // a is now most recent
    lru.set('c', 3);
    expect(lru.has('b')).toBe(false);
    expect([...lru.keys()]).toEqual(['a', 'c']);
    expect(onEvict).toHaveBeenCalledWith('b', 2);
    expect(lru.size).toBe(2);
    expect(lru.max).toBe(2);
  });

  it('overwriting refreshes recency without eviction callbacks', () => {
    const onEvict = vi.fn();
    const lru = new Lru<string, number>(2, { onEvict });
    lru.set('a', 1).set('b', 2).set('a', 10).set('c', 3);
    expect(lru.peek('a')).toBe(10);
    expect(lru.has('b')).toBe(false);
    expect(onEvict).toHaveBeenCalledTimes(1);
  });

  it('peek and has do not change recency', () => {
    const lru = new Lru<string, number>(2);
    lru.set('a', 1).set('b', 2);
    expect(lru.peek('a')).toBe(1);
    expect(lru.has('a')).toBe(true);
    lru.set('c', 3);
    expect(lru.has('a')).toBe(false);
  });

  it('get of a missing key returns undefined; stored undefined values are kept', () => {
    const lru = new Lru<string, number | undefined>(2);
    expect(lru.get('x')).toBeUndefined();
    lru.set('u', undefined).set('v', 1);
    expect(lru.get('u')).toBeUndefined();
    lru.set('w', 2); // u was refreshed by get, so v is evicted
    expect(lru.has('u')).toBe(true);
    expect(lru.has('v')).toBe(false);
  });

  it('delete and clear', () => {
    const lru = new Lru<number, string>(3);
    lru.set(1, 'a').set(2, 'b');
    expect(lru.delete(1)).toBe(true);
    expect(lru.delete(1)).toBe(false);
    lru.clear();
    expect(lru.size).toBe(0);
  });

  it('max = 1 keeps only the latest', () => {
    const lru = new Lru<string, number>(1);
    lru.set('a', 1).set('b', 2);
    expect([...lru.keys()]).toEqual(['b']);
  });

  it.each([0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY])('rejects max %s', (max) => {
    expect(() => new Lru(max)).toThrow('Invariant failed');
  });

  it('handles many entries', () => {
    const lru = new Lru<number, number>(1000);
    for (let i = 0; i < 100_000; i++) lru.set(i, i);
    expect(lru.size).toBe(1000);
    expect(lru.has(98_999)).toBe(false);
    expect(lru.has(99_000)).toBe(true);
  });
});
