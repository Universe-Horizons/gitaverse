/**
 * Coalesces raw watcher events into `WatchBatch`es: a fixed window opened by the first event,
 * de-duplicated paths, and an overflow flag instead of unbounded growth.
 */
import type { Logger, Release, TimerSource } from '@git-averse/kernel';
import type { WatchBatch } from '@git-averse/ports';

/** Coalescing parameters. */
export interface CoalesceOptions {
  /** Window length in milliseconds, opened by the first event of a batch. */
  readonly windowMs: number;
  /** Distinct paths kept per batch; beyond it the batch is flagged `overflow` (paths dropped). */
  readonly maxPaths: number;
}

/** Collects paths and delivers one batch per window. */
export class BatchCoalescer {
  readonly #deliver: (batch: WatchBatch) => void;
  readonly #timers: TimerSource;
  readonly #opts: CoalesceOptions;
  readonly #logger: Logger;
  #paths = new Set<string>();
  #overflow = false;
  #timer: Release | undefined;
  #disposed = false;

  constructor(
    deliver: (batch: WatchBatch) => void,
    timers: TimerSource,
    opts: CoalesceOptions,
    logger: Logger,
  ) {
    this.#deliver = deliver;
    this.#timers = timers;
    this.#opts = opts;
    this.#logger = logger;
  }

  /** Adds one changed path. */
  add(path: string): void {
    if (this.#disposed) return;
    if (!this.#overflow) {
      this.#paths.add(path);
      if (this.#paths.size > this.#opts.maxPaths) this.markOverflow();
    }
    this.#schedule();
  }

  /** Flags the current batch as overflowed (events were lost or too many to keep). */
  markOverflow(): void {
    if (this.#disposed) return;
    this.#overflow = true;
    this.#paths = new Set();
    this.#schedule();
  }

  /** Delivers the pending batch now, if any. */
  flush(): void {
    this.#timer?.release();
    this.#timer = undefined;
    if (this.#disposed || (!this.#overflow && this.#paths.size === 0)) return;
    const batch: WatchBatch = Object.freeze({
      paths: Object.freeze([...this.#paths]),
      overflow: this.#overflow,
    });
    this.#paths = new Set();
    this.#overflow = false;
    try {
      this.#deliver(batch);
    } catch (e: unknown) {
      // Watch callbacks must not throw (FileWatcherPort); a consumer defect is recorded and the
      // watcher keeps running instead of dying inside an fs event handler.
      this.#logger.error('watch callback threw', { error: e });
    }
  }

  /** Stops delivery and drops anything pending; idempotent. */
  dispose(): void {
    this.#disposed = true;
    this.#timer?.release();
    this.#timer = undefined;
    this.#paths = new Set();
  }

  #schedule(): void {
    if (this.#timer !== undefined) return;
    this.#timer = this.#timers.setTimeout(() => {
      this.#timer = undefined;
      this.flush();
    }, this.#opts.windowMs);
  }
}
