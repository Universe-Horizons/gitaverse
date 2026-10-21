/**
 * The registry of opened repositories: one session per worktree, sharing watchers and the
 * resource budget (Registry pattern, architecture.md §5).
 */
import { parseRepoId, type RepoId, type RepositoryInfo } from '@git-averse/domain';
import {
  AppError,
  EventBus,
  abortReason,
  err,
  ok,
  singleFlight,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Metrics,
  type Release,
} from '@git-averse/kernel';
import type { ClockPort, FileSystemPort, FileWatcherPort, GitEngine } from '@git-averse/ports';

import { GenerationClock } from './generation-clock.js';
import { normalisePath, pathKey } from './internal/paths.js';
import { RefreshScheduler, type RefreshSchedulerOptions } from './refresh-scheduler.js';
import { SessionRepoLock } from './repo-lock.js';
import {
  SessionImpl,
  type RepositorySession,
  type SessionVisibility,
} from './repository-session.js';
import type { ResourceGovernor } from './resource-governor.js';
import { SessionCaches } from './session-caches.js';
import { WatcherHub } from './watcher-hub.js';

/**
 * Creates engines for repositories. `discover` turns a user path into `RepositoryInfo` (the
 * host binds it to the git CLI engine's `RepositoryDiscoveryPort`), `create` builds the engine
 * for one repository.
 */
export interface EngineFactory {
  /** @returns Err with `NotARepository` / `NotFound` as `RepositoryDiscoveryPort.discover`. */
  discover(path: string, o?: CallOptions): AsyncResult<RepositoryInfo>;
  create(repo: RepositoryInfo, o?: CallOptions): AsyncResult<GitEngine>;
}

/** One open session as listed by {@link RepositoryRegistry.list} (tabs, worktree grouping). */
export interface RepoSummary {
  readonly id: RepoId;
  /** Worktree root, or the git dir of a bare repository. */
  readonly path: string;
  readonly gitDir: string;
  readonly commonDir: string;
  /** Sessions with the same group are worktrees of one repository (its common dir). */
  readonly worktreeGroup: string;
  readonly isBare: boolean;
  /** A linked worktree (`git worktree add`), not the main one. */
  readonly isLinkedWorktree: boolean;
  readonly visibility: SessionVisibility;
  /**
   * False when the file watcher could not start for this session (e.g. inotify limits): changes
   * are then seen only through explicit refreshes (`refresh.forceRefresh` on focus).
   */
  readonly watching: boolean;
}

/** Events of {@link RepositoryRegistry.events}. */
export interface RegistryEvents {
  'repo.opened': { readonly summary: RepoSummary };
  'repo.closed': { readonly id: RepoId };
}

/** Collaborators of {@link RepositoryRegistry}. */
export interface RepositoryRegistryDeps {
  readonly engineFactory: EngineFactory;
  readonly watcher: FileWatcherPort;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly metrics: Metrics;
  readonly governor: ResourceGovernor;
  /** Refresh tuning for new sessions (default debounce 150–2000 ms). */
  readonly refresh?: Partial<RefreshSchedulerOptions>;
}

/** Options of {@link RepositoryRegistry.open}. */
export interface OpenOptions extends CallOptions {
  /** Initial visibility (default `'visible'`). */
  readonly visibility?: SessionVisibility;
}

/**
 * Opens, finds and closes repository sessions.
 *
 * - `open(path)` discovers the repository containing `path`; a second open of any path in the
 *   same worktree returns the existing session (concurrent opens share one attempt).
 * - Each worktree is its own session; worktrees of one repository share one git-dir watcher
 *   (`WatcherHub`) and are grouped by `RepoSummary.worktreeGroup`. A session's id is the
 *   engine's `RepositoryInfo.id`, suffixed with the worktree name when another worktree of the
 *   same repository already uses it.
 * - A session whose watcher cannot start stays usable (`RepoSummary.watching` is false);
 *   hosts then refresh on focus.
 */
export class RepositoryRegistry {
  readonly events = new EventBus<RegistryEvents>();
  readonly #deps: RepositoryRegistryDeps;
  readonly #hub: WatcherHub;
  readonly #logger: Logger;
  readonly #sessions = new Map<RepoId, SessionImpl>();
  readonly #byGitDir = new Map<string, SessionImpl>();
  readonly #creating = new Map<string, Promise<CreateOutcome>>();
  readonly #openPath: (req: OpenRequest, o?: CallOptions) => AsyncResult<RepositorySession>;
  /** Sessions whose watcher could not start (refresh on demand only). */
  readonly #unwatched = new WeakSet<RepositorySession>();
  #disposed = false;

