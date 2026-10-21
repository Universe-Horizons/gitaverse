import { describe, expect, it } from 'vitest';

import { FakeClock } from '@git-averse/testing';

import { EventShaper, type EventPolicy } from './event-shaper.js';

function setup(policies: Record<string, EventPolicy>) {
  const clock = new FakeClock();
  const out: [string, unknown, unknown][] = [];
  const shaper = new EventShaper(clock, (e, p, s) => out.push([e, p, s]), policies);
  return { clock, out, shaper };
}

const sum: EventPolicy = {
  kind: 'coalesce',
  windowMs: 10,
  key: (p) => (p as { k: string }).k,
  merge: (a, b) => ({
    k: (b as { k: string }).k,
    n: (a as { n: number }).n + (b as { n: number }).n,
  }),
};
const throttle: EventPolicy = {
  kind: 'throttle',
  windowMs: 10,
  key: (p) => (p as { k: string }).k,
  flushNow: (p) => (p as { done?: boolean }).done === true,
};

describe('EventShaper', () => {
  it('passes events without a policy straight through', () => {
    const { out, shaper } = setup({});
    shaper.push('x', 1, { repoId: 'r' });
    expect(out).toEqual([['x', 1, { repoId: 'r' }]]);
  });

  it('passes events straight through when the window is zero', () => {
    const { out, shaper } = setup({ c: { ...sum, windowMs: 0 }, t: { ...throttle, windowMs: 0 } });
    shaper.push('c', { k: 'a', n: 1 });
    shaper.push('c', { k: 'a', n: 1 });
    shaper.push('t', { k: 'a' });
    shaper.push('t', { k: 'a' });
    expect(out).toHaveLength(4);
  });

  it('coalesces per key and keeps the latest scope', async () => {
    const { clock, out, shaper } = setup({ c: sum });
    shaper.push('c', { k: 'a', n: 1 }, { repoId: 'old' });
    shaper.push('c', { k: 'a', n: 2 }, { repoId: 'new' });
    shaper.push('c', { k: 'b', n: 5 });
    expect(shaper.pending).toBe(2);
    await clock.advance(10);
    expect(out).toEqual([
      ['c', { k: 'a', n: 3 }, { repoId: 'new' }],
      ['c', { k: 'b', n: 5 }, undefined],
    ]);
    expect(shaper.pending).toBe(0);
  });

  it('throttles with leading and trailing edges', async () => {
    const { clock, out, shaper } = setup({ t: throttle });
    shaper.push('t', { k: 'a', v: 1 });
    shaper.push('t', { k: 'a', v: 2 });
    shaper.push('t', { k: 'a', v: 3 });
    expect(out.map(([, p]) => (p as { v: number }).v)).toEqual([1]);
    await clock.advance(10);
    expect(out.map(([, p]) => (p as { v: number }).v)).toEqual([1, 3]);
    await clock.advance(10);
    expect(shaper.pending).toBe(0);
    shaper.push('t', { k: 'a', v: 4 });
    expect(out).toHaveLength(3);
  });

  it('a flushNow event goes out at once and cancels the pending one', async () => {
    const { clock, out, shaper } = setup({ t: throttle });
    shaper.push('t', { k: 'a', v: 1 });
    shaper.push('t', { k: 'a', v: 2 });
    shaper.push('t', { k: 'a', v: 3, done: true });
    shaper.push('t', { k: 'b', v: 9, done: true });
    await clock.advance(100);
    expect(out.map(([, p]) => (p as { v: number }).v)).toEqual([1, 3, 9]);
    expect(clock.pendingTimers).toBe(0);
  });

  it('dispose drops pending events and timers', async () => {
    const { clock, out, shaper } = setup({ c: sum, t: throttle });
    shaper.push('c', { k: 'a', n: 1 });
    shaper.push('t', { k: 'a' });
    shaper.push('t', { k: 'a' });
    shaper.dispose();
    shaper.dispose();
    await clock.advance(100);
    shaper.push('x', 1);
    expect(out).toHaveLength(1);
    expect(clock.pendingTimers).toBe(0);
  });
});
