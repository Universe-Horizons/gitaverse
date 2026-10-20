/**
 * Git read ports (architecture.md §5). Every method except `RepositoryDiscoveryPort.init` and
 * `ConfigPort.set`/`unset` leaves the repository unchanged (engines run read-only, e.g.
 * `GIT_OPTIONAL_LOCKS=0`); every method takes `o?: CallOptions` last and returns `AsyncResult`
 * or `ResultStream`.
 *
 * Common failures, not repeated per method: `NotARepository` when the repository vanished,
 * `GitFailed` for unclassified git errors, `ParseError` for unexpected output, `Cancelled` /
 * `Timeout` from `o`.
 */
import type {
  Blob,
  BlobInfo,
  Commit,
  CommitSummary,
  ConfigEntry,
  Diff,
  DiffOptions,
  FileDiff,
  FileHistoryEntry,
  HeadState,
  ObjectFormat,
  Oid,
  Ref,
  RefName,
  RepoRelativePath,
  RepositoryInfo,
  RepositoryOperationState,
  Revspec,
  StashRef,
  TreeEntry,
  WorkingTreeStatus,
} from '@git-averse/domain';
import type { AsyncResult, CallOptions, ResultStream } from '@git-averse/kernel';

import type { CommitQuery, DiffSpec, FileHistoryOptions, StatusOptions } from './queries.js';

/** Options of {@link RepositoryDiscoveryPort.init}. */
export interface InitOptions {
  readonly bare?: boolean;
  /** Name of the unborn branch (`--initial-branch`). */
  readonly initialBranch?: string;
  readonly objectFormat?: ObjectFormat;
}

/** Finds and creates repositories and reads HEAD and in-progress operations. */
export interface RepositoryDiscoveryPort {
  /**
   * Finds the repository containing `path` (`git rev-parse --show-toplevel --git-dir ...`).
   *
   * @returns Err with `NotARepository` when `path` is not inside one, `NotFound` when `path`
   * does not exist.
   */
  discover(path: string, o?: CallOptions): AsyncResult<RepositoryInfo>;
  head(repo: RepositoryInfo, o?: CallOptions): AsyncResult<HeadState>;
  /** Merge, rebase, cherry-pick, revert or bisect in progress, from `.git` state files. */
  operationState(repo: RepositoryInfo, o?: CallOptions): AsyncResult<RepositoryOperationState>;
  /**
   * Creates a repository (`git init`), or reinitialises an existing one.
   *
   * @returns Err with `InvalidArgument` for a bad branch name, `Io` when `path` is not writable.
   */
  init(path: string, opts: InitOptions, o?: CallOptions): AsyncResult<RepositoryInfo>;
}

/** Ref kinds of {@link CommitLogPort.containingRefs}. */
export type ContainingRefKind = 'branch' | 'remote' | 'tag';

/** Commit details (the lazy tier next to the columnar graph), search and ancestry. */
export interface CommitLogPort {
  /** @returns Err with `NotFound` when `oid` is not a commit in the repository. */
  commit(repo: RepositoryInfo, oid: Oid, o?: CallOptions): AsyncResult<Commit>;
  /** Commits in the order of `oids`; Err with `NotFound` naming the first missing one. */
  commits(
    repo: RepositoryInfo,
    oids: readonly Oid[],
    o?: CallOptions,
  ): AsyncResult<readonly Commit[]>;
  /** Streams matching commits, newest first. */
  search(repo: RepositoryInfo, q: CommitQuery, o?: CallOptions): ResultStream<CommitSummary>;
  /** @returns Err with `UnknownRevision` when `rev` does not resolve to a commit. */
  revParse(repo: RepositoryInfo, rev: Revspec, o?: CallOptions): AsyncResult<Oid>;
  /** @returns `null` when the histories are unrelated. */
  mergeBase(repo: RepositoryInfo, a: Revspec, b: Revspec, o?: CallOptions): AsyncResult<Oid | null>;
  /** True when `a` is an ancestor of (or equal to) `b`. */
  isAncestor(repo: RepositoryInfo, a: Revspec, b: Revspec, o?: CallOptions): AsyncResult<boolean>;
  /** Refs of `kind` whose history contains `oid` (`git branch --contains`, `tag --contains`). */
  containingRefs(
    repo: RepositoryInfo,
    oid: Oid,
    kind: ContainingRefKind,
    o?: CallOptions,
  ): AsyncResult<readonly RefName[]>;
}

/** Expensive ref fields loaded on demand by {@link RefsPort.enrich}. */
export type RefEnrichField = 'annotation' | 'aheadBehindHead';

/** Options of {@link RefsPort.list}. */
export interface RefListOptions {
  /**
   * `for-each-ref` patterns (e.g. `refs/heads/`); all refs when absent. Engines return
   * `InvalidArgument` for a pattern starting with `-` or containing control characters.
   */
  readonly patterns?: readonly string[];
}

