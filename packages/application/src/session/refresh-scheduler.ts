/**
 * Turns watcher notifications and lock events into generation bumps, cache invalidation and
 * `repo.changed` events (architecture.md §9.4).
 */
import { changeAreas, type ChangeArea, type RefName } from '@git-averse/domain';
import { linkSignals, ok, type AsyncResult, type Logger, type Release } from '@git-averse/kernel';
import type { ClockPort, FileSystemPort } from '@git-averse/ports';

import {
  baseFiles,
  fingerprintPaths,
  indexPath,
  isKnown,
  readHeadTarget,
  remember,
} from './internal/fingerprint.js';
import { pathKey } from './internal/paths.js';
import type { PathClassification } from './path-classifier.js';
import { sessionCacheAreas } from './session-caches.js';
import type { RefreshCause, RepoEventMap, SessionCore } from './session-types.js';

/** Collaborators of {@link RefreshScheduler}. */
export interface RefreshSchedulerDeps {
  readonly clock: ClockPort;
  readonly fs: FileSystemPort;
  readonly logger: Logger;
}

/** Tuning of {@link RefreshScheduler}. */
export interface RefreshSchedulerOptions {
  /** Lower bound of the adaptive debounce (architecture: 150 ms). */
  readonly minWaitMs: number;
  /** Upper bound of the adaptive debounce, and the longest a pending change waits (2000 ms). */
  readonly maxWaitMs: number;
  /**
   * Untracked entries above which status degrades to `untracked: 'no'` and `repo.degraded` is
   * emitted (default 20 000).
   */
  readonly untrackedThreshold?: number;
  /** Untracked mode used until degraded (default `'all'`). */
  readonly untrackedMode?: 'all' | 'normal';
  /**
   * Quiet time after which `git update-index --refresh` runs once (default 30 000 ms; 0
   * disables). Needs `engine.refUpdate`.
   */
  readonly idleRefreshIndexMs?: number;
  /** Reload status into the cache after a status-relevant change (default true). */
  readonly prefetchStatus?: boolean;
}

/** Counters and state of a {@link RefreshScheduler}. */
export interface RefreshStats {
  /** `repo.changed` events emitted. */
  readonly refreshes: number;
  /** Duration of the last refresh including its status reload, in milliseconds. */
  readonly lastRefreshMs: number;
  /** The current debounce: clamp(2 × lastRefreshMs, minWaitMs, maxWaitMs). */
  readonly nextWaitMs: number;
  /** Refreshes skipped (fully or partly) because their files' state was already known. */
  readonly dedupedEchoes: number;
  /** Notifications buffered because a write was in progress. */
  readonly bufferedDuringWrite: number;
  /** Background reads that failed (`refresh.failed`). */
  readonly failures: number;
  /** Areas waiting for the debounce. */
  readonly pending: readonly ChangeArea[];
  /** Areas held back while the session is not visible. */
  readonly paused: readonly ChangeArea[];
  readonly writing: boolean;
  readonly untrackedMode: 'all' | 'normal' | 'no';
}

/**
 * One change reported to {@link RefreshScheduler.notify}. `path` (the native path the watcher
 * reported) makes the change eligible for echo detection; changes without one (overflow,
 * resumed areas) always refresh.
 */
export interface RefreshChange extends PathClassification {
  readonly path?: string;
}

/** A pending area: last sequence number and the paths that changed (null: not dedupable). */
interface PendingArea {
  seq: number;
  paths: Set<string> | null;
}

/**
 * Changed paths kept per pending area for echo detection. A wider change (a fetch creating
 * thousands of refs) is never the echo of our own write, so it is refreshed without
 * fingerprinting every file.
 */
export const maxEchoPathsPerArea = 256;

/** Areas whose change also means another area changed. */
const implied: Partial<Record<ChangeArea, readonly ChangeArea[]>> = {
  // `refs/stash` is a ref; ref listings include it.
  stash: ['refs'],
};

