/** File watching port (architecture.md §8: `@parcel/watcher`, `fs.watch` or polling). */
import type { AsyncResult, CallOptions, Release } from '@git-averse/kernel';

/**
 * Changed paths, coalesced by the adapter. Paths are native absolute paths; `overflow` means
 * events were dropped and the consumer must treat everything under the watched roots as changed.
 */
export interface WatchBatch {
  readonly paths: readonly string[];
  readonly overflow: boolean;
}

/** Which mechanism the adapter uses; `'none'` watches nothing (callers fall back to polling refresh). */
export type WatcherBackend = 'parcel' | 'fs' | 'polling' | 'none';

/**
 * Watches repository directories. Callbacks run on the event loop and must not throw; releasing
 * the returned handle stops delivery (idempotent).
 */
export interface FileWatcherPort {
  /**
   * Watches a git directory and, when different, the common directory of a linked worktree.
   *
   * @returns Err with `NotFound` when a directory does not exist, `Io` when the OS refuses
   * (e.g. inotify limits), `Cancelled` when `o.signal` aborted before the watch started.
   */
  watchGitDir(
    gitDir: string,
    commonDir: string,
    cb: (batch: WatchBatch) => void,
    o?: CallOptions,
  ): AsyncResult<Release>;
  /**
   * Watches a worktree recursively. `ignore` holds glob patterns relative to `root` (the `.git`
   * directory is always ignored).
   */
  watchWorktree(
    root: string,
    opts: { readonly ignore: readonly string[] },
    cb: (batch: WatchBatch) => void,
    o?: CallOptions,
  ): AsyncResult<Release>;
  readonly backend: WatcherBackend;
}
