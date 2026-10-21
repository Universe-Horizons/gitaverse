/**
 * Two-level `FileWatcherPort` (architecture.md §9.5): shallow `fs.watch` on a handful of git
 * directories, `@parcel/watcher` (native, recursive, native ignore) for worktrees, with
 * degradation to `'none'` when the OS runs out of watch resources.
 */
import { readdir, stat } from 'node:fs/promises';
import { dirname, join, relative, sep } from 'node:path';

import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type TimerSource,
} from '@git-averse/kernel';
import type { FileWatcherPort, Platform, WatchBatch, WatcherBackend } from '@git-averse/ports';

import { unrefTimers } from '../internal/call-scope.js';
import { compileIgnore } from '../internal/ignore-matcher.js';
import { errnoCode, fsError } from '../internal/node-errors.js';

import { BatchCoalescer } from './batch-coalescer.js';
import {
  DirWatchSet,
  eventPath,
  isWatchLimitError,
  liveFsWatch,
  type FsWatchFn,
} from './fs-watch.js';
import { ShallowTree } from './shallow-tree.js';

/** One `@parcel/watcher` event; a missing `type` is treated like `'create'`. */
export interface ParcelEventLike {
  readonly path: string;
  readonly type?: 'create' | 'update' | 'delete';
}

/** The part of `@parcel/watcher` the adapter uses. */
export interface ParcelLike {
  subscribe(
    dir: string,
    fn: (error: Error | null, events: readonly ParcelEventLike[]) => unknown,
    opts?: { ignore?: string[] },
  ): Promise<{ unsubscribe(): Promise<void> }>;
}

/** Options of {@link NodeFileWatcher}. */
export interface NodeFileWatcherOptions {
  /** Worktree backend; `'parcel'` (default) falls back to `'fs'` when the native module is missing. */
  readonly preferBackend?: 'parcel' | 'fs';
  /** Coalescing window in milliseconds (default 50). */
  readonly coalesceMs?: number;
  /** Distinct paths per batch before it is flagged `overflow` (default 10 000). */
  readonly maxBatchPaths?: number;
  /**
   * Directories one watch may hold before it reports `overflow` instead: the `'fs'` worktree
   * backend on Linux (default 20 000), the shallow watchers covering directories the parcel
   * backend missed on Linux (same default), and, capped at {@link maxRefDirs}, the `refs/` tree
   * of a git dir.
   */
  readonly maxWatchedDirs?: number;
  /** Test seam: the `@parcel/watcher` module, or `null` to simulate that it cannot load. */
  readonly parcel?: ParcelLike | null;
  /** Test seam: `fs.watch`. */
  readonly fsWatch?: FsWatchFn;
  /** Test seam: platform (recursive `fs.watch` is used on Windows and macOS only). */
  readonly platform?: Platform;
  /** Test seam: timers of the coalescing window. */
  readonly timers?: TimerSource;
}

async function isDirectory(path: string): Promise<boolean> {
  try {
    return (await stat(path)).isDirectory();
  } catch {
    return false;
  }
}

async function subdirectories(dir: string): Promise<readonly string[]> {
  try {
    const entries = await readdir(dir, { withFileTypes: true });
    return entries.filter((e) => e.isDirectory()).map((e) => join(dir, e.name));
  } catch {
    return [];
  }
}

/**
 * Loose ref directories watched per git dir at most (one inotify watch each); beyond it every
 * batch is flagged `overflow`. Packed refs need none, so only pathological repositories hit it.
 */
const maxRefDirs = 4096;

/** Every directory below `root` (inclusive), breadth first, skipping `skip`, at most `limit`. */
async function walkDirs(
  root: string,
  limit: number,
  skip: (dir: string) => boolean,
): Promise<{ readonly dirs: readonly string[]; readonly truncated: boolean }> {
  const out: string[] = [];
  // The array iterator sees elements pushed while iterating, so this is a breadth-first queue.
  const queue = [root];
  for (const dir of queue) {
    if (out.length >= limit) return { dirs: out, truncated: true };
    out.push(dir);
    for (const child of await subdirectories(dir)) if (!skip(child)) queue.push(child);
  }
  return { dirs: out, truncated: false };
}

