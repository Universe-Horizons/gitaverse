import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { SingleValueCache } from './single-value-cache.js';

const areas = ['refs', 'head', 'index'] as const;
type Area = (typeof areas)[number];
type Gens = Readonly<Record<Area, number>>;

/**
 * Model: a generation clock bumped at random; concurrent reads start (recording `seen`) and
 * finish (calling setIfUnchanged with the clock's current value) in random order.
 */
type Step =
  | { readonly kind: 'bump'; readonly area: Area }
  | { readonly kind: 'start' }
  | { readonly kind: 'finish'; readonly read: number };

const arbStep: fc.Arbitrary<Step> = fc.oneof(
  fc.record({ kind: fc.constant('bump' as const), area: fc.constantFrom(...areas) }),
  fc.record({ kind: fc.constant('start' as const) }),
  fc.record({ kind: fc.constant('finish' as const), read: fc.nat(10) }),
);

describe('SingleValueCache properties', () => {
  it('setIfUnchanged rejects every stale write; the cache never regresses', () => {
    fc.assert(
      fc.property(fc.array(arbStep, { maxLength: 80 }), (steps) => {
        const cache = new SingleValueCache<Gens, Gens>();
        let clock: Gens = { refs: 0, head: 0, index: 0 };
        const inFlight: Gens[] = [];
        for (const step of steps) {
          if (step.kind === 'bump') {
            clock = { ...clock, [step.area]: clock[step.area] + 1 };
          } else if (step.kind === 'start') {
            inFlight.push(clock);
          } else if (inFlight.length > 0) {
            const [seen] = inFlight.splice(step.read % inFlight.length, 1);
            if (seen === undefined) continue;
            const before = cache.get();
            const stored = cache.setIfUnchanged(seen, seen, clock);
            const fresh = areas.every((a) => seen[a] === clock[a]);
            const older =
              before !== undefined && areas.some((a) => before.generations[a] > seen[a]);
            expect(stored).toBe(fresh && !older);
            const after = cache.get();
            if (stored) expect(after?.value).toBe(seen);
            else expect(after).toBe(before);
            // The cached value (the generations it was read at) is never older than before.
            if (before !== undefined && after !== undefined) {
              for (const a of areas) {
                expect(after.generations[a]).toBeGreaterThanOrEqual(before.generations[a]);
              }
            }
          }
        }
      }),
    );
  });
});
