/** `ProgressThrottle`: leading edge, trailing edge, phases, completion, messages, cap, close. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { ProgressEvent } from '@git-averse/application';
import { FakeClock } from '@git-averse/testing';

import { maxProgressMessages, ProgressThrottle } from './progress.js';

const meter = (
  current: number,
  o: Partial<{ phase: string; done: boolean }> = {},
): ProgressEvent => ({
  kind: 'progress',
  source: 'remote',
  phase: (o.phase ?? 'receiving') as 'receiving',
  title: 'T',
  current,
  total: 100,
  percent: current,
  bytes: null,
  bytesPerSecond: null,
  done: o.done ?? false,
});
const message = (text: string): ProgressEvent => ({ kind: 'message', source: 'remote', text });

function setup(intervalMs = 100) {
  const clock = new FakeClock();
  const out: ProgressEvent[] = [];
  const t = new ProgressThrottle({ clock, intervalMs, emit: (e) => out.push(e) });
  const currents = () =>
    out.filter((e) => e.kind === 'progress').map((e) => (e as { current: number }).current);
  return { clock, out, t, currents };
}

describe('ProgressThrottle', () => {
  it('sends the first meter at once and holds the rest of the interval', () => {
    const { t, currents } = setup();
    t.push(meter(1));
    t.push(meter(2));
    t.push(meter(3));
    expect(currents()).toEqual([1]);
  });

  it('sends the latest held meter when the interval ends (trailing edge)', async () => {
    const { t, clock, currents } = setup();
    t.push(meter(1));
    t.push(meter(2));
    t.push(meter(3));
    await clock.advance(99);
    expect(currents()).toEqual([1]);
    await clock.advance(1);
    expect(currents()).toEqual([1, 3]);
    // No timer stays armed after the flush.
    await clock.advance(10_000);
    expect(currents()).toEqual([1, 3]);
  });

  it('sends a meter at once when the interval has already passed', async () => {
    const { t, clock, currents } = setup();
    t.push(meter(1));
    await clock.advance(150);
    t.push(meter(2));
    expect(currents()).toEqual([1, 2]);
  });

  it('sends phase changes and completion at once, dropping the stale held meter', () => {
    const { t, currents, out } = setup();
    t.push(meter(1));
    t.push(meter(2));
    t.push(meter(10, { phase: 'resolving' }));
    t.push(meter(11, { phase: 'resolving' }));
    t.push(meter(100, { phase: 'resolving', done: true }));
    expect(currents()).toEqual([1, 10, 100]);
    expect(out.at(-1)).toMatchObject({ done: true });
  });

  it('keeps messages in order, flushing the held meter first, and never merges them', () => {
    const { t, out } = setup();
    t.push(meter(1));
    t.push(meter(2));
    t.push(message('a'));
    t.push(message('b'));
    expect(
      out.map((e) =>
        e.kind === 'message' ? e.text : `m${String((e as { current: number }).current)}`,
      ),
    ).toEqual(['m1', 'm2', 'a', 'b']);
  });

  it('caps the messages of one operation', () => {
    const { t, out } = setup();
    for (let i = 0; i < maxProgressMessages + 50; i++) t.push(message(String(i)));
    expect(out).toHaveLength(maxProgressMessages);
  });

  it('flush sends the held meter; close flushes and drops later events and timers', async () => {
    const { t, clock, currents } = setup();
    t.push(meter(1));
    t.push(meter(2));
    t.flush();
    expect(currents()).toEqual([1, 2]);
    t.push(meter(3));
    t.push(meter(4));
    t.close();
    expect(currents()).toEqual([1, 2, 4]);
    t.push(meter(5));
    await clock.advance(1000);
    expect(currents()).toEqual([1, 2, 4]);
  });

  it('interval 0 disables throttling', () => {
    const { t, currents } = setup(0);
    for (let i = 1; i <= 5; i++) t.push(meter(i));
    expect(currents()).toEqual([1, 2, 3, 4, 5]);
  });

  it('survives a throwing sink', () => {
    const clock = new FakeClock();
    const t = new ProgressThrottle({
      clock,
      intervalMs: 0,
      emit: () => {
        throw new Error('boom');
      },
    });
    expect(() => {
      t.push(meter(1));
      t.push(message('x'));
      t.close();
    }).not.toThrow();
  });

  it('property: the last meter is always delivered after close, delivered values are increasing, count is bounded', () => {
    fc.assert(
      fc.property(
        fc.array(
          fc.oneof(
            fc.record({
              kind: fc.constant('m' as const),
              advance: fc.integer({ min: 0, max: 250 }),
            }),
            fc.record({
              kind: fc.constant('t' as const),
              advance: fc.integer({ min: 0, max: 250 }),
            }),
          ),
          { minLength: 1, maxLength: 80 },
        ),
        (steps) => {
          const clock = new FakeClock();
          const out: ProgressEvent[] = [];
          const t = new ProgressThrottle({ clock, intervalMs: 100, emit: (e) => out.push(e) });
          let n = 0;
          let last = 0;
          for (const s of steps) {
            if (s.kind === 'm') {
              n++;
              last = n;
              t.push(meter(n));
            }
            void clock.advance(s.advance);
          }
          t.close();
          const cur = out
            .filter((e) => e.kind === 'progress')
            .map((e) => (e as { current: number }).current);
          expect(cur.at(-1)).toBe(last === 0 ? undefined : last);
          expect(cur).toEqual([...cur].sort((a, b) => a - b));
          expect(cur.length).toBeLessThanOrEqual(n);
        },
      ),
    );
  });
});
