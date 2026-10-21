/**
 * `UndoBackupStrategy`: stores the dirty worktree files a command is about to discard as a
 * backup commit (Strategy; architecture.md §13).
 */
import {
  joinRepoPath,
  parseRepoRelativePath,
  type Oid,
  type RepoPath,
  type RepoRelativePath,
  type StatusEntry,
  type TreeEntry,
} from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { FileSystemPort, Pathspec } from '@git-averse/ports';

import { abortedResult } from './internal/abort.js';
import { fail } from './internal/support.js';
import type { CommandContext } from './types.js';

/** Options of {@link UndoBackupStrategy.capture}. */
export interface BackupOptions {
  /** Also back up ignored files (when the command removes ignored files, e.g. `clean -x`). */
  readonly includeIgnored: boolean;
  /** Size cap: above it no backup is taken (and the snapshot carries a warning). */
  readonly maxBytes: number;
}

/** Outcome of {@link UndoBackupStrategy.captureDetailed}. */
export type BackupOutcome =
  | { readonly kind: 'clean' }
  /** `bytes`: what the walk had summed when it stopped (above `maxBytes`), not the full size. */
  | { readonly kind: 'tooLarge'; readonly bytes: number; readonly maxBytes: number }
  | {
      readonly kind: 'captured';
      readonly commit: Oid;
      readonly paths: readonly string[];
      readonly bytes: number;
      /** Dirty paths that could not be read (non-UTF-8 names, vanished files). */
      readonly skipped: readonly string[];
    };

interface SizedFile {
  readonly path: RepoRelativePath;
  readonly size: number;
  readonly mode: number;
}

/** Running total of the sizes found; the walk stops once it passes `max`. */
interface SizeBudget {
  bytes: number;
  readonly max: number;
}

const exceeded = (b: SizeBudget): boolean => b.bytes > b.max;

interface FileBlob {
  readonly path: string;
  readonly oid: Oid;
  readonly mode: string;
}

interface DirNode {
  readonly files: Map<string, FileBlob>;
  readonly dirs: Map<string, DirNode>;
}

/** True when the worktree file exists and differs from HEAD (staged, unstaged or untracked). */
function isDirtyFile(e: StatusEntry): boolean {
  if (e.worktree === 'D' || (e.index === 'D' && e.worktree === '.')) return false;
  if (e.modes.worktree === '160000' || e.modes.index === '160000') return false;
  return e.index !== '.' || e.worktree !== '.';
}

/**
 * Captures dirty files under the given paths into a commit (no ref points at it; the snapshot
 * commit lists it as a parent, which keeps it reachable through `gc`).
 *
 * Deviation from the plan's "temporary index + `add -A`": `WorkingTreePort.stage` cannot target
 * another index file, so the files are read through `FileSystemPort`, stored with
 * `hash-object -w` and assembled with `mktree` + `commit-tree`. The result is the same commit a
 * temporary index would give for these paths, with two limitations: symbolic links are stored
 * as the content they point to, and only the executable bit of the mode is kept.
 */
export class UndoBackupStrategy {
  readonly #fs: FileSystemPort;

  constructor(fs: FileSystemPort) {
    this.#fs = fs;
  }

  /**
   * @returns the backup commit, or `null` when nothing under `paths` is dirty or the dirty files
   * exceed `maxBytes`; Err from the status, file system or object ports, `Cancelled` on abort.
   */
  async capture(
    ctx: CommandContext,
    paths: readonly Pathspec[],
    opts: BackupOptions,
  ): AsyncResult<Oid | null> {
    const r = await this.captureDetailed(ctx, paths, opts);
    if (!r.ok) return r;
    return ok(r.value.kind === 'captured' ? r.value.commit : null);
  }

  /** Like {@link capture}, reporting why no backup was taken and what was captured. */
  async captureDetailed(
    ctx: CommandContext,
    paths: readonly Pathspec[],
    opts: BackupOptions,
  ): AsyncResult<BackupOutcome> {
    const repo = ctx.session.info;
    const root = repo.worktree;
    if (root === null || paths.length === 0) return ok({ kind: 'clean' });
    const o = { signal: ctx.signal };
    const status = await ctx.engine.status.status(
      repo,
      { untracked: 'all', ignored: opts.includeIgnored, paths: [...paths] },
      o,
    );
    if (!status.ok) return status;
    const dirty = status.value.entries.filter(
      (e) => isDirtyFile(e) && (opts.includeIgnored || e.worktree !== '!'),
    );
    if (dirty.length === 0) return ok({ kind: 'clean' });

    const skipped: string[] = [];
    const sized: SizedFile[] = [];
    const budget: SizeBudget = { bytes: 0, max: opts.maxBytes };
    for (const entry of dirty) {
      if (ctx.signal.aborted) return abortedResult(ctx.signal);
      if (entry.pathLossy) {
        skipped.push(entry.path);
        continue;
      }
      const r = await this.#collectFiles(
        ctx,
        root,
        entry.path.replace(/\/+$/, ''),
        sized,
        skipped,
        budget,
      );
      if (!r.ok) return r;
      // Over the cap: stop walking (an ignored `node_modules` can hold a million files).
      if (exceeded(budget)) {
        return ok({ kind: 'tooLarge', bytes: budget.bytes, maxBytes: opts.maxBytes });
      }
    }
    const bytes = budget.bytes;
    if (sized.length === 0) return ok({ kind: 'clean' });

