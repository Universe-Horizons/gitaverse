/**
 * One git-dir watcher per common dir, fanned out to every session of that repository
 * (architecture.md §9.5); one worktree watcher per session.
 */
import {
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
} from '@git-averse/kernel';
import type { FileWatcherPort, WatchBatch } from '@git-averse/ports';

import { pathKey } from './internal/paths.js';
import { PathClassifier } from './path-classifier.js';
import type { RefreshChange } from './refresh-scheduler.js';
import type { RepositorySession } from './repository-session.js';

/** What the hub needs from a session. */
export type WatchedSession = Pick<
  RepositorySession,
  'id' | 'info' | 'refresh' | 'events' | 'visibility' | 'logger'
>;

/** Counters of a {@link WatcherHub}. */
export interface WatcherHubStats {
  /** Active git-dir watches (one per common dir). */
  readonly gitDirWatches: number;
  /** Active worktree watches. */
  readonly worktreeWatches: number;
  /** Attached sessions. */
  readonly sessions: number;
}

/** Areas assumed changed when the git-dir watcher reports lost events. */
const gitDirOverflow: readonly RefreshChange[] = [
  { area: 'refs' },
  { area: 'head' },
  { area: 'index' },
  { area: 'stash' },
  { area: 'config' },
  { area: 'opState' },
];

interface Subscriber {
  readonly session: WatchedSession;
  readonly classifier: PathClassifier;
  worktree: Release | undefined;
  /** Bumped on every (re)start or stop so a late watch result can be discarded. */
  worktreeEpoch: number;
  visibility: Release | undefined;
  released: boolean;
}

interface GitDirEntry {
  readonly subscribers: Set<Subscriber>;
  /** The shared watch, once started. */
  watch: Release | undefined;
  /** Settles when the shared watch started (or failed). */
  readonly ready: Promise<AsyncResultValue>;
}

type AsyncResultValue = Awaited<AsyncResult<Release>>;

/**
 * Shares one `watchGitDir(commonDir, commonDir)` among all sessions whose `commonDir` is the
 * same (the main worktree and its linked worktrees): every batch is classified per session
 * with that session's {@link PathClassifier} and delivered to its `refresh.notify`. Each
 * session with a worktree also gets its own worktree watch, stopped while its visibility is
 * `'background'` (git-dir-only watching) and restarted when it comes back.
 */
export class WatcherHub {
  readonly #watcher: FileWatcherPort;
  readonly #logger: Logger;
  readonly #entries = new Map<string, GitDirEntry>();
  #worktreeWatches = 0;

  constructor(watcher: FileWatcherPort, logger: Logger) {
    this.#watcher = watcher;
    this.#logger = logger.child({ component: 'WatcherHub' });
  }

