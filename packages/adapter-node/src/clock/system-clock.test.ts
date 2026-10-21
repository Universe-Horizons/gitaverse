import { afterEach, describe, expect, it, vi } from 'vitest';

import { SystemClock } from './system-clock.js';

describe('SystemClock', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it('now() never decreases even when the wall clock steps back', () => {
    const clock = new SystemClock();
    const spy = vi.spyOn(Date, 'now');
    spy.mockReturnValueOnce(1000).mockReturnValueOnce(500).mockReturnValueOnce(1500);
    expect(clock.now()).toBe(1000);
    expect(clock.now()).toBe(1000);
    expect(clock.now()).toBe(1500);
  });

  it('now() tracks the wall clock', () => {
    const before = Date.now();
    const t = new SystemClock().now();
    expect(t).toBeGreaterThanOrEqual(before);
    expect(t).toBeLessThanOrEqual(Date.now());
  });

  it('monotonic() is non-decreasing', () => {
    const clock = new SystemClock();
    let last = clock.monotonic();
    for (let i = 0; i < 1000; i++) {
      const t = clock.monotonic();
      expect(t).toBeGreaterThanOrEqual(last);
      last = t;
    }
  });

  it('setTimeout fires once; release cancels; negative delays count as 0', () => {
    vi.useFakeTimers();
    const clock = new SystemClock();
    const fn = vi.fn();
    const cancelled = vi.fn();
    clock.setTimeout(fn, -5);
    const r = clock.setTimeout(cancelled, 10);
    r.release();
    r.release();
    vi.advanceTimersByTime(20);
    expect(fn).toHaveBeenCalledTimes(1);
    expect(cancelled).not.toHaveBeenCalled();
  });

  it('setInterval repeats until released', () => {
    vi.useFakeTimers();
    const clock = new SystemClock();
    const fn = vi.fn();
    const r = clock.setInterval(fn, 10);
    vi.advanceTimersByTime(35);
    expect(fn).toHaveBeenCalledTimes(3);
    r.release();
    vi.advanceTimersByTime(100);
    expect(fn).toHaveBeenCalledTimes(3);
    const zero = vi.fn();
    const z = clock.setInterval(zero, 0);
    vi.advanceTimersByTime(3);
    expect(zero).toHaveBeenCalledTimes(3);
    z.release();
  });
});