    const tree: DirNode = { files: new Map(), dirs: new Map() };
    for (const file of sized) {
      if (ctx.signal.aborted) return abortedResult(ctx.signal);
      const data = await this.#fs.readFile(joinRepoPath(root, file.path), o);
      if (!data.ok) {
        // A file removed between status and read is simply not dirty any more.
        if (data.error.code === 'NotFound') {
          skipped.push(file.path);
          continue;
        }
        return data;
      }
      const oid = await ctx.engine.refUpdate.hashObject(repo, data.value, { write: true }, o);
      if (!oid.ok) return oid;
      insert(tree, file.path, {
        path: file.path,
        oid: oid.value,
        mode: (file.mode & 0o111) !== 0 ? '100755' : '100644',
      });
    }
    const top = await this.#writeTree(ctx, tree);
    if (!top.ok) return top;
    const commit = await ctx.engine.refUpdate.commitTree(
      repo,
      top.value,
      [],
      'git-averse undo backup\n',
      o,
    );
    if (!commit.ok) return commit;
    const captured = [...collect(tree)].sort();
    return ok({ kind: 'captured', commit: commit.value, paths: captured, bytes, skipped });
  }

  /**
   * Adds the file at `path`, or every file below it when status reported a directory (an
   * untracked or ignored directory as a whole), until `budget` is exceeded. Nested repositories
   * (`.git`) and symbolic links inside directories are skipped.
   */
  async #collectFiles(
    ctx: CommandContext,
    root: RepoPath,
    path: string,
    out: SizedFile[],
    skipped: string[],
    budget: SizeBudget,
  ): AsyncResult<void> {
    const rel = parseRepoRelativePath(path);
    if (!rel.ok) {
      skipped.push(path);
      return ok(undefined);
    }
    const abs = joinRepoPath(root, rel.value);
    const st = await this.#fs.stat(abs, { signal: ctx.signal });
    if (!st.ok) return st;
    if (st.value?.kind === 'file') {
      out.push({ path: rel.value, size: st.value.size, mode: st.value.mode });
      budget.bytes += st.value.size;
      return ok(undefined);
    }
    if (st.value?.kind !== 'directory') {
      skipped.push(path);
      return ok(undefined);
    }
    const entries = await this.#fs.readDir(abs, { signal: ctx.signal });
    if (!entries.ok) return entries;
    for (const e of [...entries.value].sort((a, b) => (a.name < b.name ? -1 : 1))) {
      if (ctx.signal.aborted) return abortedResult(ctx.signal);
      if (exceeded(budget)) return ok(undefined);
      if (e.name === '.git' || e.kind === 'symlink') continue;
      const r = await this.#collectFiles(ctx, root, `${path}/${e.name}`, out, skipped, budget);
      if (!r.ok) return r;
    }
    return ok(undefined);
  }

  async #writeTree(ctx: CommandContext, node: DirNode): AsyncResult<Oid> {
    const entries: TreeEntry[] = [];
    for (const [name, dir] of node.dirs) {
      const sub = await this.#writeTree(ctx, dir);
      if (!sub.ok) return sub;
      const path = component(name);
      if (!path.ok) return path;
      entries.push({ path: path.value, mode: '040000', type: 'tree', oid: sub.value });
    }
    for (const [name, file] of node.files) {
      const path = component(name);
      if (!path.ok) return path;
      entries.push({ path: path.value, mode: file.mode, type: 'blob', oid: file.oid });
    }
    return ctx.engine.refUpdate.mktree(ctx.session.info, entries, { signal: ctx.signal });
  }
}

function component(name: string): Result<RepoRelativePath> {
  const p = parseRepoRelativePath(name);
  if (!p.ok || p.value.includes('/')) {
    return fail('InvalidArgument', 'backup.badName', 'A path component cannot be backed up.', {
      name,
    });
  }
  return p;
}

function insert(root: DirNode, path: string, blob: FileBlob): void {
  const parts = path.split('/');
  const last = parts.pop() ?? path;
  let node = root;
  for (const part of parts) {
    let next = node.dirs.get(part);
    if (next === undefined) {
      next = { files: new Map(), dirs: new Map() };
      node.dirs.set(part, next);
    }
    node = next;
  }
  node.files.set(last, blob);
}

function* collect(node: DirNode): Generator<string> {
  for (const f of node.files.values()) yield f.path;
  for (const d of node.dirs.values()) yield* collect(d);
}
