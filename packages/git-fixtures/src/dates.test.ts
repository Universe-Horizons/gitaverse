import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  DateSequence,
  FIXTURE_DATE_STEP_SECONDS,
  FIXTURE_EPOCH_SECONDS,
  formatFixtureDate,
} from './dates.js';

describe('formatFixtureDate', () => {
  it('formats the epoch as ISO 8601 with a fixed +0000 offset', () => {
    expect(formatFixtureDate(FIXTURE_EPOCH_SECONDS)).toBe('2024-01-01T00:00:00+0000');
  });

  it('rolls over minutes, days, months and years', () => {
    expect(formatFixtureDate(FIXTURE_EPOCH_SECONDS + 59)).toBe('2024-01-01T00:00:59+0000');
    expect(formatFixtureDate(FIXTURE_EPOCH_SECONDS + 86_400 * 31)).toBe('2024-02-01T00:00:00+0000');
    expect(formatFixtureDate(FIXTURE_EPOCH_SECONDS + 86_400 * 366)).toBe(
      '2025-01-01T00:00:00+0000',
    );
  });

  it('handles the leap day', () => {
    expect(formatFixtureDate(FIXTURE_EPOCH_SECONDS + 86_400 * 59)).toBe('2024-02-29T00:00:00+0000');
  });

  it('is matched by a strict pattern for any later date', () => {
    fc.assert(
      fc.property(fc.integer({ min: 0, max: 4_000_000_000 }), (s) => {
        expect(formatFixtureDate(s)).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\+0000$/);
      }),
    );
  });
});

describe('DateSequence', () => {
  it('is monotonic: every date is exactly one step after the previous', () => {
    const seq = new DateSequence();
    let previous = Date.parse(seq.next().replace('+0000', 'Z'));
    for (let i = 0; i < 500; i++) {
      const current = Date.parse(seq.next().replace('+0000', 'Z'));
      expect(current - previous).toBe(FIXTURE_DATE_STEP_SECONDS * 1000);
      previous = current;
    }
  });

  it('starts at the epoch and sorts lexicographically in creation order', () => {
    const seq = new DateSequence();
    const dates = Array.from({ length: 2000 }, () => seq.next());
    expect(dates[0]).toBe('2024-01-01T00:00:00+0000');
    expect([...dates].sort()).toEqual(dates);
  });

  it('peek does not advance', () => {
    const seq = new DateSequence();
    expect(seq.peek()).toBe(seq.peek());
    expect(seq.next()).toBe('2024-01-01T00:00:00+0000');
    expect(seq.peek()).toBe('2024-01-01T00:01:00+0000');
  });

  it('two sequences are independent and identical', () => {
    const a = new DateSequence();
    const b = new DateSequence();
    a.next();
    a.next();
    expect(b.next()).toBe('2024-01-01T00:00:00+0000');
  });

  it('accepts a custom start', () => {
    expect(new DateSequence(0).next()).toBe('1970-01-01T00:00:00+0000');
  });
});
