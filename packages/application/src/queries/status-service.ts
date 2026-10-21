/**
 * `StatusService`: the working tree status of a session, read once per generation.
 */
import type { WorkingTreeStatus } from '@git-averse/domain';
import {
  singleFlight,
  type AsyncResult,
  type CallOptions,
  type TimerSource,
} from '@git-averse/kernel';

import { sessionCacheAreas } from '../session/index.js';

import { appError, scoped, tokenOf } from './internal/call.js';
import type { StatusSession } from './session-view.js';
import type { QueryServiceDeps } from './types.js';

interface FlightArg {
  readonly session: StatusSession;
  readonly mode: 'all' | 'normal' | 'no';
  /** The first caller's options without its signal (priority; `timeoutMs` when no clock). */
  readonly options: CallOptions;
}

/**
 * Reads `git status` through the session (Single-flight, compare-and-set cache).
 *
 * - The value is cached in `SessionCaches.status` and reused while none of the status areas
 *   (`head`, `index`, `worktree`, `opState`, `refs`, `stash`, `config`) changed; a read that
 *   raced with a change is not stored (and retried once, see `SessionCaches.load`).
 * - Concurrent calls for the same session, untracked mode and generations share one read.
 *   A caller that aborts gets `Err(Cancelled)` at once; the read itself is aborted only when
 *   every caller has aborted.
 * - The read is a working-tree read: a write preempts it and it is re-run after the write.
 * - The untracked-files mode comes from the session's refresh scheduler, which degrades it to
 *   `'no'` above the untracked-files threshold (resource governance).
 */
export class StatusService {
  readonly #clock: TimerSource | undefined;
  readonly #flight: (arg: FlightArg, o?: CallOptions) => AsyncResult<WorkingTreeStatus>;

  constructor(deps: QueryServiceDeps = {}) {
    this.#clock = deps.clock;
    this.#flight = singleFlight(
      (arg, signal) => this.#read(arg, signal),
      (arg) => {
        const g = arg.session.generations.current();
        const gens = sessionCacheAreas.status.map((a) => String(g[a])).join('.');
        return `${String(tokenOf(arg.session))}|${arg.mode}|${gens}`;
      },
    );
  }

  /**
   * The status of the session's worktree.
   *
   * @returns Err with `Unsupported` for a bare repository; engine errors; `Cancelled` /
   *   `Timeout` from `o` (for this caller only).
   */
  get(session: StatusSession, o?: CallOptions): AsyncResult<WorkingTreeStatus> {
    return scoped(o, this.#clock, 'visible', async (scope) => {
      if (session.info.isBare) {
        return {
          ok: false,
          error: appError(
            'Unsupported',
            'error.status.bare',
            'A bare repository has no working tree.',
          ),
        };
      }
      const mode = session.refresh.untrackedMode;
      const { signal, ...options } = scope.options;
      return this.#flight({ session, mode, options }, signal === undefined ? {} : { signal });
    });
  }

  #read(arg: FlightArg, signal: AbortSignal): AsyncResult<WorkingTreeStatus> {
    const { session, mode, options } = arg;
    const { caches, lock, engine, info } = session;
    const hit = caches.status.get();
    // A value read in another untracked mode does not answer this one.
    if (hit !== undefined && hit.value.untrackedMode !== mode) caches.status.invalidate();
    return caches.load('status', () =>
      lock.worktreeRead(
        (s) => engine.status.status(info, { untracked: mode }, { ...options, signal: s }),
        { ...options, signal },
      ),
    );
  }
}