function watchLimitError(path: string, cause: unknown): AppError {
  return AppError.create({
    code: 'Io',
    message: {
      key: 'error.watch.limit',
      fallback:
        'The system limit for file watchers was reached while watching {path}; changes are picked up on refresh instead.',
      params: { path },
    },
    details: { path, reason: 'watchLimit' },
    cause,
  });
}

let parcelModule: Promise<ParcelLike | null> | undefined;

/** Loads `@parcel/watcher` once; `null` when its native binding is unavailable. */
function loadParcel(): Promise<ParcelLike | null> {
  parcelModule ??= import('@parcel/watcher').then(
    (m): ParcelLike => ('default' in m && typeof m.default === 'object' ? m.default : m),
    () => null,
  );
  return parcelModule;
}

/**
 * Watches git directories and worktrees.
 *
 * Git dir (`watchGitDir`): shallow `fs.watch` on `gitDir`, `commonDir`, every directory under
 * `refs/`, `worktrees/` and its children, and `reftable/`; `objects/` and `logs/` are not
 * watched. Directories created or removed later are picked up by a rescan of that layout, which
 * only directory events trigger (loose ref and lock files come and go with every git write).
 *
 * Worktree (`watchWorktree`): `@parcel/watcher` with `.git` and `ignore` applied natively; with
 * the `'fs'` backend, recursive `fs.watch` on Windows and macOS and one shallow watcher per
 * non-ignored directory on Linux. On Linux, `@parcel/watcher` (inotify) watches a new directory
 * only after it saw its creation, so entries created in it before that (`mkdir -p a/b`, an
 * extracted archive, a checkout) raise no event, and such subdirectories are never watched. The
 * adapter therefore lists every directory parcel reports as created, reports its entries, and
 * covers subdirectories parcel has not confirmed with shallow `fs.watch` watchers
 * ({@link ShallowTree}). Any later parcel event in such a directory proves parcel watches it,
 * and the extra watcher is dropped.
 *
 * Batches are coalesced per watch (`coalesceMs`) and flagged `overflow` when the backend reports
 * lost events or a batch exceeds `maxBatchPaths`. When the OS refuses more watches (`ENOSPC`,
 * `EMFILE`), `backend` becomes `'none'`, a warning is logged and the call returns `Io` with
 * `details.reason: 'watchLimit'`; callers fall back to refresh on focus or interval.
 */
export class NodeFileWatcher implements FileWatcherPort {
  readonly #logger: Logger;
  readonly #preferBackend: 'parcel' | 'fs';
  readonly #coalesceMs: number;
  readonly #maxBatchPaths: number;
  readonly #maxWatchedDirs: number;
  readonly #parcelOverride: ParcelLike | null | undefined;
  readonly #fsWatch: FsWatchFn;
  readonly #platform: Platform;
  readonly #timers: TimerSource;
  #backend: WatcherBackend;

  constructor(logger: Logger, opts: NodeFileWatcherOptions = {}) {
    this.#logger = logger.child({ component: 'NodeFileWatcher' });
    this.#preferBackend = opts.preferBackend ?? 'parcel';
    this.#coalesceMs = opts.coalesceMs ?? 50;
    this.#maxBatchPaths = opts.maxBatchPaths ?? 10_000;
    this.#maxWatchedDirs = opts.maxWatchedDirs ?? 20_000;
    this.#parcelOverride = opts.parcel;
    this.#fsWatch = opts.fsWatch ?? liveFsWatch;
    const p = opts.platform ?? process.platform;
    this.#platform = p === 'win32' || p === 'darwin' ? p : 'linux';
    this.#timers = opts.timers ?? unrefTimers;
    this.#backend = this.#preferBackend;
  }

  /** The worktree mechanism in use; `'none'` after the OS refused watches. */
  get backend(): WatcherBackend {
    return this.#backend;
  }

