/**
 * Parameters and results of the 0.2 local commands (plain JSON: the journal stores both).
 *
 * Paths are repository-relative with forward slashes; services convert native (Windows) and
 * absolute paths before building a command. Branch and tag names may be short (`feature/x`,
 * `v1`) or full (`refs/heads/feature/x`). Object ids and revisions are plain strings validated
 * by the handlers.
 */
import type { Identity, Oid } from '@git-averse/domain';

/** Repository-relative paths, or every path. */
export type LocalPathList = readonly string[] | 'all';

/** A hunk/line selection of one file diff, as plain JSON (see `HunkSelection` in the domain). */
export interface HunkSelectionParams {
  readonly path: string;
  readonly hunks: readonly {
    readonly index: number;
    readonly lines?: readonly number[] | undefined;
  }[];
}

/** `stage` / `unstage`. */
export interface StagePathsParams {
  readonly paths: LocalPathList;
}

/** `stageHunks` / `unstageHunks`: the selection refers to the diff computed with `context`. */
export interface StageHunksParams {
  readonly selection: HunkSelectionParams;
  /** Context lines of the diff the selection was made on (default 3). */
  readonly context: number;
}

/** `applyPatch`: a raw unified patch (`git apply`). */
export interface ApplyPatchParams {
  readonly patch: string;
  readonly index: boolean;
  readonly worktree: boolean;
  readonly reverse: boolean;
}

/** What `discard` drops: whole paths or a hunk/line selection of the unstaged diff. */
export type DiscardTarget =
  | { readonly kind: 'paths'; readonly paths: LocalPathList }
  | { readonly kind: 'hunks'; readonly selection: HunkSelectionParams; readonly context: number };

/** `discard`. */
export interface DiscardParams {
  readonly target: DiscardTarget;
  /** Also drop staged changes of the paths (reset them to HEAD). */
  readonly staged: boolean;
  /** Also delete untracked files under the paths. */
  readonly untracked: boolean;
  /** With `untracked`: delete ignored files too. */
  readonly ignored: boolean;
}

/** `clean`: delete untracked files (`git clean`). */
export interface CleanParams {
  /** Restrict to these paths (every untracked file when absent). */
  readonly paths?: readonly string[] | undefined;
  readonly directories: boolean;
  readonly ignored: boolean;
}

/** `revertHunkFromCommit`: reverse-apply part of a commit's change. */
export interface RevertHunkFromCommitParams {
  readonly oid: string;
  readonly selection: HunkSelectionParams;
  readonly context: number;
  /** Apply to the index as well (`git apply --index`). */
  readonly toIndex: boolean;
}

/** `restoreFromCommit`: files as they were in a commit. */
export interface RestoreFromCommitParams {
  readonly oid: string;
  readonly paths: readonly string[];
  /** Update the index too (default true, like `git checkout <commit> -- <paths>`). */
  readonly staged: boolean;
}

/** `commit`. */
export interface CommitParams {
  readonly message: string;
  readonly amend: boolean;
  readonly noVerify: boolean;
  /** `true` signs, `false` never signs, absent follows `commit.gpgSign`. */
  readonly sign?: boolean | undefined;
  /** Added as `Co-authored-by:` trailers (deduplicated by e-mail). */
  readonly coAuthors: readonly Identity[];
  readonly allowEmpty: boolean;
}

/** `commit.amendMessage`: rewords HEAD, keeping its tree (staged changes are not included). */
export interface AmendMessageParams {
  readonly message: string;
  readonly noVerify: boolean;
}

/** `branch.create`. */
export interface BranchCreateParams {
  readonly name: string;
  /** Default HEAD. */
  readonly startPoint?: string | undefined;
  /** Move an existing branch (never the checked-out one). */
  readonly force: boolean;
  /** Set the upstream when `startPoint` is a remote-tracking branch. */
  readonly track: boolean;
}

/** Result of `branch.create`. */
export interface BranchCreateResult {
  readonly ref: string;
  readonly oid: string;
  /** Where the branch pointed before when `force` moved it. */
  readonly previous?: string | undefined;
  /** The upstream set by `track`. */
  readonly upstream?: string | undefined;
}

/** `branch.delete`. */
export interface BranchDeleteParams {
  readonly names: readonly string[];
  /** Delete unmerged branches too. */
  readonly force: boolean;
  /** The names are remote-tracking branches (`origin/x`); only the local refs are deleted. */
  readonly remote: boolean;
}

