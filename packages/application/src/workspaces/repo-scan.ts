/**
 * Finding repositories on disk: single-path detection (is this folder a repository, which
 * repository contains it) and the synced-folder scan (F-030).
 */
import { abortReason, err, ok, type CallOptions, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import { fail } from './internal/errors.js';
import { joinName, parentOf } from './internal/paths.js';

/** A work tree (`.git` entry) or a bare repository. */
export type RepoKind = 'worktree' | 'bare';

/**
 * Whether `path` is the root of a repository: it contains a `.git` entry (directory, or file
 * for linked work trees and submodules), or it looks bare (`HEAD`, `objects/`, `refs/`).
 *
 * @returns `null` when it is not (also for a file or a missing path); Err `Io`/`Cancelled`
 *   from the file system.
 */
export async function detectRepository(
  fs: FileSystemPort,
  path: string,
  o?: CallOptions,
): Promise<Result<RepoKind | null>> {
  const dir = await fs.stat(path, o);
  if (!dir.ok) return dir;
  if (dir.value?.kind !== 'directory') return ok(null);
  const dotGit = await fs.stat(joinName(path, '.git'), o);
  if (!dotGit.ok) return dotGit;
  if (dotGit.value !== null) return ok('worktree');
  const head = await fs.stat(joinName(path, 'HEAD'), o);
  if (!head.ok) return head;
  if (head.value?.kind !== 'file') return ok(null);
  const objects = await fs.stat(joinName(path, 'objects'), o);
  if (!objects.ok) return objects;
  if (objects.value?.kind !== 'directory') return ok(null);
  const refs = await fs.stat(joinName(path, 'refs'), o);
  if (!refs.ok) return refs;
  return ok(refs.value?.kind === 'directory' ? 'bare' : null);
}

/** Most parent directories examined by {@link findRepositoryRoot}. */
export const MAX_ROOT_SEARCH_DEPTH = 8;

/**
 * The repository containing `folder` (the folder itself, else the nearest ancestor within
 * {@link MAX_ROOT_SEARCH_DEPTH} levels): multi-root workspaces often list sub-folders of one
 * repository.
 *
 * @returns Err `NotFound` when `folder` does not exist, `NotARepository` when no repository is
 *   found.
 */
export async function findRepositoryRoot(
  fs: FileSystemPort,
  folder: string,
  o?: CallOptions,
): Promise<Result<{ readonly path: string; readonly kind: RepoKind }>> {
  const exists = await fs.stat(folder, o);
  if (!exists.ok) return exists;
  if (exists.value === null) {
    return err(
      fail('NotFound', 'path.missing', 'The folder {path} does not exist.', { path: folder }),
    );
  }
  let current: string | undefined = folder;
  for (let up = 0; current !== undefined && up <= MAX_ROOT_SEARCH_DEPTH; up++) {
    const kind = await detectRepository(fs, current, o);
    if (!kind.ok) return kind;
    if (kind.value !== null) return ok({ path: current, kind: kind.value });
    current = parentOf(current);
  }
  return err(
    fail('NotARepository', 'path.notRepository', 'The folder {path} is not in a repository.', {
      path: folder,
    }),
  );
}

/** Options of {@link scanForRepositories}. */
export interface ScanOptions extends CallOptions {
  /** Directory levels below the root that are searched (the root is level 0; default 4). */
  readonly maxDepth?: number;
  /** Stop after this many repositories (default 2000); `truncated` is then set. */
  readonly maxRepos?: number;
  /** Also descend into directories starting with `.` (default false). */
  readonly includeHidden?: boolean;
  /** Stop after reading this many directories (default 20000); `truncated` is then set. */
  readonly maxDirectories?: number;
}

/** One repository found by a scan. */
export interface FoundRepo {
  readonly path: string;
  readonly kind: RepoKind;
}

/** What a scan found. */
export interface ScanResult {
  /** Breadth-first, names in code-unit order: the same tree always gives the same list. */
  readonly repos: readonly FoundRepo[];
  /** The scan stopped early at `maxRepos` or `maxDirectories`. */
  readonly truncated: boolean;
  /** Directories that could not be read (permissions, races) and were skipped. */
  readonly unreadable: number;
}

/** Directories never searched. */
const skippedNames: ReadonlySet<string> = new Set(['node_modules', '.git']);
const bareNames = ['HEAD', 'objects', 'refs'];

/**
 * Scans `root` for repositories. A repository is never searched further (no nested repositories,
 * submodules or linked work trees below it), symbolic links are not followed (a link to a
 * repository is listed, nothing below a link is searched), `node_modules` and, by default,
 * hidden directories are skipped.
 *
 * @returns Err `NotFound` / `Io` when the root itself cannot be read, `Cancelled` / `Timeout`
 *   when aborted, `InvalidArgument` for a bad limit.
 */
export async function scanForRepositories(
  fs: FileSystemPort,
  root: string,
  opts: ScanOptions = {},
): Promise<Result<ScanResult>> {
  const maxDepth = opts.maxDepth ?? 4;
  const maxRepos = opts.maxRepos ?? 2000;
  const maxDirectories = opts.maxDirectories ?? 20_000;
  if (!Number.isSafeInteger(maxDepth) || maxDepth < 0 || maxDepth > 32) {
    return err(fail('InvalidArgument', 'scan.depth', 'The scan depth must be between 0 and 32.'));
  }
  if (!Number.isSafeInteger(maxRepos) || maxRepos < 1) {
    return err(fail('InvalidArgument', 'scan.limit', 'The repository limit must be at least 1.'));
  }
  if (!Number.isSafeInteger(maxDirectories) || maxDirectories < 1) {
    return err(
      fail('InvalidArgument', 'scan.directories', 'The directory limit must be at least 1.'),
    );
  }
  const rootStat = await fs.stat(root, opts);
  if (!rootStat.ok) return rootStat;
  if (rootStat.value?.kind !== 'directory') {
    return err(
      rootStat.value === null
        ? fail('NotFound', 'path.missing', 'The folder {path} does not exist.', { path: root })
        : fail('InvalidArgument', 'path.notDirectory', 'The path {path} is not a folder.', {
            path: root,
          }),
    );
  }
  const repos: FoundRepo[] = [];
  let unreadable = 0;
  let truncated = false;
  let visited = 0;
  let level: string[] = [root];
  for (let depth = 0; level.length > 0 && depth <= maxDepth; depth++) {
    const next: string[] = [];
    for (const dir of level) {
      if (opts.signal?.aborted === true) return err(abortReason(opts.signal));
      if (visited >= maxDirectories) return ok({ repos, truncated: true, unreadable });
      visited++;
      const listing = await fs.readDir(dir, opts);
      if (!listing.ok) {
        if (listing.error.code === 'Cancelled' || listing.error.code === 'Timeout') return listing;
        if (dir === root) return listing;
        unreadable++;
        continue;
      }
      const names = new Set(listing.value.map((e) => e.name));
      const kind: RepoKind | null = names.has('.git')
        ? 'worktree'
        : bareNames.every((n) => names.has(n))
          ? 'bare'
          : null;
      if (kind !== null) {
        if (kind === 'bare') {
          // `HEAD`, `objects` and `refs` could be ordinary names; require the right entry kinds.
          const ok3 = bareNames.every((n) => {
            const k = listing.value.find((e) => e.name === n)?.kind;
            return n === 'HEAD' ? k === 'file' : k === 'directory';
          });
          if (!ok3) {
            queueChildren(listing.value, dir, next, opts.includeHidden === true);
            continue;
          }
        }
        if (repos.length >= maxRepos) {
          truncated = true;
          return ok({ repos, truncated, unreadable });
        }
        repos.push({ path: dir, kind });
        continue;
      }
      // Symbolic links to repositories are listed (not followed any further).
      const links = listing.value
        .filter((e) => e.kind === 'symlink' && wantedName(e.name, opts.includeHidden === true))
        .sort(byName);
      for (const link of links) {
        const target = joinName(dir, link.name);
        const detected = await detectRepository(fs, target, opts);
        if (!detected.ok) {
          if (detected.error.code === 'Cancelled' || detected.error.code === 'Timeout')
            return detected;
          unreadable++;
          continue;
        }
        if (detected.value === null) continue;
        if (repos.length >= maxRepos) {
          return ok({ repos, truncated: true, unreadable });
        }
        repos.push({ path: target, kind: detected.value });
      }
      queueChildren(listing.value, dir, next, opts.includeHidden === true);
    }
    level = next;
  }
  return ok({ repos, truncated, unreadable });
}

function wantedName(name: string, includeHidden: boolean): boolean {
  if (skippedNames.has(name)) return false;
  return includeHidden || !name.startsWith('.');
}

const byName = (a: { readonly name: string }, b: { readonly name: string }): number =>
  a.name < b.name ? -1 : a.name > b.name ? 1 : 0;

function queueChildren(
  entries: readonly { readonly name: string; readonly kind: string }[],
  dir: string,
  into: string[],
  includeHidden: boolean,
): void {
  for (const e of [...entries].sort(byName)) {
    if (e.kind === 'directory' && wantedName(e.name, includeHidden))
      into.push(joinName(dir, e.name));
  }
}