/**
 * Branches, remote branches, tags and stashes. `list` is the cheap pass; `enrich` fills the
 * expensive fields for selected refs. Internal refs (`refs/git-averse/*`) are never returned.
 */
export interface RefsPort {
  list(repo: RepositoryInfo, opts?: RefListOptions, o?: CallOptions): AsyncResult<readonly Ref[]>;
  /**
   * The given refs with `fields` filled (refs that no longer exist are omitted), in input order.
   */
  enrich(
    repo: RepositoryInfo,
    refs: readonly RefName[],
    fields: readonly RefEnrichField[],
    o?: CallOptions,
  ): AsyncResult<readonly Ref[]>;
  /** Stash entries, `stash@{0}` first. */
  stashes(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly StashRef[]>;
}

/** Working tree status (`git status --porcelain=v2`) plus the in-progress operation. */
export interface StatusPort {
  /** @returns Err with `Unsupported` for a bare repository. */
  status(
    repo: RepositoryInfo,
    opts: StatusOptions,
    o?: CallOptions,
  ): AsyncResult<WorkingTreeStatus>;
}

/**
 * Two-phase diffs: a cheap summary of files, then hunks per file on demand (byte-capped by
 * `DiffOptions.maxBytes`, reported as `truncated`).
 */
export interface DiffPort {
  /** @returns Err with `UnknownRevision` for a missing commit or stash. */
  summary(
    repo: RepositoryInfo,
    spec: DiffSpec,
    opts: DiffOptions,
    o?: CallOptions,
  ): AsyncResult<Diff>;
  /** @returns Err with `NotFound` when `path` is not part of the diff. */
  file(
    repo: RepositoryInfo,
    spec: DiffSpec,
    path: RepoRelativePath,
    opts: DiffOptions,
    o?: CallOptions,
  ): AsyncResult<FileDiff>;
  /** Streams the file diffs of `paths` (all files when empty) in diff order. */
  patch(
    repo: RepositoryInfo,
    spec: DiffSpec,
    paths: readonly RepoRelativePath[],
    opts: DiffOptions,
    o?: CallOptions,
  ): ResultStream<FileDiff>;
  /** Files changed by several commits together (combined diff of a merge, or a multi-select). */
  combinedSummary(
    repo: RepositoryInfo,
    oids: readonly Oid[],
    opts: DiffOptions,
    o?: CallOptions,
  ): AsyncResult<Diff>;
}

/** Options of {@link BlobPort.read}. */
export interface BlobReadOptions {
  /** Read at most this many bytes (`Blob.truncated` reports a cut). */
  readonly maxBytes?: number;
}

/** File content at a revision. */
export interface BlobPort {
  /** @returns Err with `NotFound` when `path` does not exist at `rev`, `UnknownRevision` for `rev`. */
  read(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    opts: BlobReadOptions,
    o?: CallOptions,
  ): AsyncResult<Blob>;
  /** Size and binary/MIME sniff without transferring the whole blob. */
  info(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    o?: CallOptions,
  ): AsyncResult<BlobInfo>;
  /** Entries of the tree at `path` (the root tree when absent), not recursive. */
  lsTree(
    repo: RepositoryInfo,
    rev: Revspec,
    path?: RepoRelativePath,
    o?: CallOptions,
  ): AsyncResult<readonly TreeEntry[]>;
}

/** Commits that touched one file, following renames on request. */
export interface FileHistoryPort {
  history(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    opts: FileHistoryOptions,
    o?: CallOptions,
  ): ResultStream<FileHistoryEntry>;
}

/** Config scopes the core writes to. */
export type ConfigScope = 'local' | 'global' | 'worktree';

/**
 * Git configuration (`git config`). Keys are `section[.subsection].name`; engines return
 * `InvalidArgument` for a key starting with `-` or containing control characters, and never
 * put a `Secret` value in argv (credential-like keys are written through stdin or refused).
 */
export interface ConfigPort {
  /** Every entry with scope and origin; `repo === null` lists system and global config only. */
  list(repo: RepositoryInfo | null, o?: CallOptions): AsyncResult<readonly ConfigEntry[]>;
  /** The effective value (last one wins), or `null` when unset. */
  get(repo: RepositoryInfo, key: string, o?: CallOptions): AsyncResult<string | null>;
  /** @returns Err with `InvalidArgument` for an invalid key, `Io` when the file is locked. */
  set(
    repo: RepositoryInfo,
    key: string,
    value: string,
    scope: ConfigScope,
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Removes every value of `key` in `scope`; succeeds when it was not set. */
  unset(repo: RepositoryInfo, key: string, scope: ConfigScope, o?: CallOptions): AsyncResult<void>;
}
