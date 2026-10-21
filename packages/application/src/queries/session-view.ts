/**
 * The parts of a `RepositorySession` the query services use. Every `RepositorySession` is one;
 * the narrower type keeps the services honest about their dependencies.
 */
import type { RepositorySession } from '../session/index.js';

/** What a read service needs from a session. */
export type QuerySession = Pick<
  RepositorySession,
  'id' | 'info' | 'engine' | 'lock' | 'caches' | 'generations' | 'events' | 'logger'
>;

/** A session whose refresh scheduler decides the untracked-files mode (status reads). */
export type StatusSession = QuerySession & {
  readonly refresh: Pick<RepositorySession['refresh'], 'untrackedMode'>;
};
