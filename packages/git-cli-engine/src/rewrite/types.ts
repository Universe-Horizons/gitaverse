/**
 * The rewrite ports (architecture.md §5, implementation-plan.md M-29) and the records they
 * exchange. `@git-averse/ports` does not define them yet; they live here so that this module
 * stays inside its own directory (see the deviation notes in `index.ts`). They depend only on
 * domain and kernel types, so the lead can move them to `ports/src/git/` unchanged.
 *
 * Common failures, not repeated per method: `IndexLocked`, `OperationInProgress` (another
 * operation blocks the command), `InvalidArgument` (refused before git runs), `UnknownRevision`,
 * `WouldOverwrite` (local changes block the command before anything changed), `HookRejected`,
 * `GitFailed`, `Cancelled` / `Timeout` (a write is only cancelled while queued; once git runs it
 * completes and its outcome is reported).
 *
 * A command that stops part-way (conflicts, an `edit` or `break` in the todo, a failed `exec`,
 * a commit that became empty) is not an error: it returns Ok with a {@link StoppedOutcome} that
 * carries the operation state and the conflicted paths, and the operation is continued, skipped
 * or aborted through {@link SequencerPort}.
 */
import type {
  ConflictKind,
  Oid,
  RefName,
  RepoRelativePath,
  RepositoryInfo,
  RepositoryOperationState,
  Revspec,
} from '@git-averse/domain';
import type { AsyncResult, CallOptions } from '@git-averse/kernel';

/** One index stage of a conflicted path (`ls-files -u`, `merge-tree` conflicted file info). */
export interface StageInfo {
  /** Octal mode: `100644`, `100755`, `120000` (symlink) or `160000` (submodule). */
  readonly mode: string;
  readonly oid: Oid;
}

/** What kind of object a conflicted path holds (from the modes of its stages). */
export type ConflictEntryType = 'file' | 'symlink' | 'submodule';

/** A conflicted path and its stages: 1 = base, 2 = ours, 3 = theirs. */
export interface ConflictEntry {
  readonly path: RepoRelativePath;
  /** The path was not valid UTF-8 and was decoded lossily. */
  readonly pathLossy: boolean;
  /** The same classification as `git status` (from which stages exist). */
  readonly kind: ConflictKind;
  /** `submodule` when any stage is a gitlink, else `symlink` when any is a link, else `file`. */
  readonly type: ConflictEntryType;
  readonly base?: StageInfo;
  readonly ours?: StageInfo;
  readonly theirs?: StageInfo;
}

/** The content of one stage. */
export interface StageContent extends StageInfo {
  /** Blob size in bytes (`0` for a submodule stage, which has no blob in this repository). */
  readonly size: number;
  /** Blob bytes, at most `maxBytes` of them; empty for a submodule stage. */
  readonly bytes: Uint8Array;
  readonly truncated: boolean;
}

/** The stages of one conflicted path with their contents. */
export interface ConflictStages {
  readonly path: RepoRelativePath;
  readonly kind: ConflictKind;
  readonly type: ConflictEntryType;
  readonly base?: StageContent;
  readonly ours?: StageContent;
  readonly theirs?: StageContent;
}

/** Options of {@link ConflictPort.stages}. */
export interface StageReadOptions extends CallOptions {
  /** Byte cap per stage (default 16 MiB); `truncated` reports a cut. */
  readonly maxBytes?: number;
}

/** Which side a quick resolve takes. */
export type ConflictSide = 'ours' | 'theirs';

/** Conflicted paths of the index and how to resolve them (F-090, F-091). */
export interface ConflictPort {
  /** Every unmerged path (`git ls-files -u -z`), sorted by path as git lists them. */
  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly ConflictEntry[]>;
  /**
   * The stages of one conflicted path with their blob contents (read through the
   * `cat-file --batch-command` pool).
   *
   * @returns Err with `NotFound` when the path is not conflicted.
   */
  stages(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    o?: StageReadOptions,
  ): AsyncResult<ConflictStages>;
  /**
   * Resolves every path to one side: the index gets that side's stage (or loses the path when
   * the side deleted it) and the worktree file is rewritten from it (removed for a deletion; a
   * submodule's checkout is left alone). The paths are resolved afterwards, so no
   * {@link markResolved} is needed.
   *
   * @returns Err with `NotFound` (nothing changes) when a path is not conflicted.
   */
  takeSide(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[],
    side: ConflictSide,
    o?: CallOptions,
  ): AsyncResult<void>;
  /** Stages the worktree state of the paths (`git add -A`), deletions included. */
  markResolved(
    repo: RepositoryInfo,
    paths: readonly RepoRelativePath[],
    o?: CallOptions,
  ): AsyncResult<void>;
}