const statusAreas: ReadonlySet<ChangeArea> = new Set(sessionCacheAreas.status);

/**
 * Debounced, write-aware refresh of one session.
 *
 * - `notify` collects changes and refreshes on the trailing edge after
 *   `clamp(2 × lastRefreshMs, minWaitMs, maxWaitMs)`, never later than `maxWaitMs` after the
 *   first pending change.
 * - Between the lock's `writeStart` and `writeEnd`, notifications are buffered and coalesced,
 *   never dropped. On `writeEnd`, the write's `touches` plus the buffered areas are refreshed at
 *   once, except areas a `forceRefresh` already covered during the write.
 * - A git-dir change whose files are in a state already refreshed (the fingerprint taken when
 *   their area was last refreshed, or by `recordFingerprint`) is an echo and refreshes nothing.
 *   Working-tree changes are always refreshed.
 * - While the session is not visible, working-tree changes are held back and refreshed when it
 *   becomes visible again.
 * - After a status-relevant refresh, status is reloaded into `caches.status` (compare-and-set)
 *   through `lock.worktreeRead`; above `untrackedThreshold` untracked entries the untracked mode
 *   degrades to `'no'` with `repo.degraded`. Failures emit `refresh.failed`.
 * - After `idleRefreshIndexMs` without refreshes, `update-index --refresh` runs once under the
 *   write lock (stat data only; its echo is recognised by fingerprint).
 */
export class RefreshScheduler {
  readonly #session: SessionCore;
  readonly #deps: RefreshSchedulerDeps;
  readonly #min: number;
  readonly #max: number;
  readonly #untrackedThreshold: number;
  readonly #idleMs: number;
  readonly #prefetchStatus: boolean;
  readonly #logger: Logger;

  #started = false;
  #stop = new AbortController();
  #subscriptions: Release[] = [];

  #seq = 0;
  readonly #pending = new Map<ChangeArea, PendingArea>();
  #firstPendingAt: number | undefined;
  #timer: Release | undefined;

  #writing = 0;
  readonly #buffered = new Map<ChangeArea, PendingArea>();
  /** Sequence number at which a forced refresh of an area started during the current write. */
  readonly #forcedDuringWrite = new Map<ChangeArea, number>();

  readonly #paused = new Set<ChangeArea>();
  #chain: Promise<void> = Promise.resolve();
  #headTarget: RefName | null | undefined;
  readonly #remembered = new Map<string, string>();

  #prefetch: AbortController | undefined;
  #idleTimer: Release | undefined;
  #idleWrite = false;
  #untrackedMode: 'all' | 'normal' | 'no';

  #refreshes = 0;
  #lastRefreshMs = 0;
  #deduped = 0;
  #bufferedCount = 0;
  #failures = 0;

  constructor(session: SessionCore, deps: RefreshSchedulerDeps, opts: RefreshSchedulerOptions) {
    this.#session = session;
    this.#deps = deps;
    this.#min = Math.max(0, opts.minWaitMs);
    this.#max = Math.max(this.#min, opts.maxWaitMs);
    this.#untrackedThreshold = opts.untrackedThreshold ?? 20_000;
    this.#untrackedMode = opts.untrackedMode ?? 'all';
    this.#idleMs = opts.idleRefreshIndexMs ?? 30_000;
    this.#prefetchStatus = opts.prefetchStatus ?? true;
    this.#logger = deps.logger.child({ component: 'RefreshScheduler' });
  }

  /** Untracked-files mode status reads should use (the cached status was read with it). */
  get untrackedMode(): 'all' | 'normal' | 'no' {
    return this.#untrackedMode;
  }

