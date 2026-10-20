import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { ByteBoundedLru, ByteBudget, type ByteBudgetSlice } from './byte-budget.js';

type Op =
  | { readonly kind: 'set'; readonly cache: number; readonly key: number; readonly size: number }
  | { readonly kind: 'get'; readonly cache: number; readonly key: number }
  | { readonly kind: 'delete'; readonly cache: number; readonly key: number }
  | { readonly kind: 'clear'; readonly cache: number }
  | { readonly kind: 'weight'; readonly slice: number; readonly weight: number }
  | { readonly kind: 'reserve'; readonly weight: number }
  | { readonly kind: 'release'; readonly slice: number }
  | { readonly kind: 'resize'; readonly total: number };

const arbOp: fc.Arbitrary<Op> = fc.oneof(
  {
    weight: 6,
    arbitrary: fc.record({
      kind: fc.constant('set' as const),
      cache: fc.nat(5),
      key: fc.nat(20),
      size: fc.nat(300),
    }),
  },
  {
    weight: 2,
    arbitrary: fc.record({ kind: fc.constant('get' as const), cache: fc.nat(5), key: fc.nat(20) }),
  },
  {
    weight: 1,
    arbitrary: fc.record({
      kind: fc.constant('delete' as const),
      cache: fc.nat(5),
      key: fc.nat(20),
    }),
  },
  { weight: 1, arbitrary: fc.record({ kind: fc.constant('clear' as const), cache: fc.nat(5) }) },
  {
    weight: 2,
    arbitrary: fc.record({
      kind: fc.constant('weight' as const),
      slice: fc.nat(3),
      weight: fc.nat(10),
    }),
  },
  {
    weight: 1,
    arbitrary: fc.record({ kind: fc.constant('reserve' as const), weight: fc.nat(10) }),
  },
  { weight: 1, arbitrary: fc.record({ kind: fc.constant('release' as const), slice: fc.nat(3) }) },
  {
    weight: 1,
    arbitrary: fc.record({ kind: fc.constant('resize' as const), total: fc.nat(2000) }),
  },
);

describe('ByteBudget / ByteBoundedLru invariants under random operations', () => {
  it('no slice ever exceeds its limit, limits never exceed the total, and accounting is exact', () => {
    fc.assert(
      fc.property(fc.nat(2000), fc.array(arbOp, { maxLength: 120 }), (total, ops) => {
        const budget = new ByteBudget(total);
        const slices: ByteBudgetSlice[] = [budget.reserve('s0', 1), budget.reserve('s1', 2)];
        // Two caches per slice, sharing it (diffs + blobs of one session).
        const caches: { slice: ByteBudgetSlice; lru: ByteBoundedLru<number, number> }[] = [];
        const addCaches = (slice: ByteBudgetSlice): void => {
          for (let i = 0; i < 2; i++) {
            caches.push({ slice, lru: new ByteBoundedLru<number, number>(slice, (v) => v) });
          }
        };
        slices.forEach(addCaches);

        const check = (): void => {
          let sumLimits = 0;
          for (const s of budget.slices) {
            sumLimits += s.limit;
            expect(s.used).toBeLessThanOrEqual(s.limit);
            const held = caches.filter((c) => c.slice === s).reduce((n, c) => n + c.lru.bytes, 0);
            expect(s.used).toBe(held);
          }
          expect(sumLimits).toBeLessThanOrEqual(budget.totalBytes);
          for (const s of slices.filter((x) => x.released)) expect(s.used).toBe(0);
        };

        for (const op of ops) {
          const cache = 'cache' in op ? caches[op.cache % caches.length] : undefined;
          switch (op.kind) {
            case 'set': {
              const stored = cache?.lru.set(op.key, op.size);
              if (stored === true) expect(cache?.lru.peek(op.key)).toBe(op.size);
              else expect(cache?.lru.has(op.key)).toBe(false);
              break;
            }
            case 'get':
              cache?.lru.get(op.key);
              break;
            case 'delete':
              cache?.lru.delete(op.key);
              break;
            case 'clear':
              cache?.lru.clear();
              break;
            case 'weight':
              slices[op.slice % slices.length]?.setWeight(op.weight);
              break;
            case 'reserve': {
              const s = budget.reserve(`s${String(slices.length)}`, op.weight);
              slices.push(s);
              addCaches(s);
              break;
            }
            case 'release':
              slices[op.slice % slices.length]?.release();
              break;
            case 'resize':
              budget.resize(op.total);
              break;
          }
          check();
        }
      }),
    );
  });

  it('redistribution is proportional: limits differ from the exact share by less than 1 byte', () => {
    fc.assert(
      fc.property(
        fc.nat(1_000_000),
        fc.array(fc.integer({ min: 1, max: 100 }), { minLength: 1, maxLength: 8 }),
        (total, weights) => {
          const budget = new ByteBudget(total);
          const slices = weights.map((w, i) => budget.reserve(`s${String(i)}`, w));
          const sum = weights.reduce((a, b) => a + b, 0);
          slices.forEach((s, i) => {
            const exact = (total * (weights[i] ?? 0)) / sum;
            expect(exact - s.limit).toBeGreaterThanOrEqual(0);
            expect(exact - s.limit).toBeLessThan(1);
          });
        },
      ),
    );
  });
});