/** Why a command stopped before finishing. */
export type StopReason =
  /** Unmerged paths need resolving. */
  | 'conflicts'
  /** An `edit` todo item (amend, then continue). */
  | 'edit'
  /** A `break` todo item. */
  | 'break'
  /** An `exec` todo item failed. */
  | 'exec'
  /** A picked commit became empty (skip it, or continue to keep it empty). */
  | 'empty'
  /** A hook refused the commit (e.g. `pre-merge-commit`); the result is staged. */
  | 'hook'
  /** Anything else git stopped for (e.g. an untracked file in the way of a later commit). */
  | 'other';

/** A command stopped part-way; continue, skip or abort it through {@link SequencerPort}. */
export interface StoppedOutcome {
  readonly status: 'stopped';
  readonly reason: StopReason;
  /** The operation now in progress (`none` for a conflicted `merge --squash`). */
  readonly operation: RepositoryOperationState;
  /** Unmerged paths (empty unless `reason` is `conflicts`). */
  readonly conflicts: readonly ConflictEntry[];
  /** HEAD where git stopped (`null` when unborn). */
  readonly head: Oid | null;
}

/** Result of {@link MergePort.merge}. */
export type MergeOutcome =
  | {
      /** `fastForward`: HEAD moved to the source; `merged`: a merge commit was made. */
      readonly status: 'fastForward' | 'merged' | 'upToDate';
      readonly head: Oid | null;
    }
  | {
      /** `merge --squash`: the changes are staged, nothing was committed (F-099). */
      readonly status: 'squashed';
      readonly head: Oid | null;
    }
  | StoppedOutcome;

/** Result of a rebase, a cherry-pick and of continuing or skipping. */
export type SequenceOutcome =
  | {
      readonly status: 'completed';
      readonly head: Oid | null;
      /** With autostash: whether the stashed changes came back cleanly. */
      readonly autostash?: 'applied' | 'conflicted';
    }
  | {
      /** Nothing to replay (the branch already contains the target). */
      readonly status: 'upToDate';
      readonly head: Oid | null;
    }
  | StoppedOutcome;

/** Options of {@link MergePort.merge}. */
export interface MergeOptions {
  /** What to merge into HEAD (a branch name, a full ref or an object id). */
  readonly source: Revspec;
  /** `auto`: fast-forward when possible; `only`: fail unless possible; `no`: always commit. */
  readonly ff: 'auto' | 'only' | 'no';
  /** Stage the result without committing (`--squash`); cannot combine with `ff: 'no'`. */
  readonly squash?: boolean;
  /**
   * Merge commit message (through a temporary file under the git directory, never in argv);
   * git's default message when absent.
   */
  readonly message?: string;
  /** Additive: allow merging histories without a common ancestor. */
  readonly allowUnrelatedHistories?: boolean;
  /** Additive: skip the `pre-merge-commit` and `commit-msg` hooks. */
  readonly noVerify?: boolean;
}

/** One informational message of `git merge-tree` (conflict type and text, with the paths). */
export interface MergeMessage {
  readonly paths: readonly RepoRelativePath[];
  /** git's type token, e.g. `Auto-merging`, `CONFLICT (contents)`, `CONFLICT (rename/delete)`. */
  readonly type: string;
  readonly message: string;
}

/** Result of {@link MergePort.preview}: the merge computed without touching index or worktree. */
export interface MergePreview {
  /** The merged tree (with conflict markers in conflicted files), written to the object store. */
  readonly tree: Oid;
  readonly clean: boolean;
  readonly conflicts: readonly ConflictEntry[];
  readonly messages: readonly MergeMessage[];
}

