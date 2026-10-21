/**
 * Command kinds, parameters and results of the 0.4 rewrite commands, and the handler type.
 * Parameters and results are plain JSON (they are stored in the undo journal).
 */
import type { ZodType, ZodTypeDef } from 'zod';

import type { ChangeArea, ConflictKind, RefName } from '@git-averse/domain';
import type { AsyncResult, Message } from '@git-averse/kernel';
import type { Pathspec } from '@git-averse/ports';

import type {
  CancellationClass,
  CommandCategory,
  CommandContext,
  OperationKind,
  RepoSnapshot,
  Warning,
} from '../commands/index.js';

import type { RebaseCommitAction, StopReason } from './ports.js';

/** Every rewrite command kind (appended to the pipeline's kinds at integration). */
export const rewriteCommandKinds = [
  'merge',
  'merge.fastForward',
  'merge.squash',
  'rebase',
  'cherryPick',
  'rewrite.continue',
  'rewrite.skip',
  'rewrite.abort',
  'conflict.takeSide',
  'conflict.resolve',
  'conflict.markResolved',
  'gitflow.init',
  'gitflow.start',
  'gitflow.finish',
] as const;

/** A rewrite command kind. */
export type RewriteCommandKind = (typeof rewriteCommandKinds)[number];

/** Fast-forward policy of a merge. */
export type FastForwardMode = 'auto' | 'only' | 'no';

/** `merge` (F-085). */
export interface MergeParams {
  /** What to merge into HEAD: a branch name, a full ref or a commit. */
  readonly source: string;
  readonly ff: FastForwardMode;
  /** The merge commit message (git's default when absent). */
  readonly message?: string | undefined;
  readonly allowUnrelatedHistories: boolean;
  readonly noVerify: boolean;
}

/** `merge.fastForward` (F-086): moves `branch` to `target` when it is an ancestor of it. */
export interface FastForwardParams {
  /** Local branch (short or `refs/heads/` name); default: the checked-out branch. */
  readonly branch?: string | undefined;
  /** Revision to fast-forward to. */
  readonly target: string;
}

/** `merge.squash` (F-099): stages the changes of `source` without committing. */
export interface SquashMergeParams {
  readonly source: string;
  readonly allowUnrelatedHistories: boolean;
}

/** One entry of a rebase plan (JSON form; see `RebasePlan`). */
export type PlanEntry =
  | {
      readonly action: RebaseCommitAction;
      readonly oid: string;
      /** Shown after the id (one line). */
      readonly subject?: string | undefined;
      /** Replacement message (`reword`, or the last `squash`/`fixup` of a group). */
      readonly message?: string | undefined;
      /** `fixup` only: `use` keeps this commit's message (`fixup -C`). */
      readonly fixupMessage?: 'discard' | 'use' | undefined;
    }
  | { readonly action: 'exec'; readonly command: string }
  | { readonly action: 'break' }
  | { readonly action: 'label' | 'reset'; readonly label: string }
  | {
      readonly action: 'merge';
      readonly heads: readonly string[];
      readonly original?: string | undefined;
      readonly message?: string | undefined;
    }
  | { readonly action: 'update-ref'; readonly ref: string };

/** What a rebase replays and where to (F-087, F-100). */
export interface RebaseRange {
  /** Commits of HEAD (or `to`) not in `upstream` are replayed onto it. */
  readonly upstream?: string | undefined;
  /** Replays onto this commit instead of `upstream` (`--onto`). */
  readonly onto?: string | undefined;
  /** Replays only `from..to` (exclusive `from`) onto `onto ?? upstream`. */
  readonly from?: string | undefined;
  /** The branch whose commits are replayed (checked out first; default HEAD). */
  readonly to?: string | undefined;
  /** Every commit down to the root (`--root`). */
  readonly root?: boolean | undefined;
}

/** `rebase` (F-087, F-088, F-095, F-100). */
export interface RebaseParams extends RebaseRange {
  /** An interactive todo (absent: a plain rebase). */
  readonly plan?: readonly PlanEntry[] | undefined;
  readonly rebaseMerges: boolean | 'rebase-cousins';
  /** `true`/`false`: `--[no-]autostash`; absent: `rebase.autoStash`. */
  readonly autostash?: boolean | undefined;
  readonly updateRefs: boolean;
}

/** `cherryPick` (F-089, F-096). */
export interface CherryPickParams {
  readonly oids: readonly string[];
  readonly mainline?: number | undefined;
  readonly noCommit: boolean;
  readonly recordOrigin: boolean;
  readonly allowEmpty: boolean;
  readonly keepRedundant: boolean;
}

