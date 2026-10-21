/**
 * A tree of shallow (non-recursive) `fs.watch` watchers that follows directories as they appear,
 * used by the Linux `'fs'` worktree backend and to cover directories `@parcel/watcher` missed.
 *
 * Every directory is watched *before* it is listed, so nothing created in it can fall between
 * the listing and the watch: an entry is either in the listing or raises an event. Directories
 * that appear at runtime are adopted the same way, and their entries are reported as changed,
 * because files written into them before their watch existed raised no event.
 */
import { readdir, stat } from 'node:fs/promises';
import { join, sep } from 'node:path';

import type { Logger } from '@git-averse/kernel';

import { DirWatchSet, eventPath, type FsWatchFn } from './fs-watch.js';

/** Options of {@link ShallowTree}. */
export interface ShallowTreeOptions {
  readonly fsWatch: FsWatchFn;
  /** True for paths (absolute) that must be neither watched nor reported. */
  readonly isIgnored: (path: string) => boolean;
  /** Directories watched at most; beyond it `onOverflow` is called instead. */
  readonly maxDirs: number;
  /** A changed path: from an `fs.watch` event, or an entry of a newly adopted directory. */
  readonly onPath: (path: string) => void;
  /** Some directories are not watched because of `maxDirs`. */
  readonly onOverflow: () => void;
  /** Watching a directory that appeared at runtime failed with this OS error. */
  readonly onError: (path: string, e: unknown) => void;
  readonly logger: Logger;
}

/** Options of {@link ShallowTree.addTree}. */
export interface AddTreeOptions {
  /** Report every entry found (they are new, so their creation may have raised no event). */
  readonly report: boolean;
  /** `root` is watched by someone else: list it, but watch only the directories below it. */
  readonly rootWatched?: boolean;
  /** Directories (below `root`) to leave out together with their subtree. */
  readonly skip?: (dir: string) => boolean;
}

/** See the module comment. */
export class ShallowTree {
  readonly #opts: ShallowTreeOptions;
  readonly #set: DirWatchSet;
  #closed = false;

  constructor(opts: ShallowTreeOptions) {
    this.#opts = opts;
    this.#set = new DirWatchSet(
      opts.fsWatch,
      (dir, eventType, filename) => {
        const path = eventPath(dir, filename);
        if (opts.isIgnored(path)) return;
        opts.onPath(path);
        if (eventType === 'rename' && path !== dir) this.#entryRenamed(path);
      },
      (dir, e) => {
        opts.logger.debug('directory watcher lost', { dir, error: e });
      },
      opts.logger,
    );
  }

  get size(): number {
    return this.#set.size;
  }

  has(dir: string): boolean {
    return this.#set.has(dir);
  }

  dirs(): readonly string[] {
    return this.#set.dirs();
  }

  /** Stops watching `dir` alone (directories below it stay watched). */
  remove(dir: string): void {
    this.#set.remove(dir);
  }

  /** Stops watching `dir` and every watched directory below it. */
  removeTree(dir: string): void {
    if (this.#set.size === 0) return;
    const prefix = dir + sep;
    for (const d of this.#set.dirs()) if (d === dir || d.startsWith(prefix)) this.#set.remove(d);
  }

  /**
   * Watches `root` and every non-ignored directory below it, breadth first, each one before it
   * is listed. Already watched directories are left as they are (with their subtree).
   *
   * Throws the OS error of a refused watch (for example `ENOSPC`); directories that vanish
   * meanwhile are skipped.
   */
  async addTree(root: string, o: AddTreeOptions): Promise<void> {
    const { isIgnored, maxDirs } = this.#opts;
    const queue = [root];
    // The array iterator sees elements pushed while iterating, so this is a breadth-first queue.
    for (const dir of queue) {
      if (this.#closed) return;
      const isRoot = dir === root;
      // Checked when the directory is reached, not when it is queued: it may be skipped by now.
      if (!isRoot && o.skip?.(dir) === true) continue;
      if (!isRoot || o.rootWatched !== true) {
        if (this.#set.has(dir)) continue;
        if (this.#set.size >= maxDirs) {
          this.#opts.logger.warn('too many directories to watch; reporting overflow', {
            dir,
            limit: maxDirs,
          });
          this.#opts.onOverflow();
          return;
        }
        if (!this.#set.add(dir)) continue;
      }
      let entries;
      try {
        entries = await readdir(dir, { withFileTypes: true });
      } catch {
        // Vanished or not a directory (a file event): nothing below it to watch.
        continue;
      }
      for (const e of entries) {
        const path = join(dir, e.name);
        if (isIgnored(path)) continue;
        if (o.report) this.#opts.onPath(path);
        if (e.isDirectory()) queue.push(path);
      }
    }
  }

  /** Closes every watcher and stops pending tree walks; idempotent. */
  close(): void {
    this.#closed = true;
    this.#set.close();
  }

  /** An entry appeared or vanished in a watched directory. */
  #entryRenamed(path: string): void {
    stat(path).then(
      (st) => {
        if (!st.isDirectory() || this.#set.has(path)) return;
        this.addTree(path, { report: true }).catch((e: unknown) => {
          this.#opts.onError(path, e);
        });
      },
      () => {
        // Gone: drop the watchers of a removed or renamed directory.
        this.removeTree(path);
      },
    );
  }
}
