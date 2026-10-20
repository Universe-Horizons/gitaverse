import { describe, expect, it } from 'vitest';

import { ManualClock, flushMicrotasks } from './__fixtures__/manual-clock.js';
import { yieldEvery } from './yield-every.js';

describe('yieldEvery', () => {
  it('returns undefined within the budget', () => {
    const clock = new ManualClock();
    const slicer = yieldEvery(8, clock);
    clock.spend(7);
    expect(slicer.tick()).toBeUndefined();
    expect(clock.pendingTimers).toBe(0);
  });

  it('yields on a 0 ms timer once the budget is spent, then starts a new slice', async () => {
    const clock = new ManualClock();
    const slicer = yieldEvery(8, clock);
    clock.spend(8);
    const p = slicer.tick();
    expect(p).toBeInstanceOf(Promise);
    expect(clock.pendingTimers).toBe(1);
    let resolved = false;
    void p?.then(() => {
      resolved = true;
    });
    await flushMicrotasks();
    expect(resolved).toBe(false);
    clock.advance(0);
    await flushMicrotasks();
    expect(resolved).toBe(true);
    expect(slicer.tick()).toBeUndefined();
    clock.spend(8);
    expect(slicer.tick()).toBeInstanceOf(Promise);
  });

  it('returns the same pending promise while a yield is in progress', () => {
    const clock = new ManualClock();
    const slicer = yieldEvery(1, clock);
    clock.spend(5);
    const a = slicer.tick();
    const b = slicer.tick();
    expect(a).toBe(b);
    expect(clock.pendingTimers).toBe(1);
  });

  it('a long loop yields roughly once per budget', async () => {
    const clock = new ManualClock();
    const slicer = yieldEvery(8, clock);
    let yields = 0;
    const loop = (async () => {
      for (let i = 0; i < 100; i++) {
        clock.spend(1); // 1 ms of work per item
        const p = slicer.tick();
        if (p !== undefined) {
          yields++;
          await p;
        }
      }
    })();
    for (let i = 0; i < 200; i++) {
      clock.advance(0);
      await flushMicrotasks();
    }
    await loop;
    expect(yields).toBe(12);
  });

  it('budget 0 yields on every tick', () => {
    const clock = new ManualClock();
    expect(yieldEvery(0, clock).tick()).toBeInstanceOf(Promise);
  });
});
