/**
 * The stale lock policy for killed network commands (architecture.md §12, "Stale
 * `index.lock`"): a lock file is removed only when it (a) did not exist before our spawn,
 * (b) lies in the scope of files the command could lock, (c) was modified after the spawn, and
 * (d) the command's process tree is gone (the caller runs the cleanup after the executor
 * reported the exit of the killed process group). Everything else is left for the user.
 */
import type { CallOptions, Logger } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

/** Where a command may leave `*.lock` files when killed. */
export interface LockScope {
  /** Lock files checked individually (absolute): `index.lock`, `packed-refs.lock`, ... */
  readonly files: readonly string[];
  /** Directories searched recursively for `*.lock` (absolute): `refs/remotes/origin`, ... */
  readonly dirs: readonly string[];
}

/** Bound on directory entries visited per scan (a repository with huge loose-ref trees). */
export const lockScanBudget = 20_000;

/** File-system timestamp slack (FAT/SMB round mtimes to 2 s). */
export const mtimeSlackMs = 2_000;

interface PathOps {
  join(...parts: string[]): string;
}

/** Every existing lock file in `scope` (bounded walk; unreadable directories are skipped). */
export async function scanLocks(
  fs: FileSystemPort,
  path: PathOps,
  scope: LockScope,
  o?: CallOptions,
): Promise<ReadonlySet<string>> {
  const found = new Set<string>();
  for (const f of scope.files) {
    if (await fs.exists(f, o)) found.add(f);
  }
  let budget = lockScanBudget;
  const stack = [...scope.dirs];
  while (stack.length > 0 && budget > 0) {
    const dir = stack.pop();
    if (dir === undefined) break;
    const entries = await fs.readDir(dir, o);
    if (!entries.ok) continue;
    for (const e of entries.value) {
      if (--budget <= 0) break;
      const full = path.join(dir, e.name);
      if (e.kind === 'directory') stack.push(full);
      else if (e.kind === 'file' && e.name.endsWith('.lock')) found.add(full);
    }
  }
  return found;
}

/**
 * Removes the locks that appeared since `before` and were written at or after `spawnedAt`
 * (ms, `ClockPort.now()` time). Never fails: problems are logged.
 *
 * @returns the removed paths.
 */
export async function removeNewLocks(
  fs: FileSystemPort,
  path: PathOps,
  logger: Logger,
  scope: LockScope,
  before: ReadonlySet<string>,
  spawnedAt: number,
): Promise<readonly string[]> {
  const after = await scanLocks(fs, path, scope);
  const removed: string[] = [];
  for (const lock of after) {
    if (before.has(lock)) continue;
    const st = await fs.stat(lock);
    if (!st.ok || st.value === null || st.value.mtimeMs < spawnedAt - mtimeSlackMs) continue;
    const r = await fs.remove(lock, { recursive: false });
    if (r.ok) {
      removed.push(lock);
      logger.warn('remote.lock.removed', { path: lock });
    } else {
      logger.warn('remote.lock.removeFailed', { path: lock, code: r.error.code });
    }
  }
  return removed;
}
