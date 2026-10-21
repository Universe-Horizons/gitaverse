/**
 * Thin seam over `fs.watch` plus a set of shallow directory watchers that can be adjusted at
 * runtime (directories appear and disappear under `refs/` and in worktrees).
 */
import { watch as nodeWatch } from 'node:fs';
import { join } from 'node:path';

import type { Logger } from '@git-averse/kernel';

import { errnoCode } from '../internal/node-errors.js';

/** The part of `fs.FSWatcher` the adapter uses. */
export interface FsWatcherLike {
  close(): void;
  on(event: 'error', listener: (e: unknown) => void): unknown;
}

/** Starts a watcher; throws like `fs.watch` (e.g. `ENOSPC` when inotify watches run out). */
export type FsWatchFn = (
  path: string,
  options: { readonly recursive: boolean },
  listener: (eventType: string, filename: string | null) => void,
) => FsWatcherLike;

export const liveFsWatch: FsWatchFn = (path, options, listener) =>
  nodeWatch(path, { persistent: true, recursive: options.recursive }, (eventType, filename) => {
    listener(eventType, filename);
  });

/** True for errors meaning "the OS ran out of watch resources" (inotify limits, fds). */
export function isWatchLimitError(e: unknown): boolean {
  const code = errnoCode(e);
  if (code === 'ENOSPC' || code === 'EMFILE' || code === 'ENFILE') return true;
  const message = e instanceof Error ? e.message : '';
  return /no space left on device|max_user_watches|too many open files|ENOSPC/i.test(message);
}

/** One event from a shallow watcher: the watched directory and the entry name (if known). */
export type DirEvent = (dir: string, eventType: string, filename: string | null) => void;

/**
 * A set of non-recursive watchers keyed by directory. `add` throws the OS error so callers can
 * detect resource limits; a watcher whose directory vanished is removed silently.
 */
export class DirWatchSet {
  readonly #watchFn: FsWatchFn;
  readonly #onEvent: DirEvent;
  readonly #onLost: (dir: string, e: unknown) => void;
  readonly #logger: Logger;
  readonly #watchers = new Map<string, FsWatcherLike>();
  #closed = false;

  constructor(
    watchFn: FsWatchFn,
    onEvent: DirEvent,
    onLost: (dir: string, e: unknown) => void,
    logger: Logger,
  ) {
    this.#watchFn = watchFn;
    this.#onEvent = onEvent;
    this.#onLost = onLost;
    this.#logger = logger;
  }

  get size(): number {
    return this.#watchers.size;
  }

  has(dir: string): boolean {
    return this.#watchers.has(dir);
  }

  dirs(): readonly string[] {
    return [...this.#watchers.keys()];
  }

  /**
   * Watches `dir` (no-op when already watched or closed).
   *
   * @returns false when the directory no longer exists; throws other OS errors.
   */
  add(dir: string, recursive = false): boolean {
    if (this.#closed || this.#watchers.has(dir)) return true;
    let watcher: FsWatcherLike;
    try {
      watcher = this.#watchFn(dir, { recursive }, (eventType, filename) => {
        if (!this.#closed) this.#onEvent(dir, eventType, filename);
      });
    } catch (e: unknown) {
      const code = errnoCode(e);
      if (code === 'ENOENT' || code === 'ENOTDIR') return false;
      throw e;
    }
    watcher.on('error', (e: unknown) => {
      this.remove(dir);
      if (!this.#closed) this.#onLost(dir, e);
    });
    this.#watchers.set(dir, watcher);
    return true;
  }

  remove(dir: string): void {
    const w = this.#watchers.get(dir);
    if (w === undefined) return;
    this.#watchers.delete(dir);
    try {
      w.close();
    } catch (e: unknown) {
      this.#logger.debug('closing a directory watcher failed', { dir, error: e });
    }
  }

  /** Closes every watcher; idempotent. */
  close(): void {
    this.#closed = true;
    for (const dir of [...this.#watchers.keys()]) this.remove(dir);
  }
}

/** `join` that tolerates a null filename (the event concerns the directory itself). */
export function eventPath(dir: string, filename: string | null): string {
  return filename === null || filename === '' ? dir : join(dir, filename);
}