/** Merging (F-085, F-086, F-098, F-099). */
export interface MergePort {
  /**
   * `git merge` into HEAD.
   *
   * @returns the outcome; Err with `NonFastForward` for `ff: 'only'` when HEAD diverged,
   * `UnrelatedHistories`, `WouldOverwrite`, `InvalidArgument` for incompatible options.
   */
  merge(repo: RepositoryInfo, opts: MergeOptions, o?: CallOptions): AsyncResult<MergeOutcome>;
  /**
   * `git merge-tree --write-tree` of `ours` and `theirs` (conflict prevention): nothing but
   * objects is written. `base` forces the merge base (`--merge-base`, git 2.40+; `null` lets git
   * compute it). Cancellation kills git.
   *
   * @returns Err with `UnrelatedHistories`, `Unsupported` (`base` on git older than 2.40).
   */
  preview(
    repo: RepositoryInfo,
    base: Revspec | null,
    ours: Revspec,
    theirs: Revspec,
    o?: CallOptions,
  ): AsyncResult<MergePreview>;
}

/** Actions of a todo item that replays a commit. */
export type RebaseCommitAction = 'pick' | 'reword' | 'edit' | 'squash' | 'fixup' | 'drop';

/** One line of an interactive rebase todo (CLI-compatible, `git rebase -i`). */
export type RebaseTodoItem =
  | {
      readonly action: RebaseCommitAction;
      readonly oid: Oid;
      /** Shown after the id (informational; line breaks are replaced by spaces). */
      readonly subject?: string;
      /**
       * The new message: required meaning for `reword`; for the last `squash`/`fixup` of a
       * group it replaces the combined message (a `fixup` with a message is written as
       * `fixup -c`). Refused on other items.
       */
      readonly message?: string;
      /**
       * `fixup` only: `use` keeps this commit's message instead of the group's (`fixup -C`);
       * default `discard` (plain `fixup`).
       */
      readonly fixupMessage?: 'discard' | 'use';
    }
  | {
      /** Runs a shell command (one line); the rebase stops when it fails. */
      readonly action: 'exec';
      readonly command: string;
    }
  | { readonly action: 'break' }
  | {
      /** `label <name>` / `reset <name|oid>` (`--rebase-merges` todo). */
      readonly action: 'label' | 'reset';
      readonly label: string;
    }
  | {
      /** `merge [-C|-c <original>] <label>...`: re-creates a merge of the labelled heads. */
      readonly action: 'merge';
      readonly heads: readonly string[];
      /** The original merge commit, whose message is reused. */
      readonly original?: Oid;
      /** A new message for the merge commit (needs `original`). */
      readonly message?: string;
    }
  | {
      /** `update-ref <ref>`: moves a branch to the commit replayed before it (`--update-refs`). */
      readonly action: 'update-ref';
      readonly ref: RefName;
    };

/** A complete interactive rebase todo, in execution order. */
export type RebaseTodo = readonly RebaseTodoItem[];

/** Options of {@link RebasePort.start}. */
export interface RebaseStartOptions {
  /** The upstream: commits of HEAD not in it are replayed onto it (required unless `root`). */
  readonly upstream?: Revspec;
  /** Replays onto this commit instead of `upstream` (`--onto`). */
  readonly onto?: Revspec;
  /**
   * Replays only `from..to` (exclusive `from`) onto `onto ?? upstream`; `to` is a branch, which
   * is checked out first (default: HEAD). F-100.
   */
  readonly range?: { readonly from: Revspec; readonly to?: RefName };
  /** Interactive rebase with exactly this todo (F-088); messages go through the bridge. */
  readonly interactive?: RebaseTodo;
  /** `--rebase-merges` (`rebase-cousins` for the cousins mode). */
  readonly rebaseMerges?: boolean | 'rebase-cousins';
  /** Rebase every commit down to the root (`--root`); excludes `upstream` and `range`. */
  readonly root?: boolean;
  /** `true` → `--autostash`, `false` → `--no-autostash`, absent → `rebase.autoStash`. */
  readonly autostash?: boolean;
  /** Additive: `--update-refs` (move branches that point into the rebased commits). */
  readonly updateRefs?: boolean;
}

/** Rebasing (F-087, F-088, F-095, F-100). */
export interface RebasePort {
  /**
   * `git rebase`.
   *
   * @returns the outcome; Err with `UnstagedChanges` (dirty tree without autostash),
   * `InvalidArgument` for an inconsistent option set or todo.
   */
  start(
    repo: RepositoryInfo,
    opts: RebaseStartOptions,
    o?: CallOptions,
  ): AsyncResult<SequenceOutcome>;
}

