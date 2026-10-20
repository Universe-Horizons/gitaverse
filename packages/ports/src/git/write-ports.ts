/**
 * Git write ports (architecture.md §5). Callers (the command pipeline) hold the repository write
 * lock and journal undo data before calling; ports do not lock, retry or journal themselves.
 *
 * Every method takes `o?: CallOptions` last and returns `AsyncResult`. Common failures, not
 * repeated per method: `IndexLocked` (another git process holds `index.lock`),
 * `OperationInProgress`, `HookRejected` (with the hook output in `details`), `InvalidArgument`
 * for names git refuses, `GitFailed` for unclassified errors, `Cancelled` / `Timeout`.
 *
 * Branch and tag names are full ref names (`refs/heads/x`, `refs/tags/v1`); engines return
 * `InvalidArgument` when a name is outside the expected namespace.
 */
import type {
  HeadState,
  Identity,
  Oid,
  Ref,
  RefName,
  RepoPath,
  RepoRelativePath,
  RepositoryInfo,
  Revspec,
  SignatureStatus,
  StashRef,
  Submodule,
  TreeEntry,
  Worktree,
} from '@git-averse/domain';
import type { AsyncResult, CallOptions } from '@git-averse/kernel';

import type { Pathspec } from './queries.js';

/** Paths to act on, or every path. */
export type PathSelection = readonly Pathspec[] | 'all';

/** Options of {@link WorkingTreePort.applyPatch} (`git apply`). */
export interface ApplyPatchOptions {
  /** Apply to the index (`--cached` when `worktree` is false, `--index` otherwise). */
  readonly index: boolean;
  readonly worktree: boolean;
  readonly reverse: boolean;
  /** Only check that the patch applies (`--check`); nothing changes. */
  readonly check?: boolean;
}

/** Which side of a path a discard or restore touches. */
export interface PathSides {
  readonly staged: boolean;
  readonly worktree: boolean;
}

/** Options of {@link WorkingTreePort.clean} (`git clean`). */
export interface CleanOptions {
  /** Remove untracked directories too (`-d`). */
  readonly directories: boolean;
  /** Remove ignored files too (`-x`). */
  readonly ignored: boolean;
  /** List what would be removed without removing it (`-n`). */
  readonly dryRun?: boolean;
}

