import { describe, expect, it, vi } from 'vitest';

import { ManualClock } from './__fixtures__/manual-clock.js';
import { AbortedError, AppError } from './errors.js';
import { abortReason, linkSignals, onAbort, throwIfAborted, timeoutSignal } from './signals.js';

/** Counts abort listeners currently attached to a signal (Node keeps them on the EventTarget). */
function spyListeners(signal: AbortSignal): { readonly count: () => number } {
  let n = 0;
  const add = signal.addEventListener.bind(signal);
  const remove = signal.removeEventListener.bind(signal);
  vi.spyOn(signal, 'addEventListener').mockImplementation((type, fn, opts) => {
    if (type === 'abort') n++;
    add(type, fn, opts);
  });
  vi.spyOn(signal, 'removeEventListener').mockImplementation((type, fn, opts) => {
    if (type === 'abort') n--;
    remove(type, fn, opts);
  });
  return { count: () => n };
}

describe('onAbort', () => {
  it('runs once on abort', () => {
    const c = new AbortController();
    const fn = vi.fn();
    onAbort(c.signal, fn);
    c.abort();
    c.abort();
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('runs synchronously when already aborted', () => {
    const c = new AbortController();
    c.abort();
    const fn = vi.fn();
    const h = onAbort(c.signal, fn);
    expect(fn).toHaveBeenCalledTimes(1);
    h.release();
    h.release();
  });

  it('release detaches and is idempotent', () => {
    const c = new AbortController();
    const spy = spyListeners(c.signal);
    const fn = vi.fn();
    const h = onAbort(c.signal, fn);
    expect(spy.count()).toBe(1);
    h.release();
    h.release();
    expect(spy.count()).toBe(0);
    c.abort();
    expect(fn).not.toHaveBeenCalled();
  });

  it('release after the abort fired is a no-op', () => {
    const c = new AbortController();
    const spy = spyListeners(c.signal);
    const h = onAbort(c.signal, () => undefined);
    c.abort();
    h.release();
    expect(spy.count()).toBe(1); // removed by { once: true }, not by release()
  });
});

describe('linkSignals', () => {
  it('aborts when any source aborts, with that reason', () => {
    const a = new AbortController();
    const b = new AbortController();
    const linked = linkSignals(a.signal, undefined, b.signal);
    expect(linked.signal.aborted).toBe(false);
    const reason = AppError.timeout(1);
    b.abort(reason);
    expect(linked.signal.aborted).toBe(true);
    expect(linked.signal.reason).toBe(reason);
    a.abort('later');
    expect(linked.signal.reason).toBe(reason);
  });

  it('is already aborted when a source is', () => {
    const a = new AbortController();
    const b = new AbortController();
    a.abort('first');
    const spyB = spyListeners(b.signal);
    const linked = linkSignals(a.signal, b.signal);
    expect(linked.signal.aborted).toBe(true);
    expect(linked.signal.reason).toBe('first');
    expect(spyB.count()).toBe(0);
  });

  it('detaches earlier listeners when a later source is already aborted', () => {
    const a = new AbortController();
    const b = new AbortController();
    b.abort('b');
    const spyA = spyListeners(a.signal);
    const linked = linkSignals(a.signal, b.signal);
    expect(linked.signal.reason).toBe('b');
    expect(spyA.count()).toBe(0);
  });

  it('never aborts without sources', () => {
    expect(linkSignals().signal.aborted).toBe(false);
    expect(linkSignals(undefined, undefined).signal.aborted).toBe(false);
  });

  it('release removes every listener from the sources and does not abort', () => {
    const a = new AbortController();
    const b = new AbortController();
    const spyA = spyListeners(a.signal);
    const spyB = spyListeners(b.signal);
    const linked = linkSignals(a.signal, b.signal);
    expect(spyA.count() + spyB.count()).toBe(2);
    linked.release();
    linked.release();
    expect(spyA.count() + spyB.count()).toBe(0);
    a.abort();
    expect(linked.signal.aborted).toBe(false);
  });

  it('detaches the other sources once one aborts', () => {
    const a = new AbortController();
    const b = new AbortController();
    const spyB = spyListeners(b.signal);
    linkSignals(a.signal, b.signal);
    a.abort();
    expect(spyB.count()).toBe(0);
  });

  it('does not accumulate listeners on a long-lived source', () => {
    const host = new AbortController();
    const spy = spyListeners(host.signal);
    for (let i = 0; i < 1000; i++) linkSignals(host.signal).release();
    expect(spy.count()).toBe(0);
  });
});

describe('timeoutSignal', () => {
  it('aborts with Timeout after ms of clock time', () => {
    const clock = new ManualClock();
    const t = timeoutSignal(clock, 100);
    clock.advance(99);
    expect(t.signal.aborted).toBe(false);
    clock.advance(1);
    expect(t.signal.aborted).toBe(true);
    expect(abortReason(t.signal).code).toBe('Timeout');
    expect(abortReason(t.signal).message.params).toEqual({ ms: 100 });
    t.release();
  });

  it('release cancels the timer', () => {
    const clock = new ManualClock();
    const t = timeoutSignal(clock, 10);
    expect(clock.pendingTimers).toBe(1);
    t.release();
    t.release();
    expect(clock.pendingTimers).toBe(0);
    clock.advance(100);
    expect(t.signal.aborted).toBe(false);
  });

  it.each([0, -5, Number.NEGATIVE_INFINITY])('aborts immediately for %s', (ms) => {
    const clock = new ManualClock();
    const t = timeoutSignal(clock, ms);
    expect(t.signal.aborted).toBe(true);
    expect(abortReason(t.signal).code).toBe('Timeout');
    expect(clock.pendingTimers).toBe(0);
    t.release();
  });

  it.each([Number.POSITIVE_INFINITY, Number.NaN])('never aborts for %s', (ms) => {
    const clock = new ManualClock();
    const t = timeoutSignal(clock, ms);
    clock.advance(1e12);
    expect(t.signal.aborted).toBe(false);
    expect(clock.pendingTimers).toBe(0);
    t.release();
  });

  it('composes with linkSignals: timeout reason propagates', () => {
    const clock = new ManualClock();
    const user = new AbortController();
    const t = timeoutSignal(clock, 5);
    const linked = linkSignals(user.signal, t.signal);
    clock.advance(5);
    expect(abortReason(linked.signal).code).toBe('Timeout');
    linked.release();
    t.release();
  });
});

describe('abortReason / throwIfAborted', () => {
  it('maps non-AppError reasons to Cancelled', () => {
    const c = new AbortController();
    c.abort();
    expect(abortReason(c.signal).code).toBe('Cancelled');
    const d = new AbortController();
    d.abort(new Error('x'));
    expect(abortReason(d.signal).code).toBe('Cancelled');
  });

  it('throwIfAborted is silent without a signal or before abort', () => {
    expect(() => {
      throwIfAborted();
    }).not.toThrow();
    const c = new AbortController();
    expect(() => {
      throwIfAborted(c.signal);
    }).not.toThrow();
  });

  it('throwIfAborted throws AbortedError with the reason', () => {
    const c = new AbortController();
    const reason = AppError.timeout(3);
    c.abort(reason);
    try {
      throwIfAborted(c.signal);
      expect.unreachable();
    } catch (e: unknown) {
      expect(e).toBeInstanceOf(AbortedError);
      expect((e as AbortedError).error).toBe(reason);
    }
  });
});

describe('timeoutSignal reason for non-positive deadlines', () => {
  it('reports 0 ms for a negative deadline', () => {
    const t = timeoutSignal(new ManualClock(), -5);
    expect(abortReason(t.signal).message.params).toEqual({ ms: 0 });
  });
});
