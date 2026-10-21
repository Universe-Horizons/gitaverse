/**
 * Process-wide resource governance across open repositories (architecture.md §9.7).
 */
import {
  ByteBudget,
  invariant,
  type ByteBudgetSlice,
  type Release,
  type TimerSource,
} from '@git-averse/kernel';

import type { RepositorySession, SessionVisibility } from './repository-session.js';

/** Options of {@link ResourceGovernor}. */
export interface ResourceGovernorOptions {
  /** Bytes shared by all sessions' diff and blob caches. */
  readonly totalBytes: number;
  /** Global cap of long-lived `cat-file` processes. */
  readonly maxCatFileProcesses: number;
  /** A hidden session becomes `'background'` after this long (git-dir-only watching). */
  readonly backgroundAfterMs: number;
}

/** What the governor needs from a session. */
export type GovernedSession = Pick<
  RepositorySession,
  'id' | 'visibility' | 'events' | 'setVisibility'
>;

/** Relative byte-budget weight per visibility: the visible repository gets the lion's share. */
export const visibilityWeights: Readonly<Record<SessionVisibility, number>> = {
  visible: 8,
  hidden: 2,
  background: 1,
};

/** One session's share, as reported by {@link ResourceGovernor.stats}. */
export interface GovernedSessionStats {
  readonly id: string;
  readonly visibility: SessionVisibility | undefined;
  readonly weight: number;
  readonly limitBytes: number;
  readonly usedBytes: number;
  readonly catFileInUse: number;
}

/** Snapshot of {@link ResourceGovernor} for `doctor` and diagnostics. */
export interface ResourceGovernorStats {
  readonly totalBytes: number;
  readonly usedBytes: number;
  readonly catFile: { readonly inUse: number; readonly max: number };
  readonly sessions: readonly GovernedSessionStats[];
}

interface Share {
  readonly slice: ByteBudgetSlice;
  visibility: SessionVisibility | undefined;
  catFile: number;
  subscription: Release | undefined;
  backgroundTimer: Release | undefined;
}

/**
 * Holds the global byte budget (one slice per session, weighted by visibility), the global
 * `cat-file` process cap and the hidden → background demotion timer.
 *
 * - `budgetFor(id)` returns the session's slice (created on first use with the `visible`
 *   weight); diff and blob caches of a session share it.
 * - `register(session)` keeps the slice's weight in line with the session's visibility, so
 *   bytes are redistributed whenever a session is shown or hidden; a session hidden for
 *   `backgroundAfterMs` is demoted to `'background'`. Releasing it frees the slice (the other
 *   sessions grow) and the session's `cat-file` tokens.
 * - `tryAcquireCatFile(id)` hands out at most `maxCatFileProcesses` tokens in total, and at most
 *   one to a background session.
 */
export class ResourceGovernor {
  readonly #budget: ByteBudget;
  readonly #maxCatFile: number;
  readonly #backgroundAfterMs: number;
  readonly #clock: TimerSource;
  readonly #shares = new Map<string, Share>();
  #catFileInUse = 0;

  constructor(opts: ResourceGovernorOptions, clock: TimerSource) {
    invariant(
      Number.isSafeInteger(opts.maxCatFileProcesses) && opts.maxCatFileProcesses >= 0,
      'maxCatFileProcesses must be a non-negative integer',
    );
    this.#budget = new ByteBudget(opts.totalBytes);
    this.#maxCatFile = opts.maxCatFileProcesses;
    this.#backgroundAfterMs = Math.max(0, opts.backgroundAfterMs);
    this.#clock = clock;
  }

  get stats(): ResourceGovernorStats {
    const sessions: GovernedSessionStats[] = [];
    for (const [id, share] of this.#shares) {
      sessions.push({
        id,
        visibility: share.visibility,
        weight: share.slice.weight,
        limitBytes: share.slice.limit,
        usedBytes: share.slice.used,
        catFileInUse: share.catFile,
      });
    }
    return {
      totalBytes: this.#budget.totalBytes,
      usedBytes: this.#budget.used,
      catFile: { inUse: this.#catFileInUse, max: this.#maxCatFile },
      sessions,
    };
  }

  /** The byte-budget slice of `sessionId`, created with the `visible` weight on first use. */
  budgetFor(sessionId: string): ByteBudgetSlice {
    return this.#share(sessionId).slice;
  }

  /**
   * Tracks `session`'s visibility for its budget weight and background demotion.
   *
   * @returns a `Release` that gives the session's bytes and `cat-file` tokens back; idempotent.
   */
  register(session: GovernedSession): Release {
    const id = session.id;
    const share = this.#share(id);
    share.subscription?.release();
    this.#apply(share, session, session.visibility);
    share.subscription = session.events.on('repo.visibilityChanged', (e) => {
      this.#apply(share, session, e.visibility);
    });
    let released = false;
    return {
      release: () => {
        if (released) return;
        released = true;
        if (this.#shares.get(id) !== share) return;
        share.subscription?.release();
        share.backgroundTimer?.release();
        this.#catFileInUse -= share.catFile;
        share.catFile = 0;
        this.#shares.delete(id);
        share.slice.release();
      },
    };
  }

  /**
   * Takes one `cat-file` process token for `sessionId`.
   *
   * @returns a `Release` returning the token (idempotent), or `null` when the global cap is
   *   reached or a background session already holds one.
   */
  tryAcquireCatFile(sessionId: string): Release | null {
    const share = this.#share(sessionId);
    if (this.#catFileInUse >= this.#maxCatFile) return null;
    if (share.visibility === 'background' && share.catFile >= 1) return null;
    this.#catFileInUse++;
    share.catFile++;
    let returned = false;
    return {
      release: () => {
        if (returned) return;
        returned = true;
        // Tokens of a released share were already given back in bulk.
        if (this.#shares.get(sessionId) !== share || share.catFile === 0) return;
        share.catFile--;
        this.#catFileInUse--;
      },
    };
  }

  #share(id: string): Share {
    let share = this.#shares.get(id);
    if (share === undefined) {
      share = {
        slice: this.#budget.reserve(id, visibilityWeights.visible),
        visibility: undefined,
        catFile: 0,
        subscription: undefined,
        backgroundTimer: undefined,
      };
      this.#shares.set(id, share);
    }
    return share;
  }

  #apply(share: Share, session: GovernedSession, v: SessionVisibility): void {
    share.visibility = v;
    share.slice.setWeight(visibilityWeights[v]);
    share.backgroundTimer?.release();
    share.backgroundTimer = undefined;
    if (v !== 'hidden') return;
    share.backgroundTimer = this.#clock.setTimeout(() => {
      share.backgroundTimer = undefined;
      if (session.visibility === 'hidden') session.setVisibility('background');
    }, this.#backgroundAfterMs);
  }
}
