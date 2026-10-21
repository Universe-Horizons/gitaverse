/**
 * `AutoFetchScheduler` (F-074): background fetch of every remote on a per-repository interval
 * (0–60 minutes, 0 = off), with exponential backoff after failures, pauses (offline, user,
 * host-defined reasons) and deferral while a repository write is running.
 *
 * Auto-fetches run with `priority: 'background'` (the process scheduler serves interactive work
 * first), outside the repository write lock (so they never block reads such as diffs) and are
 * not journaled (`record: false`), so they do not fill the undo history.
 */
import { AppError, EventBus, ok, type Logger, type Release, type Result } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

import { remoteFail } from './internal/support.js';
import type { FetchService } from './services.js';

/** Events of {@link AutoFetchScheduler.events}. */
export interface AutoFetchEvents {
  'autoFetch.started': { readonly repoId: string };
  'autoFetch.finished': { readonly repoId: string; readonly updates: number };
  'autoFetch.failed': {
    readonly repoId: string;
    readonly error: AppError;
    /** Delay before the next attempt (backoff). */
    readonly retryInMs: number;
  };
}

/** Dependencies of {@link AutoFetchScheduler}. */
export interface AutoFetchSchedulerDeps {
  readonly fetch: Pick<FetchService, 'fetch'>;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Longest delay after repeated failures (default 60 minutes). */
  readonly maxBackoffMs?: number;
}

/** Configuration of one repository. */
export interface AutoFetchConfig {
  /** Minutes between fetches, 0..60; 0 turns auto-fetch off. */
  readonly intervalMin: number;
  /** Fetch now instead of after the first interval. */
  readonly immediate?: boolean;
}

/** Scheduler state of one repository (diagnostics). */
export interface AutoFetchStatus {
  readonly intervalMin: number;
  readonly running: boolean;
  /** Waiting for a pause to end or a write to finish. */
  readonly due: boolean;
  readonly failures: number;
  /** Monotonic time of the next attempt, when one is scheduled. */
  readonly nextAt: number | null;
}

interface Entry {
  readonly session: RepositorySession;
  intervalMs: number;
  timer: Release | undefined;
  nextAt: number | null;
  running: AbortController | undefined;
  due: boolean;
  failures: number;
  readonly lockEvents: Release;
  removed: boolean;
}

const minuteMs = 60_000;
const maxIntervalMin = 60;
const defaultMaxBackoffMs = 60 * minuteMs;

/** Errors after which auto-fetch stops for the repository (it is gone or not a repository). */
const fatalCodes: ReadonlySet<string> = new Set(['NotARepository']);

/** Background fetch scheduling (F-074). */
export class AutoFetchScheduler {
  readonly events = new EventBus<AutoFetchEvents>();
  readonly #deps: AutoFetchSchedulerDeps;
  readonly #entries = new Map<string, Entry>();
  readonly #pauses = new Set<string>();
  #disposed = false;

  constructor(deps: AutoFetchSchedulerDeps) {
    this.#deps = deps;
  }

