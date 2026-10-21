/** Polling waits for gating tests (ADR-0003: no sleeps, no latency assertions). */
import type { FakeClock } from '../clock/fake-clock.js';
import { flushMicrotasks, realDelay } from '../internal/flush.js';

/** Options of {@link eventually}. */
export interface EventuallyOptions {
  /** Give up after this many milliseconds (fake time with `clock`); default 5000. */
  readonly timeoutMs?: number;
  /** Advance this clock between polls instead of waiting in real time. */
  readonly clock?: FakeClock;
  /** Milliseconds between polls (default 10). */
  readonly intervalMs?: number;
  /** Text added to the timeout error. */
  readonly message?: string;
}

/**
 * Resolves as soon as `pred` returns true; rejects with the last predicate error, or a timeout
 * error, after `timeoutMs`. With a `FakeClock` each poll advances fake time by `intervalMs`
 * (firing due timers), so code driven by that clock makes progress and no real time passes.
 */
export async function eventually(
  pred: () => boolean | Promise<boolean>,
  opts: EventuallyOptions = {},
): Promise<void> {
  const timeoutMs = opts.timeoutMs ?? 5000;
  const interval = Math.max(1, opts.intervalMs ?? 10);
  let waited = 0;
  let lastError: unknown;
  for (;;) {
    try {
      if (await pred()) return;
      lastError = undefined;
    } catch (e: unknown) {
      // An assertion inside the predicate counts as "not yet"; reported if it never passes.
      lastError = e;
    }
    if (waited >= timeoutMs) break;
    const step = Math.min(interval, timeoutMs - waited);
    if (opts.clock === undefined) await realDelay(step);
    else await opts.clock.advance(step);
    await flushMicrotasks();
    waited += step;
  }
  if (lastError instanceof Error) throw lastError;
  if (lastError !== undefined) {
    throw new Error(
      `eventually: the predicate kept failing: ${typeof lastError === 'string' ? lastError : Object.prototype.toString.call(lastError)}`,
      {
        cause: lastError,
      },
    );
  }
  const suffix = opts.message === undefined ? '' : `: ${opts.message}`;
  throw new Error(
    `eventually: condition not met within ${String(timeoutMs)} ms${opts.clock === undefined ? '' : ' of fake time'}${suffix}`,
  );
}
