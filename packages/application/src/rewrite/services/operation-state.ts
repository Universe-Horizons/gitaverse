/**
 * `OperationStateService` (F-090): the data of the in-progress banner — which operation, where
 * it stopped, the conflicted paths, branch-named sides and which of Continue / Skip / Abort
 * apply — plus a watch that reports changes, and the three actions.
 */
import type { Oid, RepositoryOperationState } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Release } from '@git-averse/kernel';

import type { OperationKind, RunOptions } from '../../commands/index.js';
import type { RepositorySession } from '../../session/index.js';
import { readSides, type ConflictSides } from '../internal/sides.js';
import type { ConflictEntry, SequencerState } from '../ports.js';

import { RewriteFacade } from './facade.js';

/** Which banner actions apply. */
export interface BannerActions {
  /** Something is in progress and nothing is conflicted. */
  readonly continue: boolean;
  /** A rebase, cherry-pick or revert is in progress (a merge cannot skip). */
  readonly skip: boolean;
  readonly abort: boolean;
}

/** The in-progress banner. */
export interface OperationBanner {
  readonly operation: RepositoryOperationState;
  readonly kind: OperationKind | 'none';
  readonly conflicts: readonly ConflictEntry[];
  /** Where a rebase stopped (`edit`, `break`, a failed pick). */
  readonly stoppedAt?: Oid;
  /** Rebase progress (`current` of `total`) when git reports it. */
  readonly progress?: { readonly current: number; readonly total: number };
  /** Remaining todo lines of an interactive rebase. */
  readonly remaining?: number;
  readonly sides: ConflictSides;
  readonly actions: BannerActions;
}

/** The banner of a sequencer state (pure). */
export function bannerOf(state: SequencerState, sides: ConflictSides): OperationBanner {
  const op = state.operation;
  const kind = op.kind;
  const active = kind !== 'none' && kind !== 'bisect';
  const progress =
    op.kind === 'rebase' && op.current !== undefined && op.total !== undefined
      ? { current: op.current, total: op.total }
      : undefined;
  return {
    operation: op,
    kind,
    conflicts: state.conflicts,
    ...(state.stoppedAt === undefined ? {} : { stoppedAt: state.stoppedAt }),
    ...(progress === undefined ? {} : { progress }),
    ...(state.remaining === undefined ? {} : { remaining: state.remaining }),
    sides,
    actions: {
      continue: active && state.conflicts.length === 0,
      skip: kind === 'rebase' || kind === 'cherryPick' || kind === 'revert',
      abort: active,
    },
  };
}

/** True when two banners show the same thing. */
export function sameBanner(a: OperationBanner, b: OperationBanner): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** Areas whose change may change the banner. */
const bannerAreas = new Set(['opState', 'index', 'head', 'refs', 'worktree']);

/** The operation in progress and its actions. */
export class OperationStateService extends RewriteFacade {
  /** The banner now (`kind: 'none'` when nothing is in progress). */
  async get(session: RepositorySession, o?: CallOptions): AsyncResult<OperationBanner> {
    const ports = this.ports(session);
    if (!ports.ok) return ports;
    const state = await ports.value.sequencer.state(session.info, o);
    if (!state.ok) return state;
    const sides = await readSides(session, state.value.operation, o);
    if (!sides.ok) return sides;
    return ok(bannerOf(state.value, sides.value));
  }

  /**
   * Calls `listener` with the banner now and whenever it changes after a `repo.changed` of the
   * session (reads are serialised; a change during a read triggers one more). Read failures are
   * logged and skipped. The returned handle stops watching.
   */
  watch(session: RepositorySession, listener: (banner: OperationBanner) => void): Release {
    let last: OperationBanner | undefined;
    // Mutated by the event handler while a read awaits; kept in an object so the loop
    // condition is re-read (not narrowed away).
    const flags = { running: false, again: false, stopped: false };
    const pending = (): boolean => flags.again && !flags.stopped;
    const controller = new AbortController();
    const read = async (): Promise<void> => {
      if (flags.running) {
        flags.again = true;
        return;
      }
      flags.running = true;
      try {
        do {
          flags.again = false;
          const r = await this.get(session, { signal: controller.signal });
          if (flags.stopped) return;
          if (!r.ok) {
            if (r.error.code !== 'Cancelled') {
              session.logger.debug('banner read failed', { code: r.error.code });
            }
            continue;
          }
          if (last === undefined || !sameBanner(last, r.value)) {
            last = r.value;
            try {
              listener(r.value);
            } catch (e: unknown) {
              session.logger.error('banner listener threw', { error: e });
            }
          }
        } while (pending());
      } finally {
        flags.running = false;
      }
    };
    const off = session.events.on('repo.changed', (e) => {
      if (e.areas.some((a) => bannerAreas.has(a))) void read();
    });
    void read();
    return {
      release: () => {
        if (flags.stopped) return;
        flags.stopped = true;
        controller.abort();
        off.release();
      },
    };
  }

  /** Continues the operation in progress (`expect`: the kind the banner showed). */
  continue(session: RepositorySession, o: RunOptions & { readonly expect?: OperationKind } = {}) {
    return this.command(
      session,
      'rewrite.continue',
      o.expect === undefined ? {} : { expect: o.expect },
      o,
    );
  }

  /** Skips the commit the operation stopped at. */
  skip(session: RepositorySession, o: RunOptions & { readonly expect?: OperationKind } = {}) {
    return this.command(
      session,
      'rewrite.skip',
      o.expect === undefined ? {} : { expect: o.expect },
      o,
    );
  }

  /** Aborts the operation in progress (the state before it comes back). */
  abort(session: RepositorySession, o: RunOptions & { readonly expect?: OperationKind } = {}) {
    return this.command(
      session,
      'rewrite.abort',
      o.expect === undefined ? {} : { expect: o.expect },
      o,
    );
  }
}
