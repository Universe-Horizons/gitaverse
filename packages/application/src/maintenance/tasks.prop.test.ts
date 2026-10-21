import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { isValidPrune, normalizeTasks } from './tasks.js';
import { maintenanceTasks } from './types.js';

const taskArb = fc.constantFrom(...maintenanceTasks);

describe('normalizeTasks (property)', () => {
  it('is idempotent, canonical, duplicate-free and keeps exactly the requested set', () => {
    fc.assert(
      fc.property(fc.array(taskArb, { minLength: 1, maxLength: 12 }), (tasks) => {
        const once = normalizeTasks(tasks);
        expect(once.ok).toBe(true);
        if (!once.ok) return;
        expect(new Set(once.value)).toEqual(new Set(tasks));
        expect(once.value.length).toBe(new Set(tasks).size);
        const idx = once.value.map((t) => maintenanceTasks.indexOf(t));
        expect([...idx].sort((a, b) => a - b)).toEqual(idx);
        expect(normalizeTasks(once.value)).toEqual(once);
      }),
    );
  });
  it('does not depend on input order', () => {
    fc.assert(
      fc.property(fc.shuffledSubarray([...maintenanceTasks], { minLength: 1 }), (tasks) => {
        expect(normalizeTasks(tasks)).toEqual(normalizeTasks([...tasks].reverse()));
      }),
    );
  });
});

describe('isValidPrune (property)', () => {
  it('never accepts text that could be read as an option or contains whitespace', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary' }), (s) => {
        if (isValidPrune(s)) {
          expect(s.startsWith('-')).toBe(false);
          expect(/\s/.test(s)).toBe(false);
        }
      }),
      { numRuns: 500 },
    );
  });
  it('accepts every well-formed expiry', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 0, max: 999_999 }),
        fc.constantFrom('second', 'minute', 'hour', 'day', 'week', 'month', 'year'),
        fc.boolean(),
        (n, unit, plural) => {
          expect(isValidPrune(`${n}.${unit}${plural ? 's' : ''}.ago`)).toBe(true);
        },
      ),
    );
  });
});