/** One deleted branch (what undo re-creates). */
export interface DeletedBranch {
  readonly ref: string;
  readonly oid: string;
  readonly upstream?: string | undefined;
}

/** Result of `branch.delete`. */
export interface BranchDeleteResult {
  readonly deleted: readonly DeletedBranch[];
}

/** `branch.rename`. */
export interface BranchRenameParams {
  readonly from: string;
  readonly to: string;
  readonly force: boolean;
}

/** Result of `branch.rename`. */
export interface BranchRenameResult {
  readonly from: string;
  readonly to: string;
  readonly oid: string;
  /** Where `to` pointed before `force` replaced it. */
  readonly replaced?: string | undefined;
}

/** What checkout does with local changes (Strategy). */
export type CheckoutPolicy = 'refuse' | 'autostash' | 'force';

/** `branch.checkout`. */
export interface CheckoutParams {
  /** Local branch (switch to it), or any revision (detached HEAD). */
  readonly target: string;
  readonly policy: CheckoutPolicy;
  /** Create this branch at `target` and switch to it. */
  readonly createBranch?: string | undefined;
  /** Detach even when `target` is a local branch. */
  readonly detach: boolean;
}

/** Result of `branch.checkout`. */
export interface CheckoutResult {
  readonly head: {
    readonly kind: 'branch' | 'detached';
    readonly ref?: string | undefined;
    readonly oid: string;
  };
  /** The branch created by `createBranch`. */
  readonly created?: string | undefined;
  /** `autostash`: the stash that could not be re-applied (left in the stash list). */
  readonly stashLeft?: string | undefined;
}

/** `branch.setUpstream`. */
export interface SetUpstreamParams {
  readonly branch: string;
  /** Remote-tracking branch (`origin/main` or `refs/remotes/origin/main`); `null` unsets. */
  readonly upstream: string | null;
}

/** Result of `branch.setUpstream`. */
export interface SetUpstreamResult {
  readonly branch: string;
  readonly previous: string | null;
  readonly upstream: string | null;
}

/** `tag.create`. */
export interface TagCreateParams {
  readonly name: string;
  /** Default HEAD. */
  readonly target?: string | undefined;
  /** Annotated tag message; lightweight when absent. */
  readonly message?: string | undefined;
  readonly sign?: boolean | undefined;
  readonly force: boolean;
}

/** `tag.delete`. */
export interface TagDeleteParams {
  readonly names: readonly string[];
}

/** `tag.rename` (create at the same target, then delete; annotations are re-created). */
export interface TagRenameParams {
  readonly from: string;
  readonly to: string;
}

/** `tag.move` (annotations are re-created at the new target). */
export interface TagMoveParams {
  readonly name: string;
  readonly target: string;
}

/** Result of the tag commands. */
export interface TagResult {
  readonly ref: string;
  /** Object the tag ref points at (the tag object for annotated tags). */
  readonly oid: string;
}

/** `stash.push`. */
export interface StashPushParams {
  readonly message?: string | undefined;
  readonly paths?: readonly string[] | undefined;
  readonly includeUntracked: boolean;
  readonly keepIndex: boolean;
  readonly staged: boolean;
}

/** Result of `stash.push` (`null` oid: nothing to stash). */
export interface StashPushResult {
  readonly oid: string | null;
  readonly message?: string | undefined;
}

/** `stash.apply` / `stash.pop`. */
export interface StashApplyParams {
  readonly index: number;
  readonly reinstateIndex: boolean;
}

/** A stash entry as the undo of pop/drop/rename re-creates it. */
export interface StashEntryRecord {
  readonly index: number;
  readonly oid: string;
  /** The reflog subject (`On main: message`). */
  readonly message: string;
}

/** Result of `stash.apply`, `stash.pop` and `stash.applyPaths`. */
export interface StashApplyResult {
  readonly entry: StashEntryRecord;
}

/** `stash.drop` (several entries: bulk delete). */
export interface StashDropParams {
  readonly indices: readonly number[];
}

/** Result of `stash.drop`. */
export interface StashDropResult {
  readonly dropped: readonly StashEntryRecord[];
}

/** `stash.applyPaths`. */
export interface StashApplyPathsParams {
  readonly index: number;
  readonly paths: readonly string[];
  readonly staged: boolean;
}

/** `stash.rename`. */
export interface StashRenameParams {
  readonly index: number;
  readonly message: string;
}

