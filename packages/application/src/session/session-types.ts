/**
 * Session types shared by the session, its refresh scheduler, watcher hub and governor (kept
 * apart from `repository-session.ts` so the scheduler does not depend on the session module).
 */
import type { ChangeArea, Generations, RepoId, RepositoryInfo } from '@git-averse/domain';
import type { AppError, EventBus, Logger } from '@git-averse/kernel';
import type { GitEngine } from '@git-averse/ports';

import type { GenerationClock } from './generation-clock.js';
import type { RepoLock } from './repo-lock.js';
import type { SessionCaches } from './session-caches.js';

/** How visible the session is in the host: drives refresh pausing and the byte budget. */
export type SessionVisibility = 'visible' | 'hidden' | 'background';

/** Why a `repo.changed` was emitted. */
export type RefreshCause = 'watcher' | 'command' | 'manual';

/** Events of `RepositorySession.events`. */
export interface RepoEventMap {
  /** Areas whose generations moved; caches of those areas were invalidated. */
  'repo.changed': {
    readonly areas: readonly ChangeArea[];
    readonly generations: Generations;
    readonly cause: RefreshCause;
  };
  /** The session reduced its work (untracked files above the threshold, watcher unavailable). */
  'repo.degraded': { readonly reason: string };
  /** A background refresh read failed (not emitted for cancellations). */
  'refresh.failed': { readonly error: AppError };
  /** Additive: `setVisibility` changed the visibility. */
  'repo.visibilityChanged': { readonly visibility: SessionVisibility };
}

/**
 * The parts of a session the refresh scheduler, watcher hub and governor use: everything but
 * the refresh scheduler itself and `dispose`.
 */
export interface SessionCore {
  readonly id: RepoId;
  readonly info: RepositoryInfo;
  readonly engine: GitEngine;
  readonly lock: RepoLock;
  readonly caches: SessionCaches;
  readonly generations: GenerationClock;
  readonly events: EventBus<RepoEventMap>;
  readonly logger: Logger;
  readonly visibility: SessionVisibility;
  /** Emits `repo.visibilityChanged` when the value changes; ignored after dispose. */
  setVisibility(v: SessionVisibility): void;
}
