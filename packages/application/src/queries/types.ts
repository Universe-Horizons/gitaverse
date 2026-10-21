/**
 * Types shared by several query services.
 */
import type { Logger, TimerSource } from '@git-averse/kernel';

/**
 * One page of a paged list. `next` is an opaque cursor for the following page, absent on the
 * last page. Cursors are plain strings so they cross the API boundary unchanged.
 */
export interface Page<T> {
  readonly items: readonly T[];
  readonly next?: string;
}

/**
 * Optional collaborators of the services whose constructors the plan does not fix.
 *
 * - `clock`: turns `CallOptions.timeoutMs` into one deadline for a whole call (without it the
 *   timeout is handed to every child call individually);
 * - `logger`: diagnostics of background work (enrichment, best-effort cache writes).
 */
export interface QueryServiceDeps {
  readonly clock?: TimerSource;
  readonly logger?: Logger;
}
