/**
 * Minimal Node adapters for the session integration tests.
 *
 * Application tests may not import `@git-averse/adapter-node` (package boundaries: only the test
 * packages are allowed besides kernel/domain/ports), so these small, test-only implementations
 * of `ClockPort`, `FileSystemPort` and `FileWatcherPort` stand in for it. The watcher uses
 * shallow `fs.watch` per directory (recursive `fs.watch` is unavailable on Linux before Node 20),
 * mirroring the adapter's git-dir layout: the common dir, `refs/**`, `worktrees/*`,
 * `reftable/`, and every non-`.git` directory of a worktree.
 */
import { watch, type FSWatcher } from 'node:fs';
import { readdir, readFile, realpath, rename, rm, mkdir, stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { AppError, err, ok, type AsyncResult, type Release } from '@git-averse/kernel';
import type {
  ClockPort,
  DirEntry,
  FileStat,
  FileSystemPort,
  FileWatcherPort,
  WatchBatch,
} from '@git-averse/ports';

/** Real-time clock. */
export const realClock: ClockPort = {
  now: () => Date.now(),
  monotonic: () => performance.now(),
  setTimeout: (fn, ms) => {
    const h = setTimeout(fn, ms);
    return {
      release: () => {
        clearTimeout(h);
      },
    };
  },
  setInterval: (fn, ms) => {
    const h = setInterval(fn, ms);
    return {
      release: () => {
        clearInterval(h);
      },
    };
  },
};

function fsError(e: unknown, path: string): AppError {
  const code = typeof e === 'object' && e !== null && 'code' in e ? String(e.code) : 'EIO';
  return AppError.create({
    code: code === 'ENOENT' ? 'NotFound' : 'Io',
    message: { key: 'test.fs', fallback: 'fs failure' },
    details: { path, osCode: code },
  });
}

async function attempt<T>(path: string, fn: () => Promise<T>): AsyncResult<T> {
  try {
    return ok(await fn());
  } catch (e: unknown) {
    return err(fsError(e, path));
  }
}

/** The `FileSystemPort` subset the session uses, over `node:fs/promises`. */
export const nodeFs: FileSystemPort = {
  readFile: (p) => attempt(p, async () => new Uint8Array(await readFile(p))),
  readText: (p) => attempt(p, () => readFile(p, 'utf8')),
  writeFileAtomic: (p, data) =>
    attempt(p, async () => {
      await writeFile(`${p}.tmp`, data);
      await rename(`${p}.tmp`, p);
    }),
  stat: (p) =>
    attempt(p, async (): Promise<FileStat | null> => {
      try {
        const s = await stat(p);
        return {
          kind: s.isDirectory() ? 'directory' : s.isFile() ? 'file' : 'other',
          size: s.size,
          mtimeMs: s.mtimeMs,
          mode: s.mode & 0o777,
        };
      } catch (e: unknown) {
        if (typeof e === 'object' && e !== null && 'code' in e && e.code === 'ENOENT') return null;
        throw e;
      }
    }),
  readDir: (p) =>
    attempt(p, async (): Promise<readonly DirEntry[]> =>
      (await readdir(p, { withFileTypes: true })).map((d) => ({
        name: d.name,
        kind: d.isDirectory()
          ? 'directory'
          : d.isFile()
            ? 'file'
            : d.isSymbolicLink()
              ? 'symlink'
              : 'other',
      })),
    ),
  mkdirp: (p) =>
    attempt(p, async () => {
      await mkdir(p, { recursive: true });
    }),
  remove: (p, o) => attempt(p, () => rm(p, { recursive: o.recursive, force: true })),
  realpath: (p) => attempt(p, () => realpath(p)),
  rename: (from, to) => attempt(from, () => rename(from, to)),
  exists: async (p) => {
    try {
      await stat(p);
      return true;
    } catch {
      return false;
    }
  },
};

/** Shallow per-directory watches with batch coalescing. */
class DirWatchSet {
  readonly #watchers = new Map<string, FSWatcher>();
  readonly #pending = new Set<string>();
  #timer: ReturnType<typeof setTimeout> | undefined;
  #closed = false;

  constructor(
    private readonly cb: (batch: WatchBatch) => void,
    private readonly onRename: () => void,
  ) {}

  add(dir: string): void {
    if (this.#closed || this.#watchers.has(dir)) return;
    try {
      const w = watch(dir, (event, filename) => {
        this.#pending.add(filename === null ? dir : join(dir, filename));
        if (event === 'rename') this.onRename();
        this.#timer ??= setTimeout(() => {
          this.#timer = undefined;
          const paths = [...this.#pending];
          this.#pending.clear();
          if (!this.#closed && paths.length > 0) this.cb({ paths, overflow: false });
        }, 30);
      });
      w.on('error', () => {
        this.#watchers.delete(dir);
      });
      this.#watchers.set(dir, w);
    } catch {
      // The directory vanished meanwhile.
    }
  }

  close(): void {
    this.#closed = true;
    if (this.#timer !== undefined) clearTimeout(this.#timer);
    for (const w of this.#watchers.values()) w.close();
    this.#watchers.clear();
  }
}

async function dirsUnder(root: string, skip: (name: string) => boolean): Promise<string[]> {
  const out = [root];
  let entries;
  try {
    entries = await readdir(root, { withFileTypes: true });
  } catch {
    return [];
  }
  for (const e of entries) {
    if (e.isDirectory() && !skip(e.name)) out.push(...(await dirsUnder(join(root, e.name), skip)));
  }
  return out;
}

/** A `FileWatcherPort` over shallow `fs.watch`; counts its git-dir watches. */
export class TestFileWatcher implements FileWatcherPort {
  readonly backend = 'fs' as const;
  gitDirWatches = 0;
  readonly gitDirRoots: string[] = [];

  async watchGitDir(
    gitDir: string,
    commonDir: string,
    cb: (batch: WatchBatch) => void,
  ): AsyncResult<Release> {
    this.gitDirWatches++;
    this.gitDirRoots.push(commonDir);
    const targets = async (): Promise<string[]> => [
      gitDir,
      commonDir,
      ...(await dirsUnder(join(commonDir, 'refs'), () => false)),
      ...(await dirsUnder(join(commonDir, 'worktrees'), () => false)),
      ...(await dirsUnder(join(commonDir, 'reftable'), () => false)),
    ];
    const set: DirWatchSet = new DirWatchSet(cb, () => {
      void targets().then((dirs) => {
        for (const d of dirs) set.add(d);
      });
    });
    for (const d of await targets()) set.add(d);
    return ok({
      release: () => {
        set.close();
      },
    });
  }

  async watchWorktree(
    root: string,
    _opts: { readonly ignore: readonly string[] },
    cb: (batch: WatchBatch) => void,
  ): AsyncResult<Release> {
    const scan = () => dirsUnder(root, (name) => name === '.git');
    const set: DirWatchSet = new DirWatchSet(
      (batch) => {
        const paths = batch.paths.filter((p) => !p.includes(join(root, '.git')));
        if (paths.length > 0) cb({ paths, overflow: false });
      },
      () => {
        void scan().then((dirs) => {
          for (const d of dirs) set.add(d);
        });
      },
    );
    for (const d of await scan()) set.add(d);
    return ok({
      release: () => {
        set.close();
      },
    });
  }
}