/** `rewrite.continue` / `rewrite.skip` / `rewrite.abort` (F-087, F-090). */
export interface SequencerParams {
  /**
   * The operation the caller saw (the banner): the command refuses (`Stale`) when another one
   * is in progress now. Absent: whatever is in progress.
   */
  readonly expect?: OperationKind | undefined;
}

/** `conflict.takeSide` (F-091). */
export interface TakeSideParams {
  readonly paths: readonly string[];
  readonly side: 'ours' | 'theirs';
}

/** The new content of a conflicted path. */
export type ResolvedContent =
  { readonly kind: 'text'; readonly text: string } | { readonly kind: 'delete' };

/** `conflict.resolve` (F-092, F-093): writes the merged result and marks the path resolved. */
export interface ResolveParams {
  readonly path: string;
  readonly content: ResolvedContent;
}

/** `conflict.markResolved`. */
export interface MarkResolvedParams {
  readonly paths: readonly string[];
}

/** Gitflow branch kinds (F-069). */
export type GitflowKind = 'feature' | 'bugfix' | 'release' | 'hotfix' | 'support';

/** Gitflow configuration (`gitflow.*`, compatible with git-flow AVH). */
export interface GitflowConfig {
  readonly main: string;
  readonly develop: string;
  readonly prefixes: Readonly<Record<GitflowKind, string>>;
  readonly versionTagPrefix: string;
}

/** `gitflow.init`. */
export interface GitflowInitParams {
  readonly config: GitflowConfig;
}

/** `gitflow.start`. */
export interface GitflowStartParams {
  readonly kind: GitflowKind;
  readonly name: string;
  /** Start point (default: develop for feature/bugfix/release, main for hotfix/support). */
  readonly base?: string | undefined;
}

/** `gitflow.finish`. */
export interface GitflowFinishParams {
  readonly kind: Exclude<GitflowKind, 'support'>;
  readonly name: string;
  /** Tag message for release/hotfix (a lightweight tag when absent). */
  readonly tagMessage?: string | undefined;
  /** Keep the finished branch. */
  readonly keepBranch: boolean;
  /** Feature/bugfix: rebase onto develop before merging. */
  readonly rebase: boolean;
}

/** HEAD as recorded in a result: the branch it is on (`null`: detached) and its commit. */
export interface RewriteHead {
  readonly ref: string | null;
  readonly oid: string | null;
}

/** A ref that a command moved, created (`before: null`) or deleted (`after: null`). */
export interface RewriteRefChange {
  readonly ref: string;
  readonly before: string | null;
  readonly after: string | null;
}

/** A conflicted path (JSON form of the port's entry). */
export interface ConflictSummary {
  readonly path: string;
  readonly kind: ConflictKind;
  readonly type: 'file' | 'symlink' | 'submodule';
}

/** How a rewrite command ended. */
export type RewriteStatus =
  'completed' | 'fastForward' | 'merged' | 'upToDate' | 'squashed' | 'stopped';

/**
 * Result of the commands that move HEAD's branch (merge, rebase, cherry-pick, fast-forward,
 * squash merge): how they ended and what they changed, recorded for undo.
 */
export interface RewriteOutcome {
  readonly status: RewriteStatus;
  /** Why it stopped (`status: 'stopped'`). */
  readonly reason?: StopReason | undefined;
  /** The operation left in progress (`status: 'stopped'`; `none` for a squash merge). */
  readonly operation?: OperationKind | 'none' | undefined;
  readonly conflicts: readonly ConflictSummary[];
  /** With autostash: whether the stashed changes came back cleanly. */
  readonly autostash?: 'applied' | 'conflicted' | undefined;
  /** HEAD before the command. */
  readonly pre: RewriteHead;
  /** HEAD when the command returned. */
  readonly post: RewriteHead;
  /** What the operation moves when it concludes (a branch, or detached HEAD) and its value before. */
  readonly target: { readonly ref: string | null; readonly before: string };
  /** Every local branch and tag that changed during the command. */
  readonly refs: readonly RewriteRefChange[];
  /** The index tree before the command (`null` when it had unmerged paths), restored by undo. */
  readonly indexBefore: string | null;
  /**
   * Present for commands that only stage (squash merge, cherry-pick without commit): the index
   * tree they left (`null` when it has unmerged paths), checked again by undo.
   */
  readonly staged?: { readonly index: string | null } | undefined;
}

/** Result of `cherryPick`. */
export interface CherryPickResult extends RewriteOutcome {
  readonly picked: number;
}

/** Result of `rewrite.continue` and `rewrite.skip`. */
export interface SequenceResult {
  readonly status: 'completed' | 'upToDate' | 'stopped';
  readonly reason?: StopReason | undefined;
  readonly operation?: OperationKind | 'none' | undefined;
  readonly conflicts: readonly ConflictSummary[];
  readonly head: string | null;
}