  constructor(deps: RepositoryRegistryDeps) {
    this.#deps = deps;
    this.#logger = deps.logger.child({ component: 'RepositoryRegistry' });
    this.#hub = new WatcherHub(deps.watcher, deps.logger);
    this.#openPath = singleFlight(
      (req: OpenRequest, signal: AbortSignal) => this.#open(req, signal),
      (req) => pathKey(req.path),
    );
  }

  /**
   * Opens the repository containing `path` (or returns the open session of that worktree).
   *
   * @returns Err from `EngineFactory.discover`/`create` (`NotARepository`, `NotFound`, ...),
   *   `Cancelled`/`Timeout` from `o`, `PreconditionFailed` after `dispose()` or when the session
   *   was closed while it was being opened.
   */
  async open(path: string, o?: OpenOptions): AsyncResult<RepositorySession> {
    if (this.#disposed) return err(disposedError());
    return this.#openPath({ path, visibility: o?.visibility ?? 'visible' }, o);
  }

  /** The open session with `id`. */
  get(id: RepoId): RepositorySession | undefined {
    return this.#sessions.get(id);
  }

  /** Disposes the session with `id`; a no-op when it is not open. Never rejects. */
  async close(id: RepoId, o?: CallOptions): Promise<void> {
    // Closing is not cancellable (`o` is accepted for uniformity): a half-closed session would
    // leak watchers and processes.
    if (o?.signal?.aborted === true) this.#logger.debug('close ignores cancellation', { id });
    await this.#sessions.get(id)?.dispose();
  }

  /** Summaries of the open sessions, in opening order. */
  list(): readonly RepoSummary[] {
    return [...this.#sessions.values()].map((s) => summarise(s, !this.#unwatched.has(s)));
  }

  /** Closes every session; later `open` calls fail with `PreconditionFailed`. Idempotent. */
  async dispose(): Promise<void> {
    this.#disposed = true;
    await Promise.all([...this.#sessions.values()].map((s) => s.dispose()));
  }

  async #open(req: OpenRequest, signal: AbortSignal): AsyncResult<RepositorySession> {
    const discovered = await this.#deps.engineFactory.discover(req.path, { signal });
    if (!discovered.ok) return discovered;
    if (signal.aborted) return err(abortReason(signal));
    const info = discovered.value;
    const gitDirKey = pathKey(info.gitDir);
    const existing = this.#byGitDir.get(gitDirKey);
    if (existing !== undefined) return ok(existing);
    let creating = this.#creating.get(gitDirKey);
    if (creating === undefined) {
      creating = this.#create(info, req.visibility, signal).finally(() => {
        this.#creating.delete(gitDirKey);
      });
      this.#creating.set(gitDirKey, creating);
    }
    const outcome = await creating;
    // Another open of the same worktree was cancelled by its own callers: try once more.
    if (
      !outcome.ok &&
      outcome.error.code === 'Cancelled' &&
      !isAborted(signal) &&
      !this.#isDisposed()
    ) {
      return this.#open(req, signal);
    }
    return outcome;
  }

  async #create(
    info: RepositoryInfo,
    visibility: SessionVisibility,
    signal: AbortSignal,
  ): Promise<CreateOutcome> {
    const { engineFactory, clock, fs, metrics, governor } = this.#deps;
    const engine = await engineFactory.create(info, { signal });
    if (!engine.ok) return engine;
    if (this.#disposed || signal.aborted) {
      await engine.value.dispose();
      return err(this.#disposed ? disposedError() : abortReason(signal));
    }
    const id = this.#sessionId(info);
    const logger = this.#deps.logger.child({ repoId: id });
    const generations = new GenerationClock();
    const caches = new SessionCaches(generations, governor.budgetFor(id));
    const lock = new SessionRepoLock({ clock, metrics, logger });
    const releases: Release[] = [];
    const gitDirKey = pathKey(info.gitDir);
    const session: SessionImpl = new SessionImpl({
      id,
      info,
      engine: engine.value,
      lock,
      caches,
      generations,
      logger,
      visibility,
      onDispose: async () => {
        for (const r of releases.splice(0).reverse()) r.release();
        if (this.#sessions.get(id) === session) this.#sessions.delete(id);
        if (this.#byGitDir.get(gitDirKey) === session) this.#byGitDir.delete(gitDirKey);
        this.#emit('repo.closed', { id });
        metrics.counter('session.closed').inc();
        await Promise.resolve();
      },
    });
    const refresh = new RefreshScheduler(
      session,
      { clock, fs, logger },
      { minWaitMs: 150, maxWaitMs: 2000, ...this.#deps.refresh },
    );
    session.attachRefresh(refresh);
    // Registered now so that dispose() (of the registry or of the session) finds it; get() and
    // list() may therefore see the session before its watcher is attached.
    this.#sessions.set(id, session);
    this.#byGitDir.set(gitDirKey, session);
    releases.push(governor.register(session));
    await refresh.start();
    const watch = session.disposed ? undefined : await this.#hub.attach(session, { signal });
    if (watch?.ok === true) {
      // Disposed while the watch was starting: `onDispose` already drained `releases`.
      if (session.disposed) watch.value.release();
      else releases.push(watch.value);
    } else if (
      watch !== undefined &&
      (watch.error.code === 'Cancelled' || watch.error.code === 'Timeout')
    ) {
      await session.dispose();
      return err(watch.error);
    } else if (watch !== undefined) {
      logger.warn('repository watcher unavailable; refresh on demand only', {
        code: watch.error.code,
      });
      this.#unwatched.add(session);
    }
    if (session.disposed || this.#isDisposed() || isAborted(signal)) {
      await session.dispose();
      if (this.#isDisposed()) return err(disposedError());
      return err(isAborted(signal) ? abortReason(signal) : closedWhileOpeningError());
    }
    metrics.counter('session.opened').inc();
    this.#emit('repo.opened', { summary: summarise(session, !this.#unwatched.has(session)) });
    return ok(session);
  }

  /** `info.id`, or `info.id~<worktree name>` when another worktree already uses it. */
  #sessionId(info: RepositoryInfo): RepoId {
    if (!this.#sessions.has(info.id)) return info.id;
    const name = lastSegment(info.gitDir).replace(/[\s\p{Cc}]+/gu, '_') || 'worktree';
    for (let n = 1; ; n++) {
      const candidate = parseRepoId(
        n === 1 ? `${info.id}~${name}` : `${info.id}~${name}~${String(n)}`,
      );
      if (candidate.ok && !this.#sessions.has(candidate.value)) return candidate.value;
    }
  }

  /** Read through a call so the check is not narrowed away across `await`. */
  #isDisposed(): boolean {
    return this.#disposed;
  }

  #emit<K extends keyof RegistryEvents>(k: K, event: RegistryEvents[K]): void {
    try {
      this.events.emit(k, event);
    } catch (e: unknown) {
      this.#logger.error('registry listener threw', { event: k, error: e });
    }
  }
}

type CreateOutcome = Awaited<AsyncResult<RepositorySession>>;

interface OpenRequest {
  readonly path: string;
  readonly visibility: SessionVisibility;
}

function summarise(s: RepositorySession, watching: boolean): RepoSummary {
  const { info } = s;
  return {
    id: s.id,
    path: info.worktree ?? info.gitDir,
    gitDir: info.gitDir,
    commonDir: info.commonDir,
    worktreeGroup: info.commonDir,
    isBare: info.isBare,
    isLinkedWorktree: pathKey(info.gitDir) !== pathKey(info.commonDir),
    visibility: s.visibility,
    watching,
  };
}

function lastSegment(path: string): string {
  const text = normalisePath(path).text;
  return text.slice(text.lastIndexOf('/') + 1);
}

function disposedError(): AppError {
  return AppError.create({
    code: 'PreconditionFailed',
    message: {
      key: 'session.registry.disposed',
      fallback: 'The repository registry was shut down.',
    },
  });
}

/** The session was closed (by `close` or `dispose`) before `open` could return it. */
function closedWhileOpeningError(): AppError {
  return AppError.create({
    code: 'PreconditionFailed',
    message: {
      key: 'session.registry.closedWhileOpening',
      fallback: 'The repository was closed while it was being opened.',
    },
  });
}

/** Reads `signal.aborted` through a call so it is re-checked after an `await`. */
function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}