/** Staging, patches and restoring files. */
export interface WorkingTreePort {
  stage(repo: RepositoryInfo, paths: PathSelection, o?: CallOptions): AsyncResult<void>;
  /** Works in a repository without commits (removes the paths from the index). */
  unstage(repo: RepositoryInfo, paths: PathSelection, o?: CallOptions): AsyncResult<void>;
  /**
   * Applies a unified diff (as produced by `domain/patch`), atomically: nothing changes when a
   * hunk fails.
   *
   * @returns Err with `Conflict` when the patch does not apply.
   */
  applyPatch(
    repo: RepositoryInfo,
    patch: string,
    opts: ApplyPatchOptions,
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Drops staged and/or unstaged changes of tracked paths. */
  discard(
    repo: RepositoryInfo,
    paths: readonly Pathspec[],
    opts: PathSides,
    o?: CallOptions,
  ): AsyncResult<void>;
  /**
   * Removes untracked files (`paths === undefined`: everywhere).
   *
   * @returns the removed (or, with `dryRun`, removable) paths.
   */
  clean(
    repo: RepositoryInfo,
    paths: readonly Pathspec[] | undefined,
    opts: CleanOptions,
    o?: CallOptions,
  ): AsyncResult<readonly RepoRelativePath[]>;
  /** Restores paths from `rev` (`git restore --source`). */
  restore(
    repo: RepositoryInfo,
    rev: Revspec,
    paths: readonly Pathspec[],
    opts: PathSides,
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Stops tracking paths, keeping the files (`git rm --cached`). */
  removeFromIndex(
    repo: RepositoryInfo,
    paths: readonly Pathspec[],
    opts: { readonly cached: true },
    o?: CallOptions,
  ): AsyncResult<void>;
}

/** Options of {@link CommitPort.commit}. */
export interface CommitOptions {
  /** Full message; passed on stdin, never in argv. */
  readonly message: string;
  readonly amend?: boolean;
  /** Skip `pre-commit` and `commit-msg` hooks. */
  readonly noVerify?: boolean;
  /** `true` → `-S`, `false` → `--no-gpg-sign`, `'default'` or absent → `commit.gpgSign`. */
  readonly sign?: boolean | 'default';
  readonly allowEmpty?: boolean;
  readonly author?: Identity;
  /** With `amend`: take the author from the committer identity. */
  readonly resetAuthor?: boolean;
  /** Author date in a format git accepts (ISO 8601). */
  readonly date?: string;
}

/** Creating and verifying commits. */
export interface CommitPort {
  /**
   * Commits the index.
   *
   * @returns the new commit; Err with `NothingToCommit`, `HookRejected`, `AuthFailed` when
   * signing fails (passphrase or agent), `Conflict` with unmerged paths.
   */
  commit(repo: RepositoryInfo, opts: CommitOptions, o?: CallOptions): AsyncResult<Oid>;
  /** Signature state of a commit (`state: 'none'` when unsigned). */
  verify(repo: RepositoryInfo, oid: Oid, o?: CallOptions): AsyncResult<SignatureStatus>;
}

/** Options of {@link BranchPort.create}. */
export interface BranchCreateOptions {
  /** Full ref name under `refs/heads/`. */
  readonly name: RefName;
  /** Default HEAD. */
  readonly startPoint?: Revspec;
  readonly checkout?: boolean;
  /** Set the upstream to `startPoint` when it is a remote branch. */
  readonly track?: boolean;
  /** Reset an existing branch (`-f`); never allowed for the checked-out branch. */
  readonly force?: boolean;
}

/** Options of {@link BranchPort.checkout}. */
export interface CheckoutOptions {
  readonly target: Revspec | RefName;
  /** Create and switch to this branch at `target` (`-b`). */
  readonly createBranch?: RefName;
  readonly detach?: boolean;
  /** Discard local changes (`-f`). */
  readonly force?: boolean;
  /** Three-way merge local changes (`-m`). */
  readonly merge?: boolean;
}

/** Options of {@link BranchPort.delete}. */
export interface BranchDeleteOptions {
  /** Full ref name under `refs/heads/`. */
  readonly name: RefName;
  /** Delete even when not merged (`-D`). */
  readonly force?: boolean;
}

/** Options of {@link BranchPort.rename}. */
export interface BranchRenameOptions {
  readonly from: RefName;
  readonly to: RefName;
  /** Replace an existing `to` (`-M`). */
  readonly force?: boolean;
}

/** Options of {@link BranchPort.setUpstream}. */
export interface UpstreamOptions {
  readonly branch: RefName;
  /** Full remote-tracking ref (`refs/remotes/origin/main`), or `null` to unset. */
  readonly upstream: RefName | null;
}

/** Local branches. */
export interface BranchPort {
  /** @returns the created ref; Err with `PreconditionFailed` when it exists and `force` is not set. */
  create(repo: RepositoryInfo, opts: BranchCreateOptions, o?: CallOptions): AsyncResult<Ref>;
  /**
   * @returns Err with `PreconditionFailed` when the branch is not merged and `force` is not set,
   * or is checked out in a worktree; `NotFound` when it does not exist.
   */
  delete(repo: RepositoryInfo, opts: BranchDeleteOptions, o?: CallOptions): AsyncResult<void>;
  /** @returns the renamed ref; Err with `PreconditionFailed` when `to` exists and `force` is not set. */
  rename(repo: RepositoryInfo, opts: BranchRenameOptions, o?: CallOptions): AsyncResult<Ref>;
  /** @returns the new HEAD; Err with `WouldOverwrite` when local changes block the switch. */
  checkout(repo: RepositoryInfo, opts: CheckoutOptions, o?: CallOptions): AsyncResult<HeadState>;
  /** Sets (`RefName`) or removes (`null`) the upstream of `branch`. */
  setUpstream(repo: RepositoryInfo, opts: UpstreamOptions, o?: CallOptions): AsyncResult<void>;
}

/** Options of {@link TagPort.create}. */
export interface TagCreateOptions {
  /** Full ref name under `refs/tags/`. */
  readonly name: RefName;
  /** Default HEAD. */
  readonly target?: Revspec;
  /** Annotated tag message; a lightweight tag when absent (unless signed). */
  readonly message?: string;
  /** `true` → `-s`, `false` → `--no-sign`, `'default'` or absent → `tag.gpgSign`. */
  readonly sign?: boolean | 'default';
  readonly force?: boolean;
}

/** Tags. */
export interface TagPort {
  /** @returns the created ref; Err with `PreconditionFailed` when it exists and `force` is not set. */
  create(repo: RepositoryInfo, opts: TagCreateOptions, o?: CallOptions): AsyncResult<Ref>;
  /** @returns Err with `NotFound` when the tag does not exist. */
  delete(repo: RepositoryInfo, name: RefName, o?: CallOptions): AsyncResult<void>;
}

/** Options of {@link StashPort.push}. */
export interface StashPushOptions {
  readonly message?: string;
  /** Stash only these paths. */
  readonly paths?: readonly Pathspec[];
  readonly includeUntracked?: boolean;
  readonly keepIndex?: boolean;
  /** Stash only staged changes (`--staged`, git 2.35+). */
  readonly staged?: boolean;
}

/** Options of {@link StashPort.apply} and {@link StashPort.pop}. */
export interface StashApplyOptions {
  /** Restore the index as well (`--index`). */
  readonly reinstateIndex?: boolean;
}

/**
 * Stash entries, addressed by index (`stash@{index}`). Indices refer to the list at call time;
 * Err with `NotFound` when the index does not exist.
 */
export interface StashPort {
  /** @returns the new entry, or `null` when there was nothing to stash. */
  push(repo: RepositoryInfo, opts: StashPushOptions, o?: CallOptions): AsyncResult<StashRef | null>;
  /** @returns Err with `Conflict` when the stash does not apply cleanly (the stash is kept). */
  apply(
    repo: RepositoryInfo,
    index: number,
    opts: StashApplyOptions,
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Applies and drops; on `Conflict` the entry is kept. */
  pop(
    repo: RepositoryInfo,
    index: number,
    opts: StashApplyOptions,
    o?: CallOptions,
  ): AsyncResult<void>;
  drop(repo: RepositoryInfo, index: number, o?: CallOptions): AsyncResult<void>;
  /** Restores only `paths` from the entry, to the worktree and with `staged` also the index. */
  applyPaths(
    repo: RepositoryInfo,
    index: number,
    paths: readonly Pathspec[],
    opts: { readonly staged?: boolean },
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Changes an entry's message, keeping its position. */
  rename(
    repo: RepositoryInfo,
    index: number,
    message: string,
    o?: CallOptions,
  ): AsyncResult<StashRef>;
  /**
   * Creates a stash commit without storing it or touching the worktree (`git stash create`);
   * `paths` restricts it (all changes when absent).
   */
  create(
    repo: RepositoryInfo,
    paths?: readonly Pathspec[],
    o?: CallOptions,
  ): AsyncResult<Oid | null>;
  /** Stores a stash commit as `stash@{0}` (`git stash store`). */
  store(repo: RepositoryInfo, oid: Oid, message: string, o?: CallOptions): AsyncResult<void>;
}

/** `git reset` modes. */
export type ResetMode = 'soft' | 'mixed' | 'hard' | 'keep';

/** Options of {@link ResetPort.reset}. */
export interface ResetOptions {
  readonly target: Revspec;
  readonly mode: ResetMode;
  /** Reset only these index entries (mode must be `mixed`). */
  readonly paths?: readonly Pathspec[];
}

/** Moving HEAD and resetting index and worktree. */
export interface ResetPort {
  /** @returns Err with `WouldOverwrite` for `keep` with conflicting local changes. */
  reset(repo: RepositoryInfo, opts: ResetOptions, o?: CallOptions): AsyncResult<void>;
}

/** Options of {@link RevertPort.revert}. */
export interface RevertOptions {
  readonly oids: readonly Oid[];
  /** Apply to index and worktree only (`-n`). */
  readonly noCommit?: boolean;
  /** Parent number (1-based) for reverting a merge (`-m`). */
  readonly mainline?: number;
}

/** Reverting commits. */
export interface RevertPort {
  /** @returns Err with `Conflict` (the revert stays in progress), `InvalidArgument` for a merge without `mainline`. */
  revert(repo: RepositoryInfo, opts: RevertOptions, o?: CallOptions): AsyncResult<void>;
}

/** A ref that plumbing may update: a full ref name or `HEAD`. */
export type UpdatableRef = RefName | 'HEAD';

/**
 * Plumbing used by undo, the temporary-index backup strategy and compare-and-set ref moves.
 */
export interface RefUpdatePort {
  /**
   * Points `ref` at `newOid` with a reflog entry `reason` (`git update-ref`). `expectedOld`:
   * an `Oid` → compare-and-set; `null` → the ref must not exist; `undefined` → unconditional.
   *
   * @returns Err with `PreconditionFailed` when the current value differs from `expectedOld`.
   */
  update(
    repo: RepositoryInfo,
    ref: UpdatableRef,
    newOid: Oid,
    expectedOld: Oid | null | undefined,
    reason: string,
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Deletes `ref`, compare-and-set when `expectedOld` is given (`PreconditionFailed`). */
  delete(repo: RepositoryInfo, ref: RefName, expectedOld?: Oid, o?: CallOptions): AsyncResult<void>;
  /** Makes `ref` (usually `HEAD`) a symbolic ref to `target`. */
  symbolicUpdate(
    repo: RepositoryInfo,
    ref: UpdatableRef,
    target: RefName,
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Writes the index (or `indexFile`, an absolute path) as a tree. */
  writeTree(
    repo: RepositoryInfo,
    opts?: { readonly indexFile?: string },
    o?: CallOptions,
  ): AsyncResult<Oid>;
  /** Reads a tree into the index (or `indexFile`); `reset` discards unmerged entries (`--reset`). */
  readTree(
    repo: RepositoryInfo,
    treeish: Revspec | Oid,
    opts: { readonly reset?: boolean; readonly indexFile?: string },
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Creates a commit object without moving any ref. */
  commitTree(
    repo: RepositoryInfo,
    tree: Oid,
    parents: readonly Oid[],
    message: string,
    o?: CallOptions,
  ): AsyncResult<Oid>;
  /** Creates a tree object from entries (`path` is a single name component). */
  mktree(repo: RepositoryInfo, entries: readonly TreeEntry[], o?: CallOptions): AsyncResult<Oid>;
  /** Stores a blob (`git hash-object -w --stdin`). */
  hashObject(
    repo: RepositoryInfo,
    data: Uint8Array,
    opts: { readonly write: true },
    o?: CallOptions,
  ): AsyncResult<Oid>;
  /** Refreshes index stat data (`git update-index -q --refresh`); never fails on dirty files. */
  updateIndexRefresh(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void>;
}

/** Options of {@link WorktreePort.add}. */
export interface WorktreeAddOptions {
  /** Native absolute path of the new worktree (its parent must exist). */
  readonly path: RepoPath;
  /** Existing branch to check out. */
  readonly branch?: RefName;
  /** Branch to create (`-b`) at `commitish`. */
  readonly newBranch?: RefName;
  /** What to check out when no branch is given, or the start of `newBranch`; default HEAD. */
  readonly commitish?: Revspec;
  readonly detach?: boolean;
  readonly force?: boolean;
}

/**
 * Linked worktrees. Paths are native absolute paths, as `Worktree.path` reports them; Err with
 * `NotFound` when `path` is not a worktree of the repository.
 */
export interface WorktreePort {
  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Worktree[]>;
  /** @returns Err with `PreconditionFailed` when the branch is checked out elsewhere. */
  add(repo: RepositoryInfo, opts: WorktreeAddOptions, o?: CallOptions): AsyncResult<Worktree>;
  /** @returns Err with `UnstagedChanges` when the worktree is dirty and `force` is not set. */
  remove(
    repo: RepositoryInfo,
    path: RepoPath,
    opts: { readonly force: boolean },
    o?: CallOptions,
  ): AsyncResult<void>;
  lock(repo: RepositoryInfo, path: RepoPath, reason?: string, o?: CallOptions): AsyncResult<void>;
  unlock(repo: RepositoryInfo, path: RepoPath, o?: CallOptions): AsyncResult<void>;
  /** Removes administrative data of worktrees that no longer exist. */
  prune(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void>;
}

/** Options of {@link SubmodulePort.add}. */
export interface SubmoduleAddOptions {
  /**
   * Clone URL or local path. Engines pass it after `--` and return `InvalidArgument` when it
   * starts with `-`; transport policy (`protocol.allow`) stays git's.
   */
  readonly url: string;
  readonly path: RepoRelativePath;
  /** Logical name (`--name`); defaults to `path`. */
  readonly name?: string;
  /** Branch to track (`-b`); a short name, not a ref. */
  readonly branch?: string;
}

/** Options of {@link SubmodulePort.update}. */
export interface SubmoduleUpdateOptions {
  /** Restrict to these submodules; all when absent. */
  readonly paths?: readonly RepoRelativePath[];
  readonly init?: boolean;
  readonly recursive?: boolean;
}

/** Submodules. */
export interface SubmodulePort {
  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Submodule[]>;
  /** @returns Err with `AuthFailed` or `Io` when the URL cannot be cloned. */
  add(repo: RepositoryInfo, opts: SubmoduleAddOptions, o?: CallOptions): AsyncResult<Submodule>;
  init(
    repo: RepositoryInfo,
    paths?: readonly RepoRelativePath[],
    o?: CallOptions,
  ): AsyncResult<void>;
  update(repo: RepositoryInfo, opts: SubmoduleUpdateOptions, o?: CallOptions): AsyncResult<void>;
  deinit(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    opts: { readonly force: boolean },
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Deinitialises, removes the files and cleans `.gitmodules` and config. */
  remove(repo: RepositoryInfo, path: RepoRelativePath, o?: CallOptions): AsyncResult<void>;
}

/** A client-side hook in the hooks directory. */
export interface HookInfo {
  /** Hook name, e.g. `pre-commit`: a single file name, never a path. */
  readonly name: string;
  /** Absolute path of the active file, or of the `.sample` file when disabled. */
  readonly path: string;
  /** Present without `.sample` suffix and executable. */
  readonly enabled: boolean;
}

/** Hooks in `core.hooksPath` (default `.git/hooks`). */
export interface HooksPort {
  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly HookInfo[]>;
  /** Absolute hooks directory. */
  hooksPath(repo: RepositoryInfo, o?: CallOptions): AsyncResult<string>;
  /**
   * Enables or disables a hook by renaming it to or from `<name>.sample`; idempotent.
   *
   * `name` is joined to the hooks directory, so engines accept only a single path component
   * (no `/`, `\`, `..`, NUL or leading `.`) and return `InvalidArgument` for anything else.
   *
   * @returns Err with `NotFound` when no such hook (or sample) exists.
   */
  setEnabled(
    repo: RepositoryInfo,
    name: string,
    enabled: boolean,
    o?: CallOptions,
  ): AsyncResult<void>;
}

/** Repository maintenance. Callers dispose long-lived readers (cat-file pools) first. */
export interface MaintenancePort {
  /** `git commit-graph write --reachable [--changed-paths]`. */
  writeCommitGraph(
    repo: RepositoryInfo,
    opts: { readonly changedPaths: boolean },
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Whether a commit-graph file (or chain) exists and has changed-path Bloom filters. */
  hasCommitGraph(
    repo: RepositoryInfo,
    o?: CallOptions,
  ): AsyncResult<{ readonly present: boolean; readonly changedPaths: boolean }>;
  /** `git gc [--prune=<prune>] [--auto]`. */
  gc(
    repo: RepositoryInfo,
    opts: { readonly prune?: string; readonly auto?: boolean },
    o?: CallOptions,
  ): AsyncResult<void>;
}