  get stats(): RefreshStats {
    return {
      refreshes: this.#refreshes,
      lastRefreshMs: this.#lastRefreshMs,
      nextWaitMs: this.#wait(),
      dedupedEchoes: this.#deduped,
      bufferedDuringWrite: this.#bufferedCount,
      failures: this.#failures,
      pending: ordered(this.#pending.keys()),
      paused: ordered(this.#paused),
      writing: this.#writing > 0,
      untrackedMode: this.#untrackedMode,
    };
  }

  /**
   * Subscribes to the lock and visibility, reads where HEAD points and records the initial
   * fingerprint. Idempotent; a stopped scheduler can be started again.
   */
  async start(): AsyncResult<void> {
    if (this.#started) return ok(undefined);
    this.#started = true;
    this.#stop = new AbortController();
    const { lock, events } = this.#session;
    this.#subscriptions = [
      lock.events.on('writeStart', () => {
        this.#onWriteStart();
      }),
      lock.events.on('writeEnd', (e) => {
        this.#onWriteEnd(e.touches);
      }),
      events.on('repo.visibilityChanged', (e) => {
        if (e.visibility === 'visible') this.#resume();
      }),
    ];
    this.#headTarget = await readHeadTarget(this.#deps.fs, this.#session.info, {
      signal: this.#stop.signal,
    });
    await this.recordFingerprint();
    this.#armIdle();
    return ok(undefined);
  }

