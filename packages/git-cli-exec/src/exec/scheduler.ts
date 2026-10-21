/**
 * `ProcessScheduler`: the global concurrency budget for git processes (architecture.md §9.2).
 */
import {
  AbortedError,
  abortReason,
  deferred,
  onAbort,
  type Deferred,
  type Metrics,
  type Priority,
  type Release,
  type TimerSource,
} from '@git-averse/kernel';
import type { EnvPort } from '@git-averse/ports';

/** Priority classes, highest first. */
export const priorities: readonly Priority[] = Object.freeze([
  'interactive',
  'visible',
  'background',
  'maintenance',
]);

const rank: Readonly<Record<Priority, number>> = {
  interactive: 0,
  visible: 1,
  background: 2,
  maintenance: 3,
};

/** Who asks for a slot. */
export interface SchedulerKey {
  readonly repoId?: string;
  readonly priority: Priority;
}

/** Point-in-time counters of a {@link ProcessScheduler}. */
export interface SchedulerStats {
  readonly running: number;
  readonly queued: number;
  readonly runningByPriority: Readonly<Record<Priority, number>>;
  readonly queuedByPriority: Readonly<Record<Priority, number>>;
  /** Slots handed out since construction. */
  readonly granted: number;
  /** Requests abandoned while queued (their signal aborted). */
  readonly cancelled: number;
  /** Grants that happened thanks to aging (served above their own class). */
  readonly promoted: number;
  /** Largest queue length observed. */
  readonly maxQueueDepth: number;
}

/** Options of {@link ProcessScheduler}. */
export interface ProcessSchedulerOptions {
  /** Total processes running at once (≥ 1). */
  readonly maxConcurrent: number;
  /** Slots only `interactive` requests may use (0 ≤ n < maxConcurrent). */
  readonly reservedInteractive: number;
  /** Processes running at once for one repository (≥ 1). */
  readonly perRepoMax: number;
  /** Time source for waiting times and aging (`ClockPort` in production). */
  readonly clock: Pick<TimerSource, 'now'>;
  readonly metrics: Metrics;
  /**
   * Additive: a queued non-interactive request is promoted one class per `agingMs` waited, up
   * to `visible` (it never takes reserved interactive slots). Default 2000.
   */
  readonly agingMs?: number;
  /**
   * Additive: per-class caps on running processes. Defaults: `visible` and `background` may use
   * every non-reserved slot, `maintenance` half of them (at least 1).
   */
  readonly classMax?: Partial<Readonly<Record<Priority, number>>>;
}

interface Waiter {
  readonly seq: number;
  readonly key: SchedulerKey;
  readonly enqueuedAt: number;
  readonly done: Deferred<Release>;
  abort?: Release;
}

function zero(): Record<Priority, number> {
  return { interactive: 0, visible: 0, background: 0, maintenance: 0 };
}

function positiveInt(name: string, v: number, min: number): number {
  if (!Number.isInteger(v) || v < min) throw new RangeError(`${name} must be an integer ≥ ${min}`);
  return v;
}

/**
 * Hands out process slots by priority class: `interactive > visible > background >
 * maintenance`, with reserved interactive slots, aging of waiting lower classes, per-repository
 * and per-class quotas, and preemption of *queued* (never running) work by higher classes.
 *
 * `acquire` resolves with a `Release` when a slot is granted; it rejects with an
 * `AbortedError` (carrying `Cancelled` or `Timeout`) when `signal` aborts while queued — the
 * request then never runs. Release is idempotent.
 */
export class ProcessScheduler {
  readonly #max: number;
  readonly #reserved: number;
  readonly #perRepo: number;
  readonly #agingMs: number;
  readonly #classMax: Readonly<Record<Priority, number>>;
  readonly #clock: Pick<TimerSource, 'now'>;
  readonly #metrics: Metrics;
  readonly #queue: Waiter[] = [];
  readonly #runningBy = zero();
  readonly #repoRunning = new Map<string, number>();
  #running = 0;
  #seq = 0;
  #granted = 0;
  #cancelled = 0;
  #promoted = 0;
  #maxDepth = 0;

  constructor(opts: ProcessSchedulerOptions) {
    this.#max = positiveInt('maxConcurrent', opts.maxConcurrent, 1);
    this.#reserved = positiveInt('reservedInteractive', opts.reservedInteractive, 0);
    if (this.#reserved >= this.#max) {
      throw new RangeError('reservedInteractive must be smaller than maxConcurrent');
    }
    this.#perRepo = positiveInt('perRepoMax', opts.perRepoMax, 1);
    const aging = opts.agingMs ?? 2000;
    if (!(aging > 0)) throw new RangeError('agingMs must be positive');
    this.#agingMs = aging;
    const shared = this.#max - this.#reserved;
    const cap = (p: Priority, dflt: number): number => {
      const v = opts.classMax?.[p];
      return v === undefined ? dflt : positiveInt(`classMax.${p}`, v, 1);
    };
    this.#classMax = {
      interactive: cap('interactive', this.#max),
      visible: cap('visible', shared),
      background: cap('background', shared),
      maintenance: cap('maintenance', Math.max(1, Math.floor(shared / 2))),
    };
    this.#clock = opts.clock;
    this.#metrics = opts.metrics;
  }