  /** Active pause reasons. */
  get pauses(): readonly string[] {
    return [...this.#pauses].sort();
  }

  /**
   * Sets the interval of `session` (replacing an earlier one; the next fetch is one interval
   * from now, or now with `immediate`). `intervalMin: 0` stops auto-fetch for it. The host
   * calls `unregister` when the repository closes (`repo.closed`).
   *
   * @returns Err with `InvalidArgument` for an interval outside 0..60 minutes.
   */
  configure(session: RepositorySession, config: AutoFetchConfig): Result<void> {
    const min = config.intervalMin;
    if (!Number.isFinite(min) || min < 0 || min > maxIntervalMin) {
      return remoteFail(
        'InvalidArgument',
        'autoFetch.invalidInterval',
        'The auto-fetch interval must be between 0 and 60 minutes.',
        { intervalMin: min },
      );
    }
    if (min === 0 || this.#disposed) {
      this.unregister(session);
      return ok(undefined);
    }
    let entry = this.#entries.get(session.id);
    if (entry === undefined) {
      const created: Entry = {
        session,
        intervalMs: Math.round(min * minuteMs),
        timer: undefined,
        nextAt: null,
        running: undefined,
        due: false,
        failures: 0,
        lockEvents: session.lock.events.on('writeEnd', () => {
          this.#maybeRunDue(created);
        }),
        removed: false,
      };
      entry = created;
      this.#entries.set(session.id, entry);
    } else {
      entry.intervalMs = Math.round(min * minuteMs);
      entry.failures = 0;
    }
    if (config.immediate === true) {
      this.#clearTimer(entry);
      this.#tick(entry);
    } else if (entry.running === undefined) {
      this.#schedule(entry, entry.intervalMs);
    }
    return ok(undefined);
  }

  /** Stops auto-fetch for `session` (a running fetch is cancelled). Idempotent. */
  unregister(session: Pick<RepositorySession, 'id'>): void {
    const entry = this.#entries.get(session.id);
    if (entry === undefined) return;
    entry.removed = true;
    this.#entries.delete(session.id);
    this.#clearTimer(entry);
    entry.lockEvents.release();
    entry.running?.abort(AppError.cancelled());
  }

  /**
   * Pauses every auto-fetch for `reason` (`offline`, `user`, `battery`, ...): running ones are
   * cancelled and repeat once every pause has ended.
   */
  pause(reason: string): void {
    this.#pauses.add(reason);
    for (const entry of this.#entries.values()) {
      if (entry.running !== undefined) {
        entry.due = true;
        entry.running.abort(AppError.cancelled());
      }
    }
  }

  /** Ends the pause `reason` (every pause when absent); due fetches run when none is left. */
  resume(reason?: string): void {
    if (reason === undefined) this.#pauses.clear();
    else this.#pauses.delete(reason);
    if (this.#pauses.size > 0) return;
    for (const entry of [...this.#entries.values()]) this.#maybeRunDue(entry);
  }

  /** State of `session`'s auto-fetch, or `undefined` when it is off. */
  status(session: Pick<RepositorySession, 'id'>): AutoFetchStatus | undefined {
    const e = this.#entries.get(session.id);
    if (e === undefined) return undefined;
    return {
      intervalMin: e.intervalMs / minuteMs,
      running: e.running !== undefined,
      due: e.due,
      failures: e.failures,
      nextAt: e.nextAt,
    };
  }

  /** Stops everything. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    for (const entry of [...this.#entries.values()]) this.unregister(entry.session);
    this.events.clear();
  }

  #clearTimer(entry: Entry): void {
    entry.timer?.release();
    entry.timer = undefined;
    entry.nextAt = null;
  }

  #schedule(entry: Entry, delayMs: number): void {
    this.#clearTimer(entry);
    if (entry.removed) return;
    entry.nextAt = this.#deps.clock.monotonic() + delayMs;
    entry.timer = this.#deps.clock.setTimeout(() => {
      entry.timer = undefined;
      entry.nextAt = null;
      this.#tick(entry);
    }, delayMs);
  }

  #maybeRunDue(entry: Entry): void {
    if (!entry.due || entry.removed || entry.running !== undefined) return;
    this.#tick(entry);
  }

  /** Runs now unless paused or a write is in progress (then marks the fetch due). */
  #tick(entry: Entry): void {
    if (entry.removed || entry.running !== undefined) return;
    if (this.#pauses.size > 0 || entry.session.lock.state.writer) {
      entry.due = true;
      return;
    }
    entry.due = false;
    void this.#run(entry);
  }

  async #run(entry: Entry): Promise<void> {
    const controller = new AbortController();
    entry.running = controller;
    const repoId = entry.session.id;
    this.#emit('autoFetch.started', { repoId });
    let result: Awaited<ReturnType<FetchService['fetch']>>;
    try {
      result = await this.#deps.fetch.fetch(
        entry.session,
        { remotes: 'all' },
        { record: false, priority: 'background', signal: controller.signal },
      );
    } catch (e: unknown) {
      // `fetch` returns values; a throw is a defect, reported and treated as a failure.
      this.#deps.logger.error('auto-fetch threw', { repoId, error: e });
      result = remoteFail('Internal', 'autoFetch.defect', 'Auto-fetch failed unexpectedly.');
    } finally {
      entry.running = undefined;
    }
    if (entry.removed) return;
    if (result.ok) {
      entry.failures = 0;
      this.#emit('autoFetch.finished', { repoId, updates: result.value.updates.length });
      this.#schedule(entry, entry.intervalMs);
      return;
    }
    if (result.error.code === 'Cancelled' && entry.due) {
      // Paused: runs on resume. A resume that came while this cancelled fetch was still
      // ending found it running and did nothing, so check again now.
      this.#maybeRunDue(entry);
      return;
    }
    if (fatalCodes.has(result.error.code)) {
      this.#deps.logger.warn('auto-fetch stopped', { repoId, code: result.error.code });
      this.#emit('autoFetch.failed', { repoId, error: result.error, retryInMs: -1 });
      this.unregister(entry.session);
      return;
    }
    entry.failures++;
    const max = this.#deps.maxBackoffMs ?? defaultMaxBackoffMs;
    const retryInMs = Math.min(
      entry.intervalMs * 2 ** entry.failures,
      Math.max(max, entry.intervalMs),
    );
    this.#deps.logger.debug('auto-fetch failed', { repoId, code: result.error.code, retryInMs });
    this.#emit('autoFetch.failed', { repoId, error: result.error, retryInMs });
    this.#schedule(entry, retryInMs);
  }

  #emit<K extends keyof AutoFetchEvents>(k: K, e: AutoFetchEvents[K]): void {
    try {
      this.events.emit(k, e);
    } catch (listenerError: unknown) {
      // A throwing listener is a defect of the listener; scheduling goes on.
      this.#deps.logger.error('auto-fetch listener threw', { event: k, error: listenerError });
    }
  }
}