  /**
   * @returns Err with `NotFound` when a directory does not exist, `Io` (`watchLimit`) when the
   * OS refuses, `Cancelled` when `o.signal` aborted before the watch started.
   */
  async watchGitDir(
    gitDir: string,
    commonDir: string,
    cb: (batch: WatchBatch) => void,
    o?: CallOptions,
  ): AsyncResult<Release> {
    if (isAborted(o)) return err(AppError.cancelled());
    for (const dir of new Set([gitDir, commonDir])) {
      if (!(await isDirectory(dir))) return err(fsError({ code: 'ENOENT' }, 'watch', dir));
    }
    const coalescer = new BatchCoalescer(
      cb,
      this.#timers,
      { windowMs: this.#coalesceMs, maxPaths: this.#maxBatchPaths },
      this.#logger,
    );
    let needsRescan = false;
    let rescanning: Promise<void> | undefined;
    // `truncated` while `refs/` holds more directories than can be watched: changes in the
    // unwatched ones would be missed, so every batch says "everything may have changed" instead.
    const refsState = { truncated: false };
    const scheduleRescan = (): void => {
      needsRescan = true;
      rescanning ??= rescan().finally(() => {
        rescanning = undefined;
      });
    };
    const set = new DirWatchSet(
      this.#fsWatch,
      (dir, eventType, filename) => {
        const path = eventPath(dir, filename);
        if (refsState.truncated) coalescer.markOverflow();
        else coalescer.add(path);
        if (eventType !== 'rename') return;
        // An entry appeared or vanished. The layout changes only when it is a directory (or
        // was a watched one); loose refs and `*.lock` files churn with every git write.
        if (filename === null || set.has(path)) scheduleRescan();
        else {
          void isDirectory(path).then((isDir) => {
            if (isDir && !set.has(path)) scheduleRescan();
          });
        }
      },
      (dir, e) => {
        this.#logger.debug('git dir watcher lost', { dir, error: e });
        scheduleRescan();
      },
      this.#logger,
    );
    const targets = async (): Promise<readonly string[]> => {
      const out = new Set<string>([gitDir, commonDir]);
      const refs = join(commonDir, 'refs');
      if (await isDirectory(refs)) {
        const limit = Math.min(maxRefDirs, this.#maxWatchedDirs);
        const walked = await walkDirs(refs, limit, () => false);
        for (const d of walked.dirs) out.add(d);
        if (walked.truncated && !refsState.truncated) {
          this.#logger.warn('too many loose ref directories to watch; reporting overflow', {
            gitDir,
            limit,
          });
        }
        refsState.truncated = walked.truncated;
      }
      const worktrees = join(commonDir, 'worktrees');
      if (await isDirectory(worktrees)) {
        out.add(worktrees);
        for (const d of await subdirectories(worktrees)) out.add(d);
      }
      const reftable = join(commonDir, 'reftable');
      if (await isDirectory(reftable)) out.add(reftable);
      return [...out];
    };
    const apply = (wanted: readonly string[]): void => {
      const keep = new Set(wanted);
      for (const d of set.dirs()) if (!keep.has(d)) set.remove(d);
      // A directory that vanished since the walk is simply skipped (`add` returns false).
      for (const d of wanted) set.add(d);
    };
    const rescan = async (): Promise<void> => {
      while (needsRescan) {
        needsRescan = false;
        const wanted = await targets();
        try {
          apply(wanted);
        } catch (e: unknown) {
          if (isWatchLimitError(e)) this.#degrade(gitDir, e);
          else this.#logger.warn('could not watch a git directory', { gitDir, error: e });
          coalescer.markOverflow();
          return;
        }
      }
    };
    try {
      apply(await targets());
    } catch (e: unknown) {
      set.close();
      coalescer.dispose();
      if (isWatchLimitError(e)) {
        this.#degrade(gitDir, e);
        return err(watchLimitError(gitDir, e));
      }
      return err(fsError(e, 'watch', gitDir));
    }
    if (isAborted(o)) {
      set.close();
      coalescer.dispose();
      return err(AppError.cancelled());
    }
    if (refsState.truncated) coalescer.markOverflow();
    return ok(
      onceRelease(() => {
        set.close();
        coalescer.dispose();
      }),
    );
  }

