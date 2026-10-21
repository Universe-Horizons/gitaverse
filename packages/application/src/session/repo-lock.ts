/**
 * Reader-writer lock with writer priority and three read classes (architecture.md §9.1).
 */
import type { ChangeArea } from '@git-averse/domain';
import {
  AppError,
  EventBus,
  abortReason,
  err,
  linkSignals,
  onAbort,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Metrics,
  type Release,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';

/** Options of {@link RepoLock.write}: the areas the write may change are mandatory. */
export interface RepoWriteOptions extends CallOptions {
  /** Areas the write may change; refreshed when the write ends (`writeEnd`). */
  readonly touches: readonly ChangeArea[];
}

/** Observable state of a {@link RepoLock}. */
export interface RepoLockState {
  /** Active snapshot and worktree readers. */
  readonly readers: number;
  /** Whether a writer holds the lock. */
  readonly writer: boolean;
  /** Callers waiting for the lock (readers and writers). */
  readonly queued: number;
}

/** Events of {@link RepoLock.events}; `writeEnd` follows every `writeStart`, also on failure. */
export interface RepoLockEvents {
  writeStart: { readonly touches: readonly ChangeArea[] };
  writeEnd: { readonly touches: readonly ChangeArea[] };
}

/**
 * The per-session lock. Our own writes are serialised; external git processes are outside it,
 * so writers re-check preconditions inside the lock.
 *
 * - **Snapshot read**: holds the lock only while `resolve` turns refs/HEAD into object ids; the
 *   caller streams immutable objects afterwards, outside the lock. A writer never waits for a
 *   snapshot read.
 * - **Worktree read** (status, worktree diffs): preempted when a writer arrives: its signal
 *   aborts, and once it settled it is re-run after the write; the caller sees only the re-run.
 * - **Write**: exclusive and FIFO, with priority over readers that arrive later. Emits
 *   `writeStart` once granted and `writeEnd` before releasing, also when `fn` fails or throws.
 *
 * Every method returns `Err(Cancelled | Timeout)` when `o.signal` aborts or `o.timeoutMs`
 * elapses while queued; once running, the signal handed to `fn` aborts and `fn`'s result is
 * returned. A rejection of `fn` (a defect) releases the lock and propagates.
 */
export interface RepoLock {
  snapshotRead<T>(
    resolve: (signal: AbortSignal) => AsyncResult<T>,
    o?: CallOptions,
  ): AsyncResult<T>;
  worktreeRead<T>(fn: (signal: AbortSignal) => AsyncResult<T>, o?: CallOptions): AsyncResult<T>;
  write<T>(fn: (signal: AbortSignal) => AsyncResult<T>, o: RepoWriteOptions): AsyncResult<T>;
  readonly state: RepoLockState;
  readonly events: EventBus<RepoLockEvents>;
}

/** Collaborators of {@link SessionRepoLock}. */
export interface RepoLockDeps {
  readonly clock: TimerSource & { monotonic(): number };
  readonly metrics: Metrics;
  readonly logger: Logger;
}

type LockClass = 'snapshot' | 'worktree' | 'write';

interface Waiter {
  readonly kind: LockClass;
  grant(): void;
}

/** Name of the lock-hold histogram (milliseconds, tag `class`). */
export const lockHoldMetric = 'session.lock.hold_ms';
/** Name of the counter of preempted worktree reads. */
export const lockPreemptedMetric = 'session.lock.preempted';

/** The {@link RepoLock} implementation; constructed by the registry (internal). */
export class SessionRepoLock implements RepoLock {
  readonly events = new EventBus<RepoLockEvents>();
  readonly #deps: RepoLockDeps;
  readonly #writers: Waiter[] = [];
  readonly #readers: Waiter[] = [];
  /** Preemption controllers of active worktree reads. */
  readonly #worktree = new Set<AbortController>();
  #snapshotReaders = 0;
  #writer = false;

  constructor(deps: RepoLockDeps) {
    this.#deps = deps;
  }

  get state(): RepoLockState {
    return {
      readers: this.#snapshotReaders + this.#worktree.size,
      writer: this.#writer,
      queued: this.#writers.length + this.#readers.length,
    };
  }

  async snapshotRead<T>(
    resolve: (signal: AbortSignal) => AsyncResult<T>,
    o?: CallOptions,
  ): AsyncResult<T> {
    return this.#withDeadline(o, async (signal) => {
      const granted = await this.#acquire('snapshot', signal);
      if (!granted.ok) return granted;
      this.#snapshotReaders++;
      const start = this.#deps.clock.monotonic();
      try {
        return await resolve(signal);
      } finally {
        this.#snapshotReaders--;
        this.#observeHold('snapshot', start);
        this.#pump();
      }
    });
  }

  async worktreeRead<T>(
    fn: (signal: AbortSignal) => AsyncResult<T>,
    o?: CallOptions,
  ): AsyncResult<T> {
    return this.#withDeadline(o, async (signal) => {
      for (;;) {
        const granted = await this.#acquire('worktree', signal);
        if (!granted.ok) return granted;
        const attempt = new AbortController();
        this.#worktree.add(attempt);
        const linked = linkSignals(signal, attempt.signal);
        const start = this.#deps.clock.monotonic();
        let result: Result<T>;
        try {
          result = await fn(linked.signal);
        } finally {
          linked.release();
          this.#worktree.delete(attempt);
          this.#observeHold('worktree', start);
          this.#pump();
        }
        if (attempt.signal.aborted && !signal.aborted) {
          // Preempted by a writer: the result may be torn, so run again after the write.
          this.#deps.metrics.counter(lockPreemptedMetric).inc();
          continue;
        }
        return result;
      }
    });
  }

  async write<T>(fn: (signal: AbortSignal) => AsyncResult<T>, o: RepoWriteOptions): AsyncResult<T> {
    const touches = o.touches.slice();
    return this.#withDeadline(o, async (signal) => {
      const granted = await this.#acquire('write', signal);
      if (!granted.ok) return granted;
      const start = this.#deps.clock.monotonic();
      try {
        this.#emit('writeStart', { touches });
        return await fn(signal);
      } finally {
        this.#emit('writeEnd', { touches });
        this.#writer = false;
        this.#observeHold('write', start);
        this.#pump();
      }
    });
  }

  /** Runs `body` with `o.signal` linked to an optional `o.timeoutMs` deadline. */
  async #withDeadline<T>(
    o: CallOptions | undefined,
    body: (signal: AbortSignal) => AsyncResult<T>,
  ): AsyncResult<T> {
    const deadline =
      o?.timeoutMs === undefined ? undefined : timeoutSignal(this.#deps.clock, o.timeoutMs);
    const linked = linkSignals(o?.signal, deadline?.signal);
    try {
      return await body(linked.signal);
    } finally {
      linked.release();
      deadline?.release();
    }
  }

  /** Waits for the lock; `Err` (and no grant) when `signal` aborts first. */
  #acquire(kind: LockClass, signal: AbortSignal): AsyncResult<undefined> {
    if (signal.aborted) return Promise.resolve(err(abortReason(signal)));
    return new Promise<Result<undefined>>((resolvePromise) => {
      const handle: { abort?: Release } = {};
      const waiter: Waiter = {
        kind,
        grant: () => {
          handle.abort?.release();
          if (kind === 'write') this.#writer = true;
          resolvePromise({ ok: true, value: undefined });
        },
      };
      const queue = kind === 'write' ? this.#writers : this.#readers;
      queue.push(waiter);
      handle.abort = onAbort(signal, () => {
        const i = queue.indexOf(waiter);
        if (i < 0) return;
        queue.splice(i, 1);
        resolvePromise(err(abortReason(signal)));
        // A cancelled writer may have been the only thing holding readers back.
        this.#pump();
      });
      if (kind === 'write') this.#preemptWorktreeReads();
      this.#pump();
    });
  }

  #preemptWorktreeReads(): void {
    const reason = AppError.create({
      code: 'Stale',
      message: {
        key: 'session.lock.preempted',
        fallback: 'A working-tree read was preempted by a write and will be re-run.',
      },
    });
    for (const attempt of this.#worktree) {
      if (!attempt.signal.aborted) attempt.abort(reason);
    }
  }

  /** Grants whatever the current state allows (writer priority, FIFO within a class). */
  #pump(): void {
    if (this.#writer) return;
    const writer = this.#writers[0];
    if (writer !== undefined) {
      // Preempted worktree reads must settle first; snapshot reads never hold a writer back.
      if (this.#worktree.size > 0) return;
      this.#writers.shift();
      writer.grant();
      return;
    }
    for (const reader of this.#readers.splice(0)) reader.grant();
  }

  #observeHold(kind: LockClass, start: number): void {
    this.#deps.metrics
      .histogram(lockHoldMetric, { class: kind })
      .observe(this.#deps.clock.monotonic() - start);
  }

  #emit<K extends keyof RepoLockEvents>(k: K, event: RepoLockEvents[K]): void {
    try {
      this.events.emit(k, event);
    } catch (e: unknown) {
      // A throwing listener is a defect; the lock must stay consistent regardless.
      this.#deps.logger.error('repo lock listener threw', { event: k, error: e });
    }
  }
}