/** Result of `rewrite.abort`. */
export interface AbortResult {
  /** The operation that was aborted. */
  readonly aborted: OperationKind;
  readonly head: string | null;
}

/** Result of `conflict.markResolved` / `conflict.takeSide` / `conflict.resolve`. */
export interface ResolvedResult {
  readonly paths: readonly string[];
  /** Conflicted paths left afterwards. */
  readonly remaining: number;
}

/** Result of `gitflow.init`. */
export interface GitflowInitResult {
  /** Configuration values before (`null`: unset), restored by undo. */
  readonly previous: Readonly<Record<string, string | null>>;
  readonly created: readonly RewriteRefChange[];
}

/** Result of `gitflow.start`. */
export interface GitflowStartResult {
  readonly branch: string;
  readonly oid: string;
  readonly pre: RewriteHead;
}

/** Result of `gitflow.finish`. */
export interface GitflowFinishResult {
  readonly branch: string;
  /** Branches the finished branch was merged into, in order. */
  readonly mergedInto: readonly string[];
  readonly tag?: string | undefined;
  readonly pre: RewriteHead;
  readonly post: RewriteHead;
  readonly refs: readonly RewriteRefChange[];
}

/** Parameters per rewrite command kind. */
export interface RewriteCommandParams {
  readonly merge: MergeParams;
  readonly 'merge.fastForward': FastForwardParams;
  readonly 'merge.squash': SquashMergeParams;
  readonly rebase: RebaseParams;
  readonly cherryPick: CherryPickParams;
  readonly 'rewrite.continue': SequencerParams;
  readonly 'rewrite.skip': SequencerParams;
  readonly 'rewrite.abort': SequencerParams;
  readonly 'conflict.takeSide': TakeSideParams;
  readonly 'conflict.resolve': ResolveParams;
  readonly 'conflict.markResolved': MarkResolvedParams;
  readonly 'gitflow.init': GitflowInitParams;
  readonly 'gitflow.start': GitflowStartParams;
  readonly 'gitflow.finish': GitflowFinishParams;
}

/** Result value per rewrite command kind. */
export interface RewriteCommandResults {
  readonly merge: RewriteOutcome;
  readonly 'merge.fastForward': RewriteOutcome;
  readonly 'merge.squash': RewriteOutcome;
  readonly rebase: RewriteOutcome;
  readonly cherryPick: CherryPickResult;
  readonly 'rewrite.continue': SequenceResult;
  readonly 'rewrite.skip': SequenceResult;
  readonly 'rewrite.abort': AbortResult;
  readonly 'conflict.takeSide': ResolvedResult;
  readonly 'conflict.resolve': ResolvedResult;
  readonly 'conflict.markResolved': ResolvedResult;
  readonly 'gitflow.init': GitflowInitResult;
  readonly 'gitflow.start': GitflowStartResult;
  readonly 'gitflow.finish': GitflowFinishResult;
}

/**
 * A handler of rewrite command kind `K`: the pipeline's `CommandHandler` contract (see there),
 * typed with the rewrite parameter and result maps. Method syntax keeps parameters bivariant,
 * so it registers as a `CommandHandler`.
 */
export interface RewriteHandler<K extends RewriteCommandKind> {
  readonly type: K;
  readonly kind: CommandCategory;
  readonly undoable: boolean;
  readonly cancellable: CancellationClass;
  readonly schema: ZodType<RewriteCommandParams[K], ZodTypeDef, unknown>;
  readonly allowDuringOperation?: boolean | readonly OperationKind[];
  describe(p: RewriteCommandParams[K]): Message;
  touches(p: RewriteCommandParams[K]): readonly ChangeArea[];
  refsTouched(p: RewriteCommandParams[K]): readonly RefName[] | 'head' | 'all';
  discardsWorktree(p: RewriteCommandParams[K]): readonly Pathspec[] | false;
  preconditions(ctx: CommandContext, p: RewriteCommandParams[K]): AsyncResult<readonly Warning[]>;
  execute(ctx: CommandContext, p: RewriteCommandParams[K]): AsyncResult<RewriteCommandResults[K]>;
  undo?(
    ctx: CommandContext,
    p: RewriteCommandParams[K],
    snap: RepoSnapshot,
    result: RewriteCommandResults[K],
  ): AsyncResult<void>;
  redo?(
    ctx: CommandContext,
    p: RewriteCommandParams[K],
    snap: RepoSnapshot,
    result: RewriteCommandResults[K],
  ): AsyncResult<RewriteCommandResults[K]>;
}
