/** Deterministic {@link ClockPort}: time moves only when a test advances it. */
import type { Release } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import { flushMicrotasks } from '../internal/flush.js';

/** Options of {@link FakeClock}. */
export interface FakeClockOptions {
  /** Wall-clock start in epoch milliseconds (default 2024-01-01T00:00:00Z). */
  readonly now?: number;
  /** Monotonic start (default 0). */
  readonly monotonic?: number;
}

interface Timer {
  /** Creation sequence; orders timers due at the same instant. */
  seq: number;
  at: number;
  readonly fn: () => void;
  /** Period of an interval timer; undefined for one-shot timers. */
  readonly every: number | undefined;
}

/** 2024-01-01T00:00:00Z, the fixture epoch, in milliseconds. */
export const FAKE_CLOCK_EPOCH_MS = 1_704_067_200_000;

const defaultRunAllLimit = 10_000;

function sanitizeDelay(ms: number): number {
  return Number.isFinite(ms) && ms > 0 ? ms : 0;
}

/**
 * A manual clock. Timers fire during {@link FakeClock.advance} in due-time order, ties broken by
 * creation order; pending promise callbacks run after every timer, so async code that a timer
 * resumes completes before the next timer fires. Timers created by a callback and due within
 * the advanced window fire in the same call.
 *
 * `now()` and `monotonic()` advance together; neither ever decreases.
 */
export class FakeClock implements ClockPort {
  #elapsed = 0;
  readonly #wallStart: number;
  readonly #monoStart: number;
  #seq = 0;
  #timers: Timer[] = [];
  #fired = 0;

  constructor(opts: FakeClockOptions = {}) {
    this.#wallStart = opts.now ?? FAKE_CLOCK_EPOCH_MS;
    this.#monoStart = opts.monotonic ?? 0;
  }

  /** Wall-clock milliseconds. */
  now(): number {
    return this.#wallStart + this.#elapsed;
  }

  /** Monotonic milliseconds. */
  monotonic(): number {
    return this.#monoStart + this.#elapsed;
  }

  /** Milliseconds advanced since construction. */
  get elapsed(): number {
    return this.#elapsed;
  }

  /** Timers (one-shot and interval) waiting to fire. */
  get pendingTimers(): number {
    return this.#timers.length;
  }

  /** Total number of timer callbacks run so far. */
  get firedTimers(): number {
    return this.#fired;
  }

  /** Due time (monotonic) of the next timer, or `undefined` when none is pending. */
  get nextTimerAt(): number | undefined {
    const t = this.#earliest();
    return t === undefined ? undefined : this.#monoStart + t.at;
  }

  setTimeout(fn: () => void, ms: number): Release {
    return this.#add(fn, sanitizeDelay(ms), undefined);
  }

  /** A non-positive or non-finite period is treated as 1 ms so an interval always makes progress. */
  setInterval(fn: () => void, ms: number): Release {
    const every = Math.max(1, sanitizeDelay(ms));
    return this.#add(fn, every, every);
  }

  /**
   * Moves time forward by `ms` (negative values count as 0), firing every timer due on the way.
   * Rejects with the first exception a timer callback throws (the remaining timers stay pending).
   */
  async advance(ms: number): Promise<void> {
    const target = this.#elapsed + sanitizeDelay(ms);
    for (;;) {
      const due = this.#earliest();
      if (due === undefined || due.at > target) break;
      this.#elapsed = Math.max(this.#elapsed, due.at);
      this.#fire(due);
      await flushMicrotasks();
    }
    this.#elapsed = target;
    await flushMicrotasks();
  }

  /** Advances to the next pending timer and fires it (and any others due at that instant). */
  async runNext(): Promise<boolean> {
    const due = this.#earliest();
    if (due === undefined) return false;
    await this.advance(due.at - this.#elapsed);
    return true;
  }

  /**
   * Fires timers until none is pending, advancing time to each one's due time.
   *
   * @throws when more than `limit` callbacks run (a self-rescheduling timer or an interval).
   */
  async runAll(limit = defaultRunAllLimit): Promise<void> {
    let runs = 0;
    await flushMicrotasks();
    for (;;) {
      const due = this.#earliest();
      if (due === undefined) return;
      if (runs >= limit) {
        throw new Error(
          `FakeClock.runAll: more than ${limit} timers fired; an interval or a timer that reschedules itself never settles`,
        );
      }
      runs++;
      this.#elapsed = Math.max(this.#elapsed, due.at);
      this.#fire(due);
      await flushMicrotasks();
    }
  }

  /** Cancels every pending timer. */
  reset(): void {
    this.#timers = [];
  }

  #add(fn: () => void, delay: number, every: number | undefined): Release {
    const timer: Timer = { seq: this.#seq++, at: this.#elapsed + delay, fn, every };
    this.#timers.push(timer);
    return {
      release: () => {
        const i = this.#timers.indexOf(timer);
        if (i >= 0) this.#timers.splice(i, 1);
      },
    };
  }

  #earliest(): Timer | undefined {
    let best: Timer | undefined;
    for (const t of this.#timers) {
      if (best === undefined || t.at < best.at || (t.at === best.at && t.seq < best.seq)) best = t;
    }
    return best;
  }

  #fire(t: Timer): void {
    if (t.every === undefined) {
      this.#timers.splice(this.#timers.indexOf(t), 1);
    } else {
      // Rescheduled intervals queue behind timers created meanwhile for the same instant.
      t.at += t.every;
      t.seq = this.#seq++;
    }
    this.#fired++;
    t.fn();
  }
}