  /**
   * @returns Err with `NotFound` when `root` does not exist, `Io` (`watchLimit`) when the OS
   * refuses, `Cancelled` when `o.signal` aborted before the watch started.
   */
  async watchWorktree(
    root: string,
    opts: { readonly ignore: readonly string[] },
    cb: (batch: WatchBatch) => void,
    o?: CallOptions,
  ): AsyncResult<Release> {
    if (isAborted(o)) return err(AppError.cancelled());
    if (!(await isDirectory(root))) return err(fsError({ code: 'ENOENT' }, 'watch', root));
    const ignore = ['.git', ...opts.ignore];
    const coalescer = new BatchCoalescer(
      cb,
      this.#timers,
      { windowMs: this.#coalesceMs, maxPaths: this.#maxBatchPaths },
      this.#logger,
    );
    const matcher = compileIgnore(ignore);
    const isIgnored = (path: string): boolean => {
      const rel = relative(root, path);
      return rel !== '' && matcher.ignores(sep === '\\' ? rel.replace(/\\/g, '/') : rel);
    };
    const parcel = this.#preferBackend === 'parcel' ? await this.#parcel() : null;
    const started =
      parcel === null
        ? await this.#watchWorktreeFs(root, isIgnored, coalescer)
        : await this.#watchWorktreeParcel(parcel, root, ignore, isIgnored, coalescer);
    if (!started.ok) {
      coalescer.dispose();
      return started;
    }
    if (isAborted(o)) {
      started.value.release();
      return err(AppError.cancelled());
    }
    return ok(
      onceRelease(() => {
        started.value.release();
        coalescer.dispose();
      }),
    );
  }

  async #parcel(): Promise<ParcelLike | null> {
    const parcel = this.#parcelOverride === undefined ? await loadParcel() : this.#parcelOverride;
    if (parcel === null && this.#backend === 'parcel') {
      this.#logger.warn('@parcel/watcher is unavailable; using fs.watch for worktrees');
      this.#backend = 'fs';
    }
    return parcel;
  }

