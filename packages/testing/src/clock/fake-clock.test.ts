import { describe, expect, it } from 'vitest';

import { timeoutSignal } from '@git-averse/kernel';

import { FAKE_CLOCK_EPOCH_MS, FakeClock } from './fake-clock.js';

describe('FakeClock', () => {
  it('starts at the fixture epoch and monotonic 0 by default', () => {
    const c = new FakeClock();
    expect(c.now()).toBe(FAKE_CLOCK_EPOCH_MS);
    expect(c.monotonic()).toBe(0);
    expect(c.elapsed).toBe(0);
    expect(c.pendingTimers).toBe(0);
    expect(c.nextTimerAt).toBeUndefined();
  });

  it('honours explicit start times and moves both clocks together', async () => {
    const c = new FakeClock({ now: 1000, monotonic: 50 });
    await c.advance(25);
    expect(c.now()).toBe(1025);
    expect(c.monotonic()).toBe(75);
    expect(c.elapsed).toBe(25);
  });

  it('fires timers in due order, ties in creation order', async () => {
    const c = new FakeClock();
    const order: string[] = [];
    c.setTimeout(() => order.push('b@20'), 20);
    c.setTimeout(() => order.push('a@10'), 10);
    c.setTimeout(() => order.push('c@20'), 20);
    c.setTimeout(() => order.push('zero'), 0);
    expect(c.pendingTimers).toBe(4);
    await c.advance(20);
    expect(order).toEqual(['zero', 'a@10', 'b@20', 'c@20']);
    expect(c.pendingTimers).toBe(0);
    expect(c.firedTimers).toBe(4);
  });

  it('does not fire a timer before its due time', async () => {
    const c = new FakeClock();
    let fired = false;
    c.setTimeout(() => {
      fired = true;
    }, 100);
    await c.advance(99);
    expect(fired).toBe(false);
    expect(c.nextTimerAt).toBe(100);
    await c.advance(1);
    expect(fired).toBe(true);
  });

  it('reports the clock at the due time inside a callback', async () => {
    const c = new FakeClock();
    const seen: number[] = [];
    c.setTimeout(() => seen.push(c.monotonic()), 30);
    c.setTimeout(() => seen.push(c.monotonic()), 70);
    await c.advance(100);
    expect(seen).toEqual([30, 70]);
    expect(c.monotonic()).toBe(100);
  });

  it('fires timers created by callbacks within the advanced window', async () => {
    const c = new FakeClock();
    const order: number[] = [];
    c.setTimeout(() => {
      order.push(c.monotonic());
      c.setTimeout(() => order.push(c.monotonic()), 5);
    }, 10);
    await c.advance(15);
    expect(order).toEqual([10, 15]);
  });

  it('lets async continuations resumed by a timer finish before the next timer', async () => {
    const c = new FakeClock();
    const log: string[] = [];
    const wait = (ms: number): Promise<void> =>
      new Promise((resolve) => {
        c.setTimeout(resolve, ms);
      });
    const task = async (): Promise<void> => {
      await wait(10);
      log.push('after first wait');
      await Promise.resolve();
      log.push('after microtask');
    };
    void task();
    c.setTimeout(() => log.push('timer@11'), 11);
    await c.advance(20);
    expect(log).toEqual(['after first wait', 'after microtask', 'timer@11']);
  });

  it('release cancels a pending timer and is idempotent', async () => {
    const c = new FakeClock();
    let fired = 0;
    const r = c.setTimeout(() => fired++, 10);
    r.release();
    r.release();
    expect(c.pendingTimers).toBe(0);
    await c.advance(100);
    expect(fired).toBe(0);
  });

  it('treats negative, NaN and infinite delays as 0', async () => {
    const c = new FakeClock();
    const fired: string[] = [];
    c.setTimeout(() => fired.push('neg'), -5);
    c.setTimeout(() => fired.push('nan'), Number.NaN);
    c.setTimeout(() => fired.push('inf'), Number.POSITIVE_INFINITY);
    await c.advance(0);
    expect(fired).toEqual(['neg', 'nan', 'inf']);
    await c.advance(-10);
    expect(c.elapsed).toBe(0);
  });

  it('repeats intervals until released', async () => {
    const c = new FakeClock();
    const at: number[] = [];
    const r = c.setInterval(() => at.push(c.monotonic()), 10);
    await c.advance(35);
    expect(at).toEqual([10, 20, 30]);
    r.release();
    await c.advance(100);
    expect(at).toEqual([10, 20, 30]);
  });

  it('gives an interval with a non-positive period a 1 ms period', async () => {
    const c = new FakeClock();
    let n = 0;
    c.setInterval(() => n++, 0);
    await c.advance(5);
    expect(n).toBe(5);
  });

  it('can release an interval from its own callback', async () => {
    const c = new FakeClock();
    let n = 0;
    const r = c.setInterval(() => {
      n++;
      if (n === 2) r.release();
    }, 10);
    await c.advance(100);
    expect(n).toBe(2);
    expect(c.pendingTimers).toBe(0);
  });

  it('runNext jumps to the next timer', async () => {
    const c = new FakeClock();
    const fired: number[] = [];
    c.setTimeout(() => fired.push(1), 500);
    c.setTimeout(() => fired.push(2), 900);
    expect(await c.runNext()).toBe(true);
    expect(fired).toEqual([1]);
    expect(c.monotonic()).toBe(500);
    expect(await c.runNext()).toBe(true);
    expect(c.monotonic()).toBe(900);
    expect(await c.runNext()).toBe(false);
  });

  it('runAll drains chains of timers and advances time to the last one', async () => {
    const c = new FakeClock();
    let depth = 0;
    const step = (): void => {
      depth++;
      if (depth < 5) c.setTimeout(step, 100);
    };
    c.setTimeout(step, 100);
    await c.runAll();
    expect(depth).toBe(5);
    expect(c.monotonic()).toBe(500);
    expect(c.pendingTimers).toBe(0);
  });

  it('runAll rejects for an interval that never settles', async () => {
    const c = new FakeClock();
    c.setInterval(() => undefined, 1);
    await expect(c.runAll(50)).rejects.toThrow(/more than 50 timers/);
  });

  it('advance rejects with the error a callback throws and keeps the other timers', async () => {
    const c = new FakeClock();
    c.setTimeout(() => {
      throw new Error('boom');
    }, 1);
    let later = false;
    c.setTimeout(() => {
      later = true;
    }, 2);
    await expect(c.advance(10)).rejects.toThrow('boom');
    expect(later).toBe(false);
    expect(c.pendingTimers).toBe(1);
    await c.advance(10);
    expect(later).toBe(true);
  });

  it('reset cancels everything', async () => {
    const c = new FakeClock();
    let n = 0;
    c.setTimeout(() => n++, 1);
    c.setInterval(() => n++, 1);
    c.reset();
    await c.advance(10);
    expect(n).toBe(0);
  });

  it('drives kernel timeoutSignal', async () => {
    const c = new FakeClock();
    const t = timeoutSignal(c, 1000);
    expect(t.signal.aborted).toBe(false);
    await c.advance(999);
    expect(t.signal.aborted).toBe(false);
    await c.advance(1);
    expect(t.signal.aborted).toBe(true);
    t.release();
  });

  it('handles many timers in order', async () => {
    const c = new FakeClock();
    const out: number[] = [];
    for (let i = 999; i >= 0; i--) c.setTimeout(() => out.push(i), i);
    await c.advance(1000);
    expect(out).toEqual(Array.from({ length: 1000 }, (_, i) => i));
  });
});