/** Options of {@link CherryPickPort.pick}. */
export interface CherryPickOptions {
  /** Commits to apply in this order (at least one). */
  readonly oids: readonly Oid[];
  /** Parent number (1-based) when picking a merge (`-m`). */
  readonly mainline?: number;
  /** Apply to index and worktree only (`-n`). */
  readonly noCommit?: boolean;
  /** Append "(cherry picked from commit …)" (`-x`). */
  readonly recordOrigin?: boolean;
  /** Allow commits that were empty originally (`--allow-empty`). */
  readonly allowEmpty?: boolean;
  /** Keep commits that become empty (`--keep-redundant-commits`). */
  readonly keepRedundant?: boolean;
}

/** Cherry-picking (F-089, F-096). */
export interface CherryPickPort {
  /** @returns the outcome; Err with `InvalidArgument` for a merge without `mainline`. */
  pick(
    repo: RepositoryInfo,
    opts: CherryPickOptions,
    o?: CallOptions,
  ): AsyncResult<SequenceOutcome>;
}

/** What is in progress and where it stopped (F-090 banner). */
export interface SequencerState {
  readonly operation: RepositoryOperationState;
  readonly conflicts: readonly ConflictEntry[];
  /** For a rebase stopped at `edit`, `break` or a failed pick: the commit it stopped at. */
  readonly stoppedAt?: Oid;
  /** For an interactive rebase: the remaining todo lines (as git keeps them). */
  readonly remaining?: number;
}

/** Continuing, skipping and aborting the operation in progress (F-087, F-090). */
export interface SequencerPort {
  /** Additive: the operation in progress, its conflicts and position (also after a crash). */
  state(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequencerState>;
  /**
   * `git <op> --continue`.
   *
   * @returns the outcome; Err with `Conflict` (reason `unresolvedConflicts`, nothing ran) while
   * unmerged paths remain, `PreconditionFailed` (reason `noOperation`) when nothing is in
   * progress.
   */
  continue(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequenceOutcome>;
  /**
   * `git <op> --skip` (rebase, cherry-pick, revert).
   *
   * @returns Err with `PreconditionFailed` (reason `skipUnsupported`) for a merge.
   */
  skip(repo: RepositoryInfo, o?: CallOptions): AsyncResult<SequenceOutcome>;
  /** `git <op> --abort`: restores the state before the operation. */
  abort(repo: RepositoryInfo, o?: CallOptions): AsyncResult<void>;
}

/**
 * An external merge tool (F-097) as a program and argument template; never a shell string.
 * Arguments may contain `$BASE`, `$LOCAL`, `$REMOTE` and `$MERGED` (or `${BASE}` …), replaced
 * by absolute file paths.
 */
export interface MergeToolCommand {
  readonly executable: string;
  readonly args: readonly string[];
  /** The tool's exit code says whether the merge succeeded (else: did `MERGED` change?). */
  readonly trustExitCode?: boolean;
}

/** Result of {@link MergeToolPort.launch}. */
export interface MergeToolResult {
  readonly exitCode: number | null;
  /** Exit 0 with `trustExitCode`; otherwise the merged file was saved with new content. */
  readonly resolved: boolean;
}

/** Launching an external merge tool on one conflicted file (F-097). */
export interface MergeToolPort {
  /**
   * Writes the base, ours and theirs stages to temporary files, runs the tool on them and the
   * worktree file, waits for it to exit and removes the temporary files. The path stays
   * unmerged: call `ConflictPort.markResolved` when `resolved`.
   *
   * @returns Err with `NotFound` when the path is not conflicted, `PreconditionFailed` (reason
   * `mergeToolUnsupported`) for a deletion, symlink or submodule conflict, `Unsupported` when the
   * engine has no process spawner, the spawner's `NotFound` when the tool is missing.
   */
  launch(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    tool: MergeToolCommand,
    o?: CallOptions,
  ): AsyncResult<MergeToolResult>;
}

/** The rewrite engine: every port above plus disposal of its object pools. */
export interface RewriteEngine {
  readonly merge: MergePort;
  readonly rebase: RebasePort;
  readonly cherryPick: CherryPickPort;
  readonly sequencer: SequencerPort;
  readonly conflicts: ConflictPort;
  readonly mergeTool: MergeToolPort;
  /** Stops the object pools the engine created; idempotent, never rejects. */
  dispose(): Promise<void>;
}
