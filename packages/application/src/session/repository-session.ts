/**
 * One opened repository (one worktree): its engine, lock, generations, caches and refresh.
 */
import type { RepoId, RepositoryInfo } from '@git-averse/domain';
import { EventBus, invariant, type Logger } from '@git-averse/kernel';
import type { GitEngine } from '@git-averse/ports';

import type { GenerationClock } from './generation-clock.js';
import type { RefreshScheduler } from './refresh-scheduler.js';
import type { RepoLock } from './repo-lock.js';
import type { SessionCaches } from './session-caches.js';
import type { RepoEventMap, SessionCore, SessionVisibility } from './session-types.js';

export type {
  RefreshCause,
  RepoEventMap,
  SessionCore,
  SessionVisibility,
} from './session-types.js';

/**
 * Brand that only this module can produce, so a `RepositorySession` cannot be built outside
 * the registry (an object literal cannot name the symbol).
 */
export const sessionBrand: unique symbol = Symbol('RepositorySession');

/**
 * An opened repository. Created only by `RepositoryRegistry.open`; disposed by
 * `RepositoryRegistry.close` (or `dispose()`, which also removes it from the registry).
 */
export interface RepositorySession extends SessionCore {
  readonly [sessionBrand]: true;
  readonly refresh: RefreshScheduler;
  /** Stops refresh, releases watchers and budget, disposes the engine. Idempotent; never rejects. */
  dispose(): Promise<void>;
}

/** Construction parameters of {@link SessionImpl} (internal to the registry). */
export interface SessionInit {
  readonly id: RepoId;
  readonly info: RepositoryInfo;
  readonly engine: GitEngine;
  readonly lock: RepoLock;
  readonly caches: SessionCaches;
  readonly generations: GenerationClock;
  readonly logger: Logger;
  readonly visibility?: SessionVisibility;
  /** Runs once on dispose, after the refresh stopped and before the engine is disposed. */
  readonly onDispose: () => Promise<void>;
}

/** The registry's session implementation; not exported from the package. */
export class SessionImpl implements RepositorySession {
  readonly [sessionBrand] = true as const;
  readonly id: RepoId;
  readonly info: RepositoryInfo;
  readonly engine: GitEngine;
  readonly lock: RepoLock;
  readonly caches: SessionCaches;
  readonly generations: GenerationClock;
  readonly events = new EventBus<RepoEventMap>();
  readonly logger: Logger;
  #refresh: RefreshScheduler | undefined;
  #visibility: SessionVisibility;
  readonly #onDispose: () => Promise<void>;
  #disposing: Promise<void> | undefined;

  constructor(init: SessionInit) {
    this.id = init.id;
    this.info = init.info;
    this.engine = init.engine;
    this.lock = init.lock;
    this.caches = init.caches;
    this.generations = init.generations;
    this.logger = init.logger;
    this.#visibility = init.visibility ?? 'visible';
    this.#onDispose = init.onDispose;
  }

  get refresh(): RefreshScheduler {
    invariant(this.#refresh !== undefined, 'session refresh scheduler not attached');
    return this.#refresh;
  }

  /** Wires the scheduler (it needs the session first). Called once by the registry. */
  attachRefresh(refresh: RefreshScheduler): void {
    invariant(this.#refresh === undefined, 'session refresh scheduler attached twice');
    this.#refresh = refresh;
  }

  get visibility(): SessionVisibility {
    return this.#visibility;
  }

  get disposed(): boolean {
    return this.#disposing !== undefined;
  }

  setVisibility(v: SessionVisibility): void {
    if (this.#disposing !== undefined || v === this.#visibility) return;
    this.#visibility = v;
    try {
      this.events.emit('repo.visibilityChanged', { visibility: v });
    } catch (e: unknown) {
      // Listener exceptions are defects; visibility must still change.
      this.logger.error('visibility listener threw', { error: e });
    }
  }

  dispose(): Promise<void> {
    this.#disposing ??= this.#dispose();
    return this.#disposing;
  }

  async #dispose(): Promise<void> {
    this.#refresh?.stop();
    try {
      await this.#onDispose();
    } catch (e: unknown) {
      this.logger.error('session dispose hook failed', { error: e });
    }
    this.caches.dispose();
    try {
      await this.engine.dispose();
    } catch (e: unknown) {
      // GitEngine.dispose never rejects by contract; a rejection is a defect worth logging only.
      this.logger.error('engine dispose rejected', { error: e });
    }
    this.events.clear();
  }
}