/** Result of `stash.rename`. */
export interface StashRenameResult {
  readonly previous: StashEntryRecord;
  readonly renamed: StashEntryRecord;
}

/** `reset` modes (Strategy). */
export type LocalResetMode = 'soft' | 'mixed' | 'hard' | 'keep';

/** `reset`. */
export interface ResetParams {
  readonly target: string;
  readonly mode: LocalResetMode;
}

/** Result of `reset`. */
export interface ResetResult {
  readonly from: string;
  readonly to: string;
}

/** `revert`. */
export interface RevertParams {
  readonly oids: readonly string[];
  readonly noCommit: boolean;
  readonly mainline?: number | undefined;
}

/** Result of `revert`: the new HEAD (unchanged with `noCommit`). */
export interface RevertResult {
  readonly head: string;
}

/** `worktree.add`. */
export interface WorktreeAddParams {
  /** Native absolute path of the new worktree. */
  readonly path: string;
  readonly branch?: string | undefined;
  readonly newBranch?: string | undefined;
  readonly commitish?: string | undefined;
  readonly detach: boolean;
  readonly force: boolean;
}

/** Result of `worktree.add`. */
export interface WorktreeAddResult {
  readonly path: string;
  readonly head?: string | undefined;
  readonly branch?: string | undefined;
  readonly createdBranch?: string | undefined;
}

/** `worktree.remove`. */
export interface WorktreeRemoveParams {
  readonly path: string;
  readonly force: boolean;
  /** Also delete the branch that was checked out there. */
  readonly deleteBranch: boolean;
}

/** Result of `worktree.remove` (what undo re-creates; the files are not restored). */
export interface WorktreeRemoveResult {
  readonly path: string;
  readonly head?: string | undefined;
  readonly branch?: string | undefined;
  readonly locked?: { readonly reason?: string } | undefined;
  readonly deletedBranch?: DeletedBranch | undefined;
}

/** `worktree.lock`. */
export interface WorktreeLockParams {
  readonly path: string;
  readonly reason?: string | undefined;
}

/** `worktree.unlock`. */
export interface WorktreePathParams {
  readonly path: string;
}

/** Result of `worktree.lock` / `worktree.unlock`: the lock state before. */
export interface WorktreeLockResult {
  readonly path: string;
  readonly wasLocked: boolean;
  readonly previousReason?: string | undefined;
}

/** `worktree.prune` (not undoable: administrative data is gone). */
export type WorktreePruneParams = Readonly<Record<string, never>>;

/** `submodule.add`. */
export interface SubmoduleAddParams {
  readonly url: string;
  readonly path: string;
  readonly name?: string | undefined;
  readonly branch?: string | undefined;
}

/** Result of `submodule.add` / `submodule.remove`. */
export interface SubmoduleResult {
  readonly name: string;
  readonly path: string;
  readonly url?: string | undefined;
}

/** `submodule.init`. */
export interface SubmoduleInitParams {
  readonly paths?: readonly string[] | undefined;
}

/** Result of `submodule.init`: submodules that were not initialised before. */
export interface SubmoduleInitResult {
  readonly initialized: readonly { readonly name: string; readonly path: string }[];
}

/** `submodule.update` (not undoable: submodule checkouts are not restored). */
export interface SubmoduleUpdateParams {
  readonly paths?: readonly string[] | undefined;
  readonly init: boolean;
  readonly recursive: boolean;
}

/** `submodule.remove`. */
export interface SubmoduleRemoveParams {
  readonly path: string;
}

/** Which ignore file `ignore.add` edits. */
export type IgnoreFile = 'root' | 'nested' | 'exclude';

/** `ignore.add`. */
export interface IgnoreAddParams {
  /** A gitignore pattern; with `nested`, a path pattern whose directory gets the `.gitignore`. */
  readonly pattern: string;
  readonly file: IgnoreFile;
}

/** Result of `ignore.add` (`previous` `null`: the file did not exist). */
export interface IgnoreAddResult {
  /** The edited file: repository-relative, or `.git/info/exclude` relative to the git dir. */
  readonly file: string;
  /** The line written (`null` when the pattern was already there). */
  readonly line: string | null;
  readonly previous: string | null;
  readonly content: string;
}

/** `ignore.stopTracking` (`git rm --cached`). */
export interface StopTrackingParams {
  readonly paths: readonly string[];
}

