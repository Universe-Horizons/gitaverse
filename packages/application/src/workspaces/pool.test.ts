import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { clampConcurrency, mapPool } from './internal/pool.js';

describe('mapPool', () => {
  it('keeps order and never exceeds the limit', async () => {
    let inFlight = 0;
    let max = 0;
    const slots = await mapPool([1, 2, 3, 4, 5, 6, 7], 3, async (n) => {
      inFlight++;
      max = Math.max(max, inFlight);
      await new Promise((r) => setTimeout(r, 5 - (n % 3)));
      inFlight--;
      return n * 2;
    });
    expect(max).toBeLessThanOrEqual(3);
    expect(slots.map((s) => (s.ran ? s.value : -1))).toEqual([2, 4, 6, 8, 10, 12, 14]);
  });
  it('stops starting items after an abort', async () => {
    const c = new AbortController();
    const slots = await mapPool(
      [1, 2, 3, 4],
      1,
      async (n) => {
        if (n === 2) c.abort();
        return n;
      },
      c.signal,
    );
    expect(slots.map((s) => s.ran)).toEqual([true, true, false, false]);
  });
  it('handles empty input and rethrows defects after draining', async () => {
    expect(await mapPool([], 4, () => Promise.resolve(1))).toEqual([]);
    await expect(
      mapPool([1, 2, 3], 2, (n) =>
        n === 1 ? Promise.reject(new Error('boom')) : Promise.resolve(n),
      ),
    ).rejects.toThrow('boom');
  });
  it('property: every item runs exactly once without abort', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.array(fc.integer(), { maxLength: 30 }),
        fc.integer({ min: -2, max: 40 }),
        async (items, limit) => {
          const seen: number[] = [];
          const slots = await mapPool(items, limit, (n, i) => {
            seen.push(i);
            return Promise.resolve(n);
          });
          expect(seen.sort((a, b) => a - b)).toEqual(items.map((_, i) => i));
          expect(slots.every((s) => s.ran)).toBe(true);
        },
      ),
    );
  });
  it('clampConcurrency', () => {
    expect(clampConcurrency(undefined, 3)).toBe(3);
    expect(clampConcurrency(0, 3)).toBe(1);
    expect(clampConcurrency(99, 3)).toBe(16);
    expect(clampConcurrency(Number.NaN, 4)).toBe(4);
    expect(clampConcurrency(2.9, 4)).toBe(2);
  });
});
