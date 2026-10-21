/**
 * `ProgressThrottle`: turns git's progress meters (dozens per second) into a bounded stream of
 * `network.progress` events. Per operation:
 *
 * - the first meter, a change of phase and a `done` meter are sent at once (the UI must see a
 *   phase start and its completion);
 * - other meters of the same phase are sent at most once per interval; the latest one is kept
 *   and sent when the interval ends (trailing edge), so the last value is never lost;
 * - messages (`remote: ...`) are sent in order and never merged, up to a cap per operation
 *   (a hostile or chatty remote cannot flood the connection); a pending meter is flushed first
 *   so the order of meters and messages is preserved.
 */
import type { ProgressEvent } from '@git-averse/application';
import type { Release } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

/** Most messages forwarded for one operation. */
export const maxProgressMessages = 500;

/** Dependencies of {@link ProgressThrottle}. */
export interface ProgressThrottleDeps {
  readonly clock: Pick<ClockPort, 'monotonic' | 'setTimeout'>;
  /** Minimum spacing of non-urgent meters. */
  readonly intervalMs: number;
  readonly emit: (e: ProgressEvent) => void;
}

/** Throttles the events of one operation. */
export class ProgressThrottle {
  readonly #deps: ProgressThrottleDeps;
  #pending: ProgressEvent | undefined;
  #timer: Release | undefined;
  #lastAt: number | undefined;
  #lastPhase: string | undefined;
  #messages = 0;
  #closed = false;

  constructor(deps: ProgressThrottleDeps) {
    this.#deps = deps;
  }

  /** Offers an event; never throws (a throwing `emit` is the caller's defect and is contained). */
  push(e: ProgressEvent): void {
    if (this.#closed) return;
    if (e.kind === 'message') {
      if (this.#messages >= maxProgressMessages) return;
      this.#messages++;
      this.#flushPending();
      this.#send(e);
      return;
    }
    const now = this.#deps.clock.monotonic();
    const urgent =
      this.#lastAt === undefined ||
      e.done ||
      e.phase !== this.#lastPhase ||
      this.#deps.intervalMs <= 0;
    if (urgent) {
      this.#clearTimer();
      this.#pending = undefined;
      this.#send(e);
      return;
    }
    if (this.#lastAt !== undefined && now - this.#lastAt >= this.#deps.intervalMs) {
      this.#clearTimer();
      this.#pending = undefined;
      this.#send(e);
      return;
    }
    this.#pending = e;
    if (this.#timer === undefined) {
      const wait = Math.max(0, this.#deps.intervalMs - (now - (this.#lastAt ?? now)));
      this.#timer = this.#deps.clock.setTimeout(() => {
        this.#timer = undefined;
        this.#flushPending();
      }, wait);
    }
  }

  /** Sends the held meter, if any. */
  flush(): void {
    this.#clearTimer();
    this.#flushPending();
  }

  /** Flushes and stops: later events are dropped, no timer stays armed. */
  close(): void {
    this.flush();
    this.#closed = true;
  }

  #flushPending(): void {
    const p = this.#pending;
    this.#pending = undefined;
    if (p !== undefined) this.#send(p);
  }

  #clearTimer(): void {
    this.#timer?.release();
    this.#timer = undefined;
  }

  #send(e: ProgressEvent): void {
    if (e.kind === 'progress') {
      this.#lastAt = this.#deps.clock.monotonic();
      this.#lastPhase = e.phase;
    }
    try {
      this.#deps.emit(e);
    } catch {
      // The sink contract says `emit` never throws; a defect there must not break a transfer.
    }
  }
}