  /** Stops timers, subscriptions and any status reload; pending changes are dropped. */
  stop(): void {
    if (!this.#started) return;
    this.#started = false;
    this.#stop.abort();
    for (const s of this.#subscriptions.splice(0)) s.release();
    this.#clearPending();
    this.#idleTimer?.release();
    this.#idleTimer = undefined;
    this.#buffered.clear();
    this.#forcedDuringWrite.clear();
    this.#paused.clear();
    this.#writing = 0;
  }

  /**
   * Reports changed areas (from the watcher hub). Buffered during writes, debounced otherwise.
   * Ignored while stopped.
   */
  notify(changes: readonly RefreshChange[]): void {
    if (!this.#started || changes.length === 0) return;
    const writing = this.#writing > 0;
    const target = writing ? this.#buffered : this.#pending;
    for (const c of changes) {
      for (const area of this.#expand(c)) this.#add(target, area, c.path);
    }
    if (writing) {
      this.#bufferedCount += changes.length;
      return;
    }
    this.#schedule();
  }

  /**
   * Refreshes `areas` now, without debounce or echo check, together with any pending areas.
   * Resolves when generations were bumped and `repo.changed` emitted (the status reload
   * continues in the background). Safe to await inside `lock.write`.
   */
  forceRefresh(areas: readonly ChangeArea[], cause: RefreshCause): Promise<void> {
    if (!this.#started) return Promise.resolve();
    const forced = new Set(areas);
    let checked = new Map<ChangeArea, PendingArea>();
    if (this.#writing > 0) {
      for (const a of forced) this.#forcedDuringWrite.set(a, this.#seq);
    } else {
      checked = new Map(this.#pending);
      this.#clearPending();
    }
    return this.#enqueue(() => this.#refresh([...forced], checked, cause));
  }

  /**
   * Remembers the current state of HEAD, the index, packed-refs, the reftable list and the
   * branch HEAD points at, so the late watcher echo of a change already refreshed is a no-op.
   * Files of areas with a pending or buffered change are skipped: their change is not refreshed
   * yet and must not be mistaken for an echo.
   */
  async recordFingerprint(): Promise<void> {
    const unsettled = new Set<ChangeArea>([...this.#pending.keys(), ...this.#buffered.keys()]);
    const files = baseFiles(this.#session.info, this.#headTarget, []).filter((f) =>
      f.areas.every((a) => !unsettled.has(a)),
    );
    const fp = await fingerprintPaths(
      this.#deps.fs,
      files.map((f) => f.path),
      { signal: this.#stop.signal },
    );
    if (fp !== undefined) remember(this.#remembered, fp);
  }

  // --- scheduling ---------------------------------------------------------------------------

  #wait(): number {
    return Math.min(this.#max, Math.max(this.#min, 2 * this.#lastRefreshMs));
  }

  #add(target: Map<ChangeArea, PendingArea>, area: ChangeArea, path: string | undefined): void {
    const seq = ++this.#seq;
    const dedupable = path !== undefined && area !== 'worktree';
    const entry = target.get(area);
    if (entry === undefined) {
      target.set(area, { seq, paths: dedupable ? new Set([path]) : null });
      return;
    }
    entry.seq = seq;
    if (!dedupable || entry.paths === null) {
      entry.paths = null;
      return;
    }
    entry.paths.add(path);
    if (entry.paths.size > maxEchoPathsPerArea) entry.paths = null;
  }

  #schedule(): void {
    const now = this.#deps.clock.monotonic();
    this.#firstPendingAt ??= now;
    const due = Math.min(now + this.#wait(), this.#firstPendingAt + this.#max);
    this.#timer?.release();
    this.#timer = this.#deps.clock.setTimeout(
      () => {
        this.#timer = undefined;
        this.#fire();
      },
      Math.max(0, due - now),
    );
  }

  #fire(): void {
    if (this.#pending.size === 0) return;
    const checked = new Map(this.#pending);
    this.#clearPending();
    void this.#enqueue(() => this.#refresh([], checked, 'watcher'));
  }

  #clearPending(): void {
    this.#pending.clear();
    this.#firstPendingAt = undefined;
    this.#timer?.release();
    this.#timer = undefined;
  }

  /** Refreshes run one at a time, in order. */
  #enqueue(job: () => Promise<void>): Promise<void> {
    const next = this.#chain.then(job).catch((e: unknown) => {
      this.#logger.error('refresh failed unexpectedly', { error: e });
    });
    this.#chain = next;
    return next;
  }

  #onWriteStart(): void {
    this.#writing++;
    if (this.#writing > 1) return;
    // A debounced refresh waiting now would run during the write: fold it into the buffer.
    for (const [area, entry] of this.#pending) this.#buffered.set(area, entry);
    this.#clearPending();
    this.#forcedDuringWrite.clear();
    this.#idleTimer?.release();
    this.#idleTimer = undefined;
  }

  #onWriteEnd(touches: readonly ChangeArea[]): void {
    if (this.#writing === 0) return;
    this.#writing--;
    if (this.#writing > 0) return;
    const forcedAt = new Map(this.#forcedDuringWrite);
    this.#forcedDuringWrite.clear();
    const forced = touches.filter((a) => !forcedAt.has(a));
    const checked = new Map<ChangeArea, PendingArea>();
    for (const [area, entry] of this.#buffered) {
      const at = forcedAt.get(area);
      // A forced refresh that started after the change already covered it.
      if (at === undefined || at < entry.seq) checked.set(area, entry);
    }
    this.#buffered.clear();
    if (forced.length === 0 && checked.size === 0) {
      // The idle refresh's own write is not activity that should schedule another one.
      if (!this.#idleWrite) this.#armIdle();
      return;
    }
    const cause: RefreshCause = forced.length > 0 ? 'command' : 'watcher';
    void this.#enqueue(() => this.#refresh(forced, checked, cause));
  }

  #resume(): void {
    if (!this.#started || this.#paused.size === 0) return;
    const areas = [...this.#paused];
    this.#paused.clear();
    this.notify(areas.map((area) => ({ area })));
  }

  /** The change's area plus implied areas, and HEAD when the branch it points at moved. */
  #expand(c: RefreshChange): readonly ChangeArea[] {
    const out = new Set<ChangeArea>([c.area, ...(implied[c.area] ?? [])]);
    if (c.area === 'refs' || c.area === 'stash') {
      const head = this.#headTarget;
      if (c.ref !== undefined) {
        // Unknown HEAD: any branch may be the current one.
        if (c.ref === head || (head === undefined && c.ref.startsWith('refs/heads/'))) {
          out.add('head');
        }
      } else if (c.area === 'refs' && head !== null) {
        // packed-refs, reftable or another worktree: the current branch may be among them.
        out.add('head');
      }
    }
    return [...out];
  }

  // --- refresh ------------------------------------------------------------------------------

  /**
   * Refreshes `forced` areas unconditionally and `checked` areas unless every changed file of
   * the area is in a state already refreshed.
   */
  async #refresh(
    forced: readonly ChangeArea[],
    checked: ReadonlyMap<ChangeArea, PendingArea>,
    cause: RefreshCause,
  ): Promise<void> {
    if (this.#stopped()) return;
    const start = this.#deps.clock.monotonic();
    const signal = this.#stop.signal;
    const areas = new Set<ChangeArea>([...forced, ...checked.keys()]);
    if (this.#session.visibility !== 'visible' && areas.has('worktree')) {
      areas.delete('worktree');
      this.#paused.add('worktree');
    }

    // Echo detection over the files that changed.
    const changedPaths = new Map<ChangeArea, readonly string[]>();
    for (const [area, entry] of checked) {
      if (entry.paths !== null && !forced.includes(area)) changedPaths.set(area, [...entry.paths]);
    }
    const allChanged = [...changedPaths.values()].flat();
    const changedFp =
      allChanged.length === 0
        ? new Map<string, string>()
        : await fingerprintPaths(this.#deps.fs, allChanged, { signal });
    if (this.#stopped()) return;
    if (changedFp !== undefined && changedPaths.size > 0) {
      let skipped = false;
      for (const [area, paths] of changedPaths) {
        const known = paths.every((p) => {
          const key = pathKey(p);
          return this.#remembered.get(key) === changedFp.get(key);
        });
        if (known) {
          areas.delete(area);
          skipped = true;
        }
      }
      if (skipped) this.#deduped++;
    }
    if (this.#stopped()) return;
    if (areas.size === 0) {
      this.#armIdle();
      return;
    }

    if (areas.has('head') || areas.has('refs')) {
      this.#headTarget = await readHeadTarget(this.#deps.fs, this.#session.info, { signal });
      if (this.#stopped()) return;
    }
    // Remember the state being refreshed (taken before the bump: a later change produces a
    // new notification with a different fingerprint).
    const refreshed = new Set(areas);
    const files = baseFiles(this.#session.info, this.#headTarget, []).filter((f) =>
      f.areas.some((a) => refreshed.has(a)),
    );
    const baseFp = await fingerprintPaths(
      this.#deps.fs,
      files.map((f) => f.path),
      { signal },
    );
    if (this.#stopped()) return;
    if (baseFp !== undefined) remember(this.#remembered, baseFp);
    if (changedFp !== undefined) {
      const refreshedPaths = new Map<string, string>();
      for (const [area, paths] of changedPaths) {
        if (!refreshed.has(area)) continue;
        for (const p of paths) {
          const key = pathKey(p);
          const value = changedFp.get(key);
          if (value !== undefined) refreshedPaths.set(key, value);
        }
      }
      remember(this.#remembered, refreshedPaths);
    }

    const list = ordered(areas);
    const generations = this.#session.generations.bump(list);
    this.#session.caches.invalidate(list);
    this.#refreshes++;
    this.#lastRefreshMs = this.#deps.clock.monotonic() - start;
    this.#emit('repo.changed', { areas: list, generations, cause });
    if (this.#prefetchStatus && list.some((a) => statusAreas.has(a))) this.#reloadStatus(start);
    this.#armIdle();
  }

  /** Reloads status into the cache in the background; a newer reload supersedes it. */
  #reloadStatus(refreshStart: number): void {
    const { info, engine, lock, caches } = this.#session;
    if (info.isBare || this.#session.visibility !== 'visible') return;
    this.#prefetch?.abort();
    const controller = new AbortController();
    this.#prefetch = controller;
    const linked = linkSignals(controller.signal, this.#stop.signal);
    const signal = linked.signal;
    const mode = this.#untrackedMode;
    const run = async (): Promise<void> => {
      const r = await caches.load('status', () =>
        lock.worktreeRead(
          (s) =>
            engine.status.status(info, { untracked: mode }, { signal: s, priority: 'visible' }),
          { signal, priority: 'visible' },
        ),
      );
      if (this.#prefetch === controller) this.#prefetch = undefined;
      if (!r.ok) {
        if (r.error.code !== 'Cancelled' && !signal.aborted) {
          this.#failures++;
          this.#emit('refresh.failed', { error: r.error });
        }
        return;
      }
      if (signal.aborted) return;
      this.#lastRefreshMs = this.#deps.clock.monotonic() - refreshStart;
      if (mode === 'no') return;
      let untracked = 0;
      for (const e of r.value.entries) if (e.index === '?') untracked++;
      if (untracked > this.#untrackedThreshold) {
        this.#untrackedMode = 'no';
        this.#logger.warn('untracked files above threshold; status degraded', {
          untracked,
          threshold: this.#untrackedThreshold,
        });
        this.#emit('repo.degraded', { reason: 'untrackedFilesOverThreshold' });
      }
    };
    void run()
      .catch((e: unknown) => {
        this.#logger.error('status reload threw', { error: e });
      })
      .finally(() => {
        linked.release();
      });
  }

  /** Arms the one-shot idle `update-index --refresh`. */
  #armIdle(): void {
    this.#idleTimer?.release();
    this.#idleTimer = undefined;
    const port = this.#session.engine.refUpdate;
    if (!this.#started || this.#idleMs <= 0 || port === undefined || this.#session.info.isBare) {
      return;
    }
    this.#idleTimer = this.#deps.clock.setTimeout(() => {
      this.#idleTimer = undefined;
      if (this.#session.visibility !== 'visible' || this.#writing > 0 || this.#pending.size > 0) {
        return;
      }
      const { info, lock } = this.#session;
      const signal = this.#stop.signal;
      this.#idleWrite = true;
      void lock
        .write(
          async (s) => {
            // Only a restat of an index we already refreshed may be remembered; otherwise an
            // external change racing with it would be mistaken for our echo.
            const index = indexPath(info);
            const before = await fingerprintPaths(this.#deps.fs, [index], { signal: s });
            const known = before !== undefined && isKnown(before, this.#remembered);
            const r = await port.updateIndexRefresh(info, { signal: s, priority: 'background' });
            if (r.ok && known) {
              const after = await fingerprintPaths(this.#deps.fs, [index], { signal: s });
              if (after !== undefined) remember(this.#remembered, after);
            }
            return r;
          },
          { touches: [], signal, priority: 'background' },
        )
        .then(
          (r) => {
            if (!r.ok && r.error.code !== 'Cancelled') {
              this.#logger.debug('idle update-index --refresh failed', { code: r.error.code });
            }
          },
          (e: unknown) => {
            this.#logger.error('idle update-index --refresh threw', { error: e });
          },
        )
        .finally(() => {
          this.#idleWrite = false;
        });
    }, this.#idleMs);
  }

  /** Read through a call so the check is not narrowed away across `await`. */
  #stopped(): boolean {
    return !this.#started;
  }

  #emit<K extends keyof RepoEventMap>(k: K, event: RepoEventMap[K]): void {
    try {
      this.#session.events.emit(k, event);
    } catch (e: unknown) {
      // Listener exceptions are defects; the scheduler must keep running.
      this.#logger.error('repo event listener threw', { event: k, error: e });
    }
  }
}

function ordered(areas: Iterable<ChangeArea>): readonly ChangeArea[] {
  const set = new Set(areas);
  return changeAreas.filter((a) => set.has(a));
}