  async #watchWorktreeParcel(
    parcel: ParcelLike,
    root: string,
    ignore: readonly string[],
    isIgnored: (path: string) => boolean,
    coalescer: BatchCoalescer,
  ): AsyncResult<Release> {
    let active = true;
    // Only inotify watches new directories one by one; FSEvents and ReadDirectoryChangesW are
    // recursive in the kernel and have no such gap.
    const cover =
      this.#platform === 'linux' ? this.#parcelCover(root, isIgnored, coalescer) : undefined;
    try {
      const subscription = await parcel.subscribe(
        root,
        (error, events) => {
          if (!active) return;
          if (error !== null) {
            // The native backends report dropped events (queue overflow) as errors.
            this.#logger.debug('worktree watcher reported an error', { root, error });
            coalescer.markOverflow();
            return;
          }
          for (const e of events) {
            coalescer.add(e.path);
            cover?.observe(e);
          }
        },
        { ignore: [...ignore] },
      );
      return ok(
        onceRelease(() => {
          active = false;
          cover?.close();
          subscription.unsubscribe().catch((e: unknown) => {
            this.#logger.debug('unsubscribing the worktree watcher failed', { root, error: e });
          });
        }),
      );
    } catch (e: unknown) {
      active = false;
      cover?.close();
      if (isWatchLimitError(e)) {
        this.#degrade(root, e);
        return err(watchLimitError(root, e));
      }
      return err(fsError(e, 'watch', root));
    }
  }

  async #watchWorktreeFs(
    root: string,
    isIgnored: (path: string) => boolean,
    coalescer: BatchCoalescer,
  ): AsyncResult<Release> {
    const failed = (e: unknown): Awaited<AsyncResult<Release>> => {
      if (isWatchLimitError(e)) {
        this.#degrade(root, e);
        return err(watchLimitError(root, e));
      }
      return err(fsError(e, 'watch', root));
    };
    if (this.#platform !== 'linux') {
      const set = new DirWatchSet(
        this.#fsWatch,
        (dir, _eventType, filename) => {
          const path = eventPath(dir, filename);
          if (!isIgnored(path)) coalescer.add(path);
        },
        (dir, e) => {
          this.#logger.debug('worktree directory watcher lost', { dir, error: e });
        },
        this.#logger,
      );
      try {
        set.add(root, true);
      } catch (e: unknown) {
        set.close();
        return failed(e);
      }
      return ok(
        onceRelease(() => {
          set.close();
        }),
      );
    }
    const tree = this.#shallowTree(root, isIgnored, coalescer);
    try {
      await tree.addTree(root, { report: false });
    } catch (e: unknown) {
      tree.close();
      return failed(e);
    }
    return ok(
      onceRelease(() => {
        tree.close();
      }),
    );
  }

  /** Shallow watchers for worktree directories, reporting into `coalescer`. */
  #shallowTree(
    root: string,
    isIgnored: (path: string) => boolean,
    coalescer: BatchCoalescer,
  ): ShallowTree {
    return new ShallowTree({
      fsWatch: this.#fsWatch,
      isIgnored,
      maxDirs: this.#maxWatchedDirs,
      onPath: (path) => {
        coalescer.add(path);
      },
      onOverflow: () => {
        coalescer.markOverflow();
      },
      onError: (path, e) => {
        if (isWatchLimitError(e)) this.#degrade(root, e);
        else this.#logger.warn('could not watch a new directory', { path, error: e });
        coalescer.markOverflow();
      },
      logger: this.#logger,
    });
  }

  /**
   * Covers what `@parcel/watcher` on inotify misses (see the class comment). `observe` takes
   * every parcel event:
   * - an event at `p` proves parcel watches `dirname(p)`, and a create of `p` that it watches
   *   `p` (parcel adds the watch before it reports the create): such directories are confirmed
   *   and lose their extra watcher;
   * - a created path is listed (when it is a directory): its entries are reported, and its
   *   subdirectories that are not confirmed get shallow watchers, recursively;
   * - a deleted path drops the extra watchers in its subtree.
   * Confirmations that arrive while a listing is in flight are remembered until no listing is
   * left, so a directory parcel reports a moment after its parent's listing is not covered twice.
   */
  #parcelCover(
    root: string,
    isIgnored: (path: string) => boolean,
    coalescer: BatchCoalescer,
  ): { observe(e: ParcelEventLike): void; close(): void } {
    const tree = this.#shallowTree(root, isIgnored, coalescer);
    const confirmed = new Set<string>();
    let listing = 0;
    const confirm = (dir: string): void => {
      tree.remove(dir);
      if (listing > 0) confirmed.add(dir);
    };
    const list = async (dir: string): Promise<void> => {
      listing++;
      try {
        await tree.addTree(dir, {
          report: true,
          rootWatched: true,
          skip: (d) => confirmed.has(d),
        });
      } catch (e: unknown) {
        if (isWatchLimitError(e)) this.#degrade(root, e);
        else this.#logger.warn('could not watch a new directory', { path: dir, error: e });
        coalescer.markOverflow();
      } finally {
        if (--listing === 0) confirmed.clear();
      }
    };
    return {
      observe: (e) => {
        confirm(dirname(e.path));
        if (e.type === 'delete') tree.removeTree(e.path);
        else if (e.type !== 'update') {
          confirm(e.path);
          void list(e.path);
        }
      },
      close: () => {
        tree.close();
      },
    };
  }

  #degrade(path: string, e: unknown): void {
    const code = errnoCode(e);
    if (this.#backend !== 'none') {
      this.#logger.warn(
        'file watching is degraded: the OS refused more watches (on Linux raise fs.inotify.max_user_watches)',
        { path, errno: code, error: e },
      );
    }
    this.#backend = 'none';
  }
}

/** Reads the signal through a call, so narrowing from an earlier check does not survive an await. */
function isAborted(o: CallOptions | undefined): boolean {
  return o?.signal?.aborted === true;
}

function onceRelease(fn: () => void): Release {
  let done = false;
  return {
    release: () => {
      if (done) return;
      done = true;
      fn();
    },
  };
}
