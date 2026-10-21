/** `ClockPort` on the Node.js event loop. */
import type { Release } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

/**
 * Wall clock (`Date.now`, clamped so it never decreases within the instance), monotonic clock
 * (`performance.now`) and event-loop timers.
 *
 * Timers keep the process alive like `setTimeout` does; release them when no longer needed.
 */
export class SystemClock implements ClockPort {
  #last = 0;

  /** Milliseconds since the Unix epoch, never smaller than a previous result. */
  now(): number {
    const t = Date.now();
    if (t > this.#last) this.#last = t;
    return this.#last;
  }

  /** Monotonic milliseconds from an arbitrary origin. */
  monotonic(): number {
    return performance.now();
  }

  /** Runs `fn` once after `ms` milliseconds (negative values count as 0). */
  setTimeout(fn: () => void, ms: number): Release {
    const handle = setTimeout(fn, Math.max(0, ms));
    return {
      release: () => {
        clearTimeout(handle);
      },
    };
  }

  /** Runs `fn` every `ms` milliseconds (at least 1) until released. */
  setInterval(fn: () => void, ms: number): Release {
    const handle = setInterval(fn, Math.max(1, ms));
    return {
      release: () => {
        clearInterval(handle);
      },
    };
  }
}
