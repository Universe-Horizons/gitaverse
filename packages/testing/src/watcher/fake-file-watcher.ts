/** {@link FileWatcherPort} whose events a test emits by hand. */
import {
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Release,
} from '@git-averse/kernel';
import type { FileWatcherPort, WatchBatch, WatcherBackend } from '@git-averse/ports';

import { abortedErr, toAppError, type ErrorLike } from '../internal/errors.js';

/** One active (or released) watch. */
export interface FakeWatch {
  readonly kind: 'gitDir' | 'worktree';
  /** `gitDir` (and `commonDir`) or the worktree root. */
  readonly roots: readonly string[];
  /** Ignore globs of a worktree watch. */
  readonly ignore: readonly string[];
  readonly active: boolean;
}

/** Options of {@link FakeFileWatcher}. */
export interface FakeFileWatcherOptions {
  /** Reported backend (default `'fs'`). */
  readonly backend?: WatcherBackend;
}

interface WatchState {
  readonly kind: 'gitDir' | 'worktree';
  readonly roots: readonly string[];
  readonly ignore: readonly string[];
  readonly cb: (batch: WatchBatch) => void;
  active: boolean;
}

/**
 * Records watches and delivers batches synchronously to every active watch of a kind. Paths
 * are passed through as given (tests use native absolute paths, like the real adapter).
 */
export class FakeFileWatcher implements FileWatcherPort {
  readonly backend: WatcherBackend;
  readonly #watches: WatchState[] = [];
  readonly #failures: { readonly kind: 'gitDir' | 'worktree' | 'any'; readonly error: AppError }[] =
    [];

  constructor(opts: FakeFileWatcherOptions = {}) {
    this.backend = opts.backend ?? 'fs';
  }

  /** Number of watches not released yet. */
  get active(): number {
    return this.#watches.filter((w) => w.active).length;
  }

  /** Every watch ever started, in order. */
  get watches(): readonly FakeWatch[] {
    return this.#watches.map((w) => ({
      kind: w.kind,
      roots: w.roots,
      ignore: w.ignore,
      active: w.active,
    }));
  }

  /** Makes the next watch call (of `kind`, or either kind) fail with `error`. */
  failNext(error: ErrorLike, kind: 'gitDir' | 'worktree' | 'any' = 'any'): void {
    this.#failures.push({ kind, error: toAppError(error, 'watcher') });
  }

  /** Delivers a batch to every active git-dir watch. */
  emitGitDir(paths: readonly string[], overflow = false): void {
    this.#emit('gitDir', paths, overflow);
  }

  /** Delivers a batch to every active worktree watch. */
  emitWorktree(paths: readonly string[], overflow = false): void {
    this.#emit('worktree', paths, overflow);
  }

  async watchGitDir(
    gitDir: string,
    commonDir: string,
    cb: (batch: WatchBatch) => void,
    o?: CallOptions,
  ): AsyncResult<Release> {
    const roots = gitDir === commonDir ? [gitDir] : [gitDir, commonDir];
    return this.#start('gitDir', roots, [], cb, o);
  }

  async watchWorktree(
    root: string,
    opts: { readonly ignore: readonly string[] },
    cb: (batch: WatchBatch) => void,
    o?: CallOptions,
  ): AsyncResult<Release> {
    return this.#start('worktree', [root], opts.ignore.slice(), cb, o);
  }

  #start(
    kind: 'gitDir' | 'worktree',
    roots: readonly string[],
    ignore: readonly string[],
    cb: (batch: WatchBatch) => void,
    o: CallOptions | undefined,
  ): AsyncResult<Release> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return Promise.resolve(aborted);
    const i = this.#failures.findIndex((f) => f.kind === 'any' || f.kind === kind);
    if (i >= 0) {
      const [failure] = this.#failures.splice(i, 1);
      if (failure !== undefined) return Promise.resolve({ ok: false, error: failure.error });
    }
    const state: WatchState = { kind, roots, ignore, cb, active: true };
    this.#watches.push(state);
    return Promise.resolve(
      ok({
        release: () => {
          state.active = false;
        },
      }),
    );
  }

  #emit(kind: 'gitDir' | 'worktree', paths: readonly string[], overflow: boolean): void {
    const batch: WatchBatch = { paths: paths.slice(), overflow };
    for (const w of this.#watches.slice()) if (w.active && w.kind === kind) w.cb(batch);
  }
}