/** `hooks.setHooksPath` (`core.hooksPath`; `null` restores the default). */
export interface HooksPathParams {
  readonly path: string | null;
}

/** Result of `hooks.setHooksPath`. */
export interface HooksPathResult {
  readonly previous: string | null;
  readonly path: string | null;
}

/** `hooks.setEnabled`. */
export interface HooksEnabledParams {
  readonly name: string;
  readonly enabled: boolean;
}

/** Result of `hooks.setEnabled`. */
export interface HooksEnabledResult {
  readonly name: string;
  readonly wasEnabled: boolean;
  readonly enabled: boolean;
}

/** Parameters of each local command kind (the `params` of its `CommandSpec`). */
export interface LocalCommandParams {
  stage: StagePathsParams;
  unstage: StagePathsParams;
  stageHunks: StageHunksParams;
  unstageHunks: StageHunksParams;
  applyPatch: ApplyPatchParams;
  discard: DiscardParams;
  clean: CleanParams;
  revertHunkFromCommit: RevertHunkFromCommitParams;
  restoreFromCommit: RestoreFromCommitParams;
  commit: CommitParams;
  'commit.amendMessage': AmendMessageParams;
  'branch.create': BranchCreateParams;
  'branch.delete': BranchDeleteParams;
  'branch.rename': BranchRenameParams;
  'branch.checkout': CheckoutParams;
  'branch.setUpstream': SetUpstreamParams;
  'tag.create': TagCreateParams;
  'tag.delete': TagDeleteParams;
  'tag.rename': TagRenameParams;
  'tag.move': TagMoveParams;
  'stash.push': StashPushParams;
  'stash.apply': StashApplyParams;
  'stash.pop': StashApplyParams;
  'stash.drop': StashDropParams;
  'stash.applyPaths': StashApplyPathsParams;
  'stash.rename': StashRenameParams;
  reset: ResetParams;
  revert: RevertParams;
  'worktree.add': WorktreeAddParams;
  'worktree.remove': WorktreeRemoveParams;
  'worktree.lock': WorktreeLockParams;
  'worktree.unlock': WorktreePathParams;
  'worktree.prune': WorktreePruneParams;
  'submodule.add': SubmoduleAddParams;
  'submodule.init': SubmoduleInitParams;
  'submodule.update': SubmoduleUpdateParams;
  'submodule.remove': SubmoduleRemoveParams;
  'ignore.add': IgnoreAddParams;
  'ignore.stopTracking': StopTrackingParams;
  'hooks.setHooksPath': HooksPathParams;
  'hooks.setEnabled': HooksEnabledParams;
}

/** Result value of each local command kind (`CommandResult.value`). */
export interface LocalCommandResults {
  stage: undefined;
  unstage: undefined;
  stageHunks: undefined;
  unstageHunks: undefined;
  applyPatch: undefined;
  discard: undefined;
  clean: readonly string[];
  revertHunkFromCommit: undefined;
  restoreFromCommit: undefined;
  commit: Oid;
  'commit.amendMessage': Oid;
  'branch.create': BranchCreateResult;
  'branch.delete': BranchDeleteResult;
  'branch.rename': BranchRenameResult;
  'branch.checkout': CheckoutResult;
  'branch.setUpstream': SetUpstreamResult;
  'tag.create': TagResult;
  'tag.delete': { readonly deleted: readonly TagResult[] };
  'tag.rename': TagResult;
  'tag.move': TagResult & { readonly previous: string };
  'stash.push': StashPushResult;
  'stash.apply': StashApplyResult;
  'stash.pop': StashApplyResult;
  'stash.drop': StashDropResult;
  'stash.applyPaths': StashApplyResult;
  'stash.rename': StashRenameResult;
  reset: ResetResult;
  revert: RevertResult;
  'worktree.add': WorktreeAddResult;
  'worktree.remove': WorktreeRemoveResult;
  'worktree.lock': WorktreeLockResult;
  'worktree.unlock': WorktreeLockResult;
  'worktree.prune': undefined;
  'submodule.add': SubmoduleResult;
  'submodule.init': SubmoduleInitResult;
  'submodule.update': undefined;
  'submodule.remove': SubmoduleResult;
  'ignore.add': IgnoreAddResult;
  'ignore.stopTracking': undefined;
  'hooks.setHooksPath': HooksPathResult;
  'hooks.setEnabled': HooksEnabledResult;
}

/** A local command kind. */
export type LocalCommandKind = keyof LocalCommandParams;