  /** Current counters (a fresh snapshot on every read). */
  get stats(): SchedulerStats {
    const queuedBy = zero();
    for (const w of this.#queue) queuedBy[w.key.priority]++;
    return Object.freeze({
      running: this.#running,
      queued: this.#queue.length,
      runningByPriority: Object.freeze({ ...this.#runningBy }),
      queuedByPriority: Object.freeze(queuedBy),
      granted: this.#granted,
      cancelled: this.#cancelled,
      promoted: this.#promoted,
      maxQueueDepth: this.#maxDepth,
    });
  }

  /**
   * Waits for a slot.
   *
   * @returns a promise of the slot's `Release`; rejects with `AbortedError` (never spawning)
   * when `signal` aborts first.
   */
  acquire(key: SchedulerKey, signal?: AbortSignal): Promise<Release> {
    if (signal?.aborted === true) {
      this.#cancelled++;
      this.#metrics.counter('git.scheduler.cancelled', { priority: key.priority }).inc();
      return Promise.reject(new AbortedError(abortReason(signal)));
    }
    const waiter: Waiter = {
      seq: this.#seq++,
      key,
      enqueuedAt: this.#clock.now(),
      done: deferred<Release>(),
    };
    this.#queue.push(waiter);
    this.#maxDepth = Math.max(this.#maxDepth, this.#queue.length);
    this.#metrics.histogram('git.scheduler.queue_depth').observe(this.#queue.length);
    if (signal !== undefined) {
      waiter.abort = onAbort(signal, () => {
        const i = this.#queue.indexOf(waiter);
        if (i < 0) return;
        this.#queue.splice(i, 1);
        this.#cancelled++;
        this.#metrics.counter('git.scheduler.cancelled', { priority: key.priority }).inc();
        waiter.done.reject(new AbortedError(abortReason(signal)));
        // A removed waiter may have blocked nothing, but quotas could let others through now.
        this.#pump();
      });
    }
    this.#pump();
    return waiter.done.promise;
  }

  #effectiveRank(w: Waiter, now: number): number {
    const base = rank[w.key.priority];
    if (base === 0) return 0;
    const steps = Math.floor(Math.max(0, now - w.enqueuedAt) / this.#agingMs);
    return Math.max(1, base - steps);
  }

  #canGrant(key: SchedulerKey): boolean {
    if (this.#running >= this.#max) return false;
    const p = key.priority;
    if (p !== 'interactive') {
      const nonInteractive = this.#running - this.#runningBy.interactive;
      if (nonInteractive >= this.#max - this.#reserved) return false;
    }
    if (this.#runningBy[p] >= this.#classMax[p]) return false;
    if (key.repoId !== undefined && (this.#repoRunning.get(key.repoId) ?? 0) >= this.#perRepo) {
      return false;
    }
    return true;
  }

  #pump(): void {
    while (this.#queue.length > 0 && this.#running < this.#max) {
      const now = this.#clock.now();
      const order = this.#queue
        .map((w) => ({ w, r: this.#effectiveRank(w, now) }))
        .sort((a, b) => a.r - b.r || a.w.seq - b.w.seq);
      const next = order.find((c) => this.#canGrant(c.w.key));
      if (next === undefined) return;
      this.#grant(next.w, next.r, now);
    }
  }

  #grant(w: Waiter, effectiveRank: number, now: number): void {
    this.#queue.splice(this.#queue.indexOf(w), 1);
    w.abort?.release();
    const { priority, repoId } = w.key;
    this.#running++;
    this.#runningBy[priority]++;
    if (repoId !== undefined)
      this.#repoRunning.set(repoId, (this.#repoRunning.get(repoId) ?? 0) + 1);
    this.#granted++;
    if (effectiveRank < rank[priority]) this.#promoted++;
    this.#metrics.histogram('git.scheduler.wait_ms', { priority }).observe(now - w.enqueuedAt);
    let released = false;
    w.done.resolve({
      release: () => {
        if (released) return;
        released = true;
        this.#running--;
        this.#runningBy[priority]--;
        if (repoId !== undefined) {
          const n = (this.#repoRunning.get(repoId) ?? 1) - 1;
          if (n <= 0) this.#repoRunning.delete(repoId);
          else this.#repoRunning.set(repoId, n);
        }
        this.#pump();
      },
    });
  }
}

/**
 * The default global budget: `clamp(cpus − 1, 2, 8)` on POSIX, `clamp(cpus / 2, 2, 4)` on
 * Windows, where process creation is markedly more expensive (architecture.md §9.2).
 */
export function defaultMaxConcurrent(env: EnvPort): number {
  const cpus = Math.max(1, Math.floor(env.cpuCount));
  const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));
  return env.platform === 'win32' ? clamp(Math.floor(cpus / 2), 2, 4) : clamp(cpus - 1, 2, 8);
}