  get stats(): WatcherHubStats {
    let sessions = 0;
    let gitDirWatches = 0;
    for (const e of this.#entries.values()) {
      sessions += e.subscribers.size;
      if (e.watch !== undefined) gitDirWatches++;
    }
    return { gitDirWatches, worktreeWatches: this.#worktreeWatches, sessions };
  }

  /**
   * Starts delivering changes to `session.refresh`. The git-dir watch of its common dir is
   * started on the first attach and shared afterwards; a failing worktree watch only degrades
   * the session (`repo.degraded`, reason `worktreeWatchUnavailable`).
   *
   * @returns a `Release` that detaches the session (the shared watch stops with the last one);
   *   Err from `FileWatcherPort.watchGitDir` (`NotFound`, `Io`, `Cancelled`) when the git-dir
   *   watch cannot start.
   */
  async attach(session: WatchedSession, o?: CallOptions): AsyncResult<Release> {
    if (o?.signal !== undefined && isAborted(o.signal)) return err(abortReason(o.signal));
    const key = pathKey(session.info.commonDir);
    let entry = this.#entries.get(key);
    // The shared watch outlives any one caller, so it does not take the caller's signal.
    entry ??= this.#startGitDir(key, session.info.commonDir);
    const sub: Subscriber = {
      session,
      classifier: new PathClassifier(session.info),
      worktree: undefined,
      worktreeEpoch: 0,
      visibility: undefined,
      released: false,
    };
    // Subscribe before the watch is ready so no batch is missed in between.
    entry.subscribers.add(sub);
    const started = await entry.ready;
    if (!started.ok) {
      entry.subscribers.delete(sub);
      return started;
    }
    if (o?.signal !== undefined && isAborted(o.signal)) {
      this.#detach(key, entry, sub);
      return err(abortReason(o.signal));
    }
    sub.visibility = session.events.on('repo.visibilityChanged', (e) => {
      if (e.visibility === 'background') this.#stopWorktree(sub);
      else void this.#startWorktree(sub);
    });
    if (session.visibility !== 'background') await this.#startWorktree(sub);
    const owner = entry;
    return ok({
      release: () => {
        this.#detach(key, owner, sub);
      },
    });
  }

  #startGitDir(key: string, commonDir: string): GitDirEntry {
    const subscribers = new Set<Subscriber>();
    const ready = this.#watcher.watchGitDir(commonDir, commonDir, (batch) => {
      this.#dispatchGitDir(subscribers, batch);
    });
    const entry: GitDirEntry = { subscribers, watch: undefined, ready };
    this.#entries.set(key, entry);
    void ready.then((r) => {
      if (!r.ok) {
        if (this.#entries.get(key) === entry) this.#entries.delete(key);
        this.#logger.warn('git dir watch failed', { commonDir, code: r.error.code });
        return;
      }
      if (this.#entries.get(key) !== entry || subscribers.size === 0) {
        // Every subscriber left while the watch was starting.
        r.value.release();
        if (this.#entries.get(key) === entry) this.#entries.delete(key);
        return;
      }
      entry.watch = r.value;
    });
    return entry;
  }

  #detach(key: string, entry: GitDirEntry, sub: Subscriber): void {
    if (sub.released) return;
    sub.released = true;
    sub.visibility?.release();
    this.#stopWorktree(sub);
    entry.subscribers.delete(sub);
    if (entry.subscribers.size > 0) return;
    if (this.#entries.get(key) === entry) this.#entries.delete(key);
    entry.watch?.release();
    entry.watch = undefined;
  }

  async #startWorktree(sub: Subscriber): Promise<void> {
    const root = sub.session.info.worktree;
    if (root === null || sub.released || sub.worktree !== undefined) return;
    const epoch = ++sub.worktreeEpoch;
    const r = await this.#watcher.watchWorktree(root, { ignore: [] }, (batch) => {
      this.#dispatchWorktree(sub, batch);
    });
    if (!r.ok) {
      this.#logger.warn('worktree watch failed', { root, code: r.error.code });
      emitDegraded(sub.session, 'worktreeWatchUnavailable');
      return;
    }
    if (isStale(sub, epoch)) {
      // Stopped (or restarted) while starting.
      r.value.release();
      return;
    }
    sub.worktree = r.value;
    this.#worktreeWatches++;
  }

  #stopWorktree(sub: Subscriber): void {
    sub.worktreeEpoch++;
    if (sub.worktree === undefined) return;
    sub.worktree.release();
    sub.worktree = undefined;
    this.#worktreeWatches--;
  }

  #dispatchGitDir(subscribers: ReadonlySet<Subscriber>, batch: WatchBatch): void {
    for (const sub of [...subscribers]) {
      if (sub.released) continue;
      if (batch.overflow) {
        deliver(sub, gitDirOverflow);
        continue;
      }
      deliver(sub, classifyAll(sub.classifier, batch.paths));
    }
  }

  #dispatchWorktree(sub: Subscriber, batch: WatchBatch): void {
    if (sub.released) return;
    if (batch.overflow) {
      deliver(sub, [{ area: 'worktree' }]);
      return;
    }
    deliver(sub, classifyAll(sub.classifier, batch.paths));
  }
}

function classifyAll(classifier: PathClassifier, paths: readonly string[]): RefreshChange[] {
  const out: RefreshChange[] = [];
  for (const path of paths) {
    const c = classifier.classify(path);
    if (c !== null) out.push({ ...c, path });
  }
  return out;
}

function deliver(sub: Subscriber, changes: readonly RefreshChange[]): void {
  if (changes.length === 0) return;
  try {
    sub.session.refresh.notify(changes);
  } catch (e: unknown) {
    // A defect in one session must not stop delivery to the others.
    sub.session.logger.error('refresh notify threw', { error: e });
  }
}

function emitDegraded(session: WatchedSession, reason: string): void {
  try {
    session.events.emit('repo.degraded', { reason });
  } catch (e: unknown) {
    session.logger.error('repo.degraded listener threw', { error: e });
  }
}

/** Reads `signal.aborted` through a call so it is re-checked after an `await`. */
function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

/** Whether a worktree watch started for `epoch` is no longer wanted (checked after `await`). */
function isStale(sub: Subscriber, epoch: number): boolean {
  return sub.released || epoch !== sub.worktreeEpoch || sub.worktree !== undefined;
}
