//! Rewrite ports (architecture.md §5, implementation-plan.md M-29): conflicts, merge, rebase,
//! cherry-pick, the sequencer and external merge tools, with the records they exchange.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/git-cli-engine/src/rewrite/types.ts`. The structural copies in
//! `packages/application/src/rewrite/ports.ts` are the same traits here.
//!
//! Common failures, not repeated per method: `IndexLocked`, `OperationInProgress` (another
//! operation blocks the command), `InvalidArgument` (refused before git runs),
//! `UnknownRevision`, `WouldOverwrite` (local changes block the command before anything
//! changed), `HookRejected`, `GitFailed`, `Cancelled` / `Timeout` (a write is only cancelled
//! while queued; once git runs it completes and its outcome is reported).
//!
//! A command that stops part-way (conflicts, an `edit` or `break` in the todo, a failed `exec`,
//! a commit that became empty) is not an error: it returns `Ok` with a stopped outcome
//! ([`StoppedOutcome`]) that carries the operation state and the conflicted paths, and the
//! operation is continued, skipped or aborted through [`SequencerPort`].

use std::path::PathBuf;

use gitaverse_domain::{
    ConflictKind, Oid, RefName, RepoRelativePath, RepositoryInfo, RepositoryOperationState, Revspec,
};
use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------------------------
// Conflicts
// ---------------------------------------------------------------------------------------------

/// One index stage of a conflicted path (`ls-files -u`, `merge-tree` conflicted file info).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageInfo {
    /// Octal mode: `100644`, `100755`, `120000` (symlink) or `160000` (submodule).
    pub mode: String,
    /// The stage's object.
    pub oid: Oid,
}

/// What kind of object a conflicted path holds (from the modes of its stages).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictEntryType {
    /// Regular files only.
    File,
    /// A stage is a symbolic link (and none is a gitlink).
    Symlink,
    /// A stage is a gitlink.
    Submodule,
}

/// A conflicted path and its stages: 1 = base, 2 = ours, 3 = theirs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictEntry {
    /// The conflicted path.
    pub path: RepoRelativePath,
    /// The path was not valid UTF-8 and was decoded lossily.
    pub path_lossy: bool,
    /// The same classification as `git status` (from which stages exist).
    pub kind: ConflictKind,
    /// `Submodule` when any stage is a gitlink, else `Symlink` when any is a link, else
    /// `File`.
    #[serde(rename = "type")]
    pub entry_type: ConflictEntryType,
    /// Stage 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<StageInfo>,
    /// Stage 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours: Option<StageInfo>,
    /// Stage 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<StageInfo>,
}

/// The content of one stage (TS `StageContent extends StageInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageContent {
    /// Octal mode, as in [`StageInfo`].
    pub mode: String,
    /// The stage's object.
    pub oid: Oid,
    /// Blob size in bytes (`0` for a submodule stage, which has no blob in this repository).
    pub size: u64,
    /// Blob bytes, at most `max_bytes` of them; empty for a submodule stage.
    pub bytes: Vec<u8>,
    /// The bytes were cut at `max_bytes`.
    pub truncated: bool,
}

/// The stages of one conflicted path with their contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictStages {
    /// The conflicted path.
    pub path: RepoRelativePath,
    /// The `git status` classification.
    pub kind: ConflictKind,
    /// The object kind.
    #[serde(rename = "type")]
    pub entry_type: ConflictEntryType,
    /// Stage 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<StageContent>,
    /// Stage 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours: Option<StageContent>,
    /// Stage 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<StageContent>,
}

/// Options of [`ConflictPort::stages`] (TS `StageReadOptions extends CallOptions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StageReadOptions {
    /// Byte cap per stage; 16 MiB when `None`. `truncated` reports a cut.
    pub max_bytes: Option<u64>,
}

/// Which side a quick resolve takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictSide {
    /// Stage 2.
    Ours,
    /// Stage 3.
    Theirs,
}

/// Conflicted paths of the index and how to resolve them (F-090, F-091).
pub trait ConflictPort: Send + Sync {
    /// Every unmerged path (`git ls-files -u -z`), sorted by path as git lists them.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConflictEntry>>>;

    /// The stages of one conflicted path with their blob contents (read through the
    /// `cat-file --batch-command` pool).
    ///
    /// # Errors
    ///
    /// `NotFound` when the path is not conflicted.
    fn stages<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        read: &'a StageReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ConflictStages>>;

    /// Resolves every path to one side: the index gets that side's stage (or loses the path
    /// when the side deleted it) and the worktree file is rewritten from it (removed for a
    /// deletion; a submodule's checkout is left alone). The paths are resolved afterwards, so
    /// no [`mark_resolved`](Self::mark_resolved) is needed.
    ///
    /// # Errors
    ///
    /// `NotFound` (nothing changes) when a path is not conflicted.
    fn take_side<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [RepoRelativePath],
        side: ConflictSide,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Stages the worktree state of the paths (`git add -A`), deletions included.
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn mark_resolved<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        paths: &'a [RepoRelativePath],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

// ---------------------------------------------------------------------------------------------
// Outcomes
// ---------------------------------------------------------------------------------------------

/// Why a command stopped before finishing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    /// Unmerged paths need resolving.
    Conflicts,
    /// An `edit` todo item (amend, then continue).
    Edit,
    /// A `break` todo item.
    Break,
    /// An `exec` todo item failed.
    Exec,
    /// A picked commit became empty (skip it, or continue to keep it empty).
    Empty,
    /// A hook refused the commit (e.g. `pre-merge-commit`); the result is staged.
    Hook,
    /// Anything else git stopped for (e.g. an untracked file in the way of a later commit).
    Other,
}

/// A command stopped part-way; continue, skip or abort it through [`SequencerPort`]. TS
/// `{ status: 'stopped', ... }`: the `status` tag is the variant of the enclosing outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedOutcome {
    /// Why it stopped.
    pub reason: StopReason,
    /// The operation now in progress (`None` for a conflicted `merge --squash`).
    pub operation: RepositoryOperationState,
    /// Unmerged paths (empty unless `reason` is `Conflicts`).
    pub conflicts: Vec<ConflictEntry>,
    /// HEAD where git stopped (`None` when unborn).
    pub head: Option<Oid>,
}

/// Result of [`MergePort::merge`], tagged by `status` as in TypeScript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum MergeOutcome {
    /// HEAD moved to the source.
    FastForward {
        /// The new HEAD.
        head: Option<Oid>,
    },
    /// A merge commit was made.
    Merged {
        /// The new HEAD.
        head: Option<Oid>,
    },
    /// Nothing to merge.
    UpToDate {
        /// HEAD.
        head: Option<Oid>,
    },
    /// `merge --squash`: the changes are staged, nothing was committed (F-099).
    Squashed {
        /// HEAD (unchanged).
        head: Option<Oid>,
    },
    /// The merge stopped.
    Stopped(StoppedOutcome),
}

/// With autostash: whether the stashed changes came back cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutostashOutcome {
    /// The stash applied cleanly.
    Applied,
    /// Applying the stash conflicted (the stash is kept).
    Conflicted,
}

/// Result of a rebase, a cherry-pick and of continuing or skipping, tagged by `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SequenceOutcome {
    /// Every step ran.
    Completed {
        /// The new HEAD.
        head: Option<Oid>,
        /// With autostash: how the stash came back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        autostash: Option<AutostashOutcome>,
    },
    /// Nothing to replay (the branch already contains the target).
    UpToDate {
        /// HEAD.
        head: Option<Oid>,
    },
    /// The command stopped.
    Stopped(StoppedOutcome),
}

// ---------------------------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------------------------

/// Fast-forward policy of a merge (TS `ff: 'auto' | 'only' | 'no'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FastForwardMode {
    /// Fast-forward when possible.
    #[default]
    Auto,
    /// Fail unless a fast-forward is possible (`--ff-only`).
    Only,
    /// Always create a merge commit (`--no-ff`).
    No,
}

/// Options of [`MergePort::merge`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOptions {
    /// What to merge into HEAD (a branch name, a full ref or an object id).
    pub source: Revspec,
    /// Fast-forward policy.
    pub ff: FastForwardMode,
    /// Stage the result without committing (`--squash`); cannot combine with
    /// [`FastForwardMode::No`].
    pub squash: bool,
    /// Merge commit message (through a temporary file under the git directory, never in
    /// argv); git's default message when `None`.
    pub message: Option<String>,
    /// Additive: allow merging histories without a common ancestor.
    pub allow_unrelated_histories: bool,
    /// Additive: skip the `pre-merge-commit` and `commit-msg` hooks.
    pub no_verify: bool,
}

impl MergeOptions {
    /// Merges `source` with the fast-forward policy `ff` and every other option off.
    pub fn new(source: Revspec, ff: FastForwardMode) -> Self {
        Self {
            source,
            ff,
            squash: false,
            message: None,
            allow_unrelated_histories: false,
            no_verify: false,
        }
    }
}

/// One informational message of `git merge-tree` (conflict type and text, with the paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeMessage {
    /// The paths the message is about.
    pub paths: Vec<RepoRelativePath>,
    /// git's type token, e.g. `Auto-merging`, `CONFLICT (contents)`,
    /// `CONFLICT (rename/delete)`.
    #[serde(rename = "type")]
    pub message_type: String,
    /// The message text.
    pub message: String,
}

/// Result of [`MergePort::preview`]: the merge computed without touching index or worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergePreview {
    /// The merged tree (with conflict markers in conflicted files), in the object store.
    pub tree: Oid,
    /// No conflict.
    pub clean: bool,
    /// The conflicted paths.
    pub conflicts: Vec<ConflictEntry>,
    /// git's informational messages.
    pub messages: Vec<MergeMessage>,
}

/// Merging (F-085, F-086, F-098, F-099).
pub trait MergePort: Send + Sync {
    /// `git merge` into HEAD.
    ///
    /// # Errors
    ///
    /// `NonFastForward` for [`FastForwardMode::Only`] when HEAD diverged,
    /// `UnrelatedHistories`, `WouldOverwrite`, `InvalidArgument` for incompatible options.
    fn merge<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        merge: &'a MergeOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergeOutcome>>;

    /// `git merge-tree --write-tree` of `ours` and `theirs` (conflict prevention): nothing but
    /// objects is written. `base` forces the merge base (`--merge-base`, git 2.40+; `None` lets
    /// git compute it). Cancellation kills git.
    ///
    /// # Errors
    ///
    /// `UnrelatedHistories`, `Unsupported` (`base` on git older than 2.40).
    fn preview<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        base: Option<&'a Revspec>,
        ours: &'a Revspec,
        theirs: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergePreview>>;
}

// ---------------------------------------------------------------------------------------------
// Rebase
// ---------------------------------------------------------------------------------------------

/// Actions of a todo item that replays a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RebaseCommitAction {
    /// `pick`.
    Pick,
    /// `reword`.
    Reword,
    /// `edit`.
    Edit,
    /// `squash`.
    Squash,
    /// `fixup`.
    Fixup,
    /// `drop`.
    Drop,
}

/// `fixup` only: whose message the group keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FixupMessage {
    /// Plain `fixup`: this commit's message is discarded.
    #[default]
    Discard,
    /// `fixup -C`: this commit's message replaces the group's.
    Use,
}

/// The fields of a todo item that replays a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseCommitItem {
    /// The commit to replay.
    pub oid: Oid,
    /// Shown after the id (informational; line breaks are replaced by spaces).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The new message: required for `reword`; for the last `squash`/`fixup` of a group it
    /// replaces the combined message (a `fixup` with a message is written as `fixup -c`).
    /// Refused on other items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `fixup` only; `Discard` when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixup_message: Option<FixupMessage>,
}

impl RebaseCommitItem {
    /// An item for `oid` with no subject, message or fixup option.
    pub fn new(oid: Oid) -> Self {
        Self {
            oid,
            subject: None,
            message: None,
            fixup_message: None,
        }
    }
}

/// One line of an interactive rebase todo (CLI-compatible, `git rebase -i`), tagged by
/// `action` with git's command names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum RebaseTodoItem {
    /// `pick <oid>`.
    Pick(RebaseCommitItem),
    /// `reword <oid>`.
    Reword(RebaseCommitItem),
    /// `edit <oid>`.
    Edit(RebaseCommitItem),
    /// `squash <oid>`.
    Squash(RebaseCommitItem),
    /// `fixup [-C|-c] <oid>`.
    Fixup(RebaseCommitItem),
    /// `drop <oid>`.
    Drop(RebaseCommitItem),
    /// Runs a shell command (one line); the rebase stops when it fails.
    Exec {
        /// The command line.
        command: String,
    },
    /// `break`.
    Break,
    /// `label <name>` (`--rebase-merges` todo).
    Label {
        /// The label.
        label: String,
    },
    /// `reset <name|oid>` (`--rebase-merges` todo).
    Reset {
        /// The label or object id.
        label: String,
    },
    /// `merge [-C|-c <original>] <label>...`: re-creates a merge of the labelled heads.
    Merge {
        /// The labelled heads.
        heads: Vec<String>,
        /// The original merge commit, whose message is reused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original: Option<Oid>,
        /// A new message for the merge commit (needs `original`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// `update-ref <ref>`: moves a branch to the commit replayed before it (`--update-refs`).
    UpdateRef {
        /// The branch to move.
        #[serde(rename = "ref")]
        ref_name: RefName,
    },
}

impl RebaseTodoItem {
    /// The action and fields of an item that replays a commit; `None` for the others.
    pub fn as_commit(&self) -> Option<(RebaseCommitAction, &RebaseCommitItem)> {
        match self {
            Self::Pick(item) => Some((RebaseCommitAction::Pick, item)),
            Self::Reword(item) => Some((RebaseCommitAction::Reword, item)),
            Self::Edit(item) => Some((RebaseCommitAction::Edit, item)),
            Self::Squash(item) => Some((RebaseCommitAction::Squash, item)),
            Self::Fixup(item) => Some((RebaseCommitAction::Fixup, item)),
            Self::Drop(item) => Some((RebaseCommitAction::Drop, item)),
            Self::Exec { .. }
            | Self::Break
            | Self::Label { .. }
            | Self::Reset { .. }
            | Self::Merge { .. }
            | Self::UpdateRef { .. } => None,
        }
    }

    /// The item that replays `item` with `action`.
    pub fn commit(action: RebaseCommitAction, item: RebaseCommitItem) -> Self {
        match action {
            RebaseCommitAction::Pick => Self::Pick(item),
            RebaseCommitAction::Reword => Self::Reword(item),
            RebaseCommitAction::Edit => Self::Edit(item),
            RebaseCommitAction::Squash => Self::Squash(item),
            RebaseCommitAction::Fixup => Self::Fixup(item),
            RebaseCommitAction::Drop => Self::Drop(item),
        }
    }
}

/// A complete interactive rebase todo, in execution order.
pub type RebaseTodo = Vec<RebaseTodoItem>;

/// Replays only `from..to` (exclusive `from`) onto `onto` (or the upstream); `to` is a branch,
/// which is checked out first (HEAD when `None`). F-100.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseRange {
    /// Exclusive lower bound.
    pub from: Revspec,
    /// The branch to rebase; HEAD when `None`.
    pub to: Option<RefName>,
}

/// `--rebase-merges` (TS `rebaseMerges?: boolean | 'rebase-cousins'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RebaseMerges {
    /// Linearise merges (TS absent or `false`).
    #[default]
    Off,
    /// `--rebase-merges` (TS `true`).
    On,
    /// `--rebase-merges=rebase-cousins`.
    RebaseCousins,
}

/// Options of [`RebasePort::start`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RebaseStartOptions {
    /// The upstream: commits of HEAD not in it are replayed onto it (required unless `root`).
    pub upstream: Option<Revspec>,
    /// Replays onto this commit instead of `upstream` (`--onto`).
    pub onto: Option<Revspec>,
    /// Replays only a range.
    pub range: Option<RebaseRange>,
    /// Interactive rebase with exactly this todo (F-088); messages go through the bridge.
    pub interactive: Option<RebaseTodo>,
    /// `--rebase-merges`.
    pub rebase_merges: RebaseMerges,
    /// Rebase every commit down to the root (`--root`); excludes `upstream` and `range`.
    pub root: bool,
    /// `Some(true)` → `--autostash`, `Some(false)` → `--no-autostash`, `None` →
    /// `rebase.autoStash`.
    pub autostash: Option<bool>,
    /// Additive: `--update-refs` (move branches that point into the rebased commits).
    pub update_refs: bool,
}

/// Rebasing (F-087, F-088, F-095, F-100).
pub trait RebasePort: Send + Sync {
    /// `git rebase`.
    ///
    /// # Errors
    ///
    /// `UnstagedChanges` (dirty tree without autostash), `InvalidArgument` for an inconsistent
    /// option set or todo.
    fn start<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rebase: &'a RebaseStartOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>>;
}

// ---------------------------------------------------------------------------------------------
// Cherry-pick
// ---------------------------------------------------------------------------------------------

/// Options of [`CherryPickPort::pick`].
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per git option, as in the TypeScript option record"
)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CherryPickOptions {
    /// Commits to apply in this order (at least one).
    pub oids: Vec<Oid>,
    /// Parent number (1-based) when picking a merge (`-m`).
    pub mainline: Option<u32>,
    /// Apply to index and worktree only (`-n`).
    pub no_commit: bool,
    /// Append "(cherry picked from commit …)" (`-x`).
    pub record_origin: bool,
    /// Allow commits that were empty originally (`--allow-empty`).
    pub allow_empty: bool,
    /// Keep commits that become empty (`--keep-redundant-commits`).
    pub keep_redundant: bool,
}

/// Cherry-picking (F-089, F-096).
pub trait CherryPickPort: Send + Sync {
    /// `git cherry-pick`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a merge without `mainline` or an empty `oids`.
    fn pick<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        pick: &'a CherryPickOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>>;
}

// ---------------------------------------------------------------------------------------------
// Sequencer
// ---------------------------------------------------------------------------------------------

/// What is in progress and where it stopped (F-090 banner).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequencerState {
    /// The operation in progress.
    pub operation: RepositoryOperationState,
    /// Unmerged paths.
    pub conflicts: Vec<ConflictEntry>,
    /// For a rebase stopped at `edit`, `break` or a failed pick: the commit it stopped at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<Oid>,
    /// For an interactive rebase: the remaining todo lines (as git keeps them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u32>,
}

/// Continuing, skipping and aborting the operation in progress (F-087, F-090).
pub trait SequencerPort: Send + Sync {
    /// Additive: the operation in progress, its conflicts and position (also after a crash).
    ///
    /// # Errors
    ///
    /// The common failures of the module.
    fn state<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequencerState>>;

    /// `git <op> --continue`. TS `continue` (a Rust keyword).
    ///
    /// # Errors
    ///
    /// `Conflict` (reason `unresolvedConflicts`, nothing ran) while unmerged paths remain,
    /// `PreconditionFailed` (reason `noOperation`) when nothing is in progress.
    fn continue_operation<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>>;

    /// `git <op> --skip` (rebase, cherry-pick, revert).
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (reason `skipUnsupported`) for a merge.
    fn skip<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>>;

    /// `git <op> --abort`: restores the state before the operation.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (reason `noOperation`) when nothing is in progress.
    fn abort<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

// ---------------------------------------------------------------------------------------------
// Merge tool
// ---------------------------------------------------------------------------------------------

/// An external merge tool (F-097) as a program and argument template; never a shell string.
/// Arguments may contain `$BASE`, `$LOCAL`, `$REMOTE` and `$MERGED` (or `${BASE}` …), replaced
/// by absolute file paths.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeToolCommand {
    /// The program.
    pub executable: PathBuf,
    /// The argument template.
    pub args: Vec<String>,
    /// The tool's exit code says whether the merge succeeded (else: did `MERGED` change?).
    #[serde(default)]
    pub trust_exit_code: bool,
}

/// Result of [`MergeToolPort::launch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeToolResult {
    /// The tool's exit code (`None` when a signal ended it).
    pub exit_code: Option<i32>,
    /// Exit 0 with `trust_exit_code`; otherwise the merged file was saved with new content.
    pub resolved: bool,
}

/// Launching an external merge tool on one conflicted file (F-097).
pub trait MergeToolPort: Send + Sync {
    /// Writes the base, ours and theirs stages to temporary files, runs the tool on them and
    /// the worktree file, waits for it to exit and removes the temporary files. The path stays
    /// unmerged: call [`ConflictPort::mark_resolved`] when `resolved`.
    ///
    /// # Errors
    ///
    /// `NotFound` when the path is not conflicted, `PreconditionFailed` (reason
    /// `mergeToolUnsupported`) for a deletion, symlink or submodule conflict, `Unsupported`
    /// when the engine has no process spawner, the spawner's `NotFound` when the tool is
    /// missing.
    fn launch<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        tool: &'a MergeToolCommand,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergeToolResult>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(c: char) -> Oid {
        Oid::parse(&c.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn outcomes_serialise_tagged_by_status_as_in_typescript() {
        let ff = MergeOutcome::FastForward {
            head: Some(oid('a')),
        };
        let json = serde_json::to_value(&ff).unwrap();
        assert_eq!(json["status"], "fastForward");
        assert_eq!(json["head"], "a".repeat(40));

        let stopped = SequenceOutcome::Stopped(StoppedOutcome {
            reason: StopReason::Conflicts,
            operation: RepositoryOperationState::None,
            conflicts: Vec::new(),
            head: None,
        });
        let json = serde_json::to_value(&stopped).unwrap();
        assert_eq!(json["status"], "stopped");
        assert_eq!(json["reason"], "conflicts");
        assert_eq!(json["head"], serde_json::Value::Null);
        let back: SequenceOutcome = serde_json::from_value(json).unwrap();
        assert_eq!(back, stopped);

        let up = SequenceOutcome::UpToDate { head: None };
        assert_eq!(serde_json::to_value(&up).unwrap()["status"], "upToDate");
    }

    #[test]
    fn todo_items_serialise_with_git_action_names_and_round_trip() {
        let todo: RebaseTodo = vec![
            RebaseTodoItem::Fixup(RebaseCommitItem {
                fixup_message: Some(FixupMessage::Use),
                ..RebaseCommitItem::new(oid('b'))
            }),
            RebaseTodoItem::Break,
            RebaseTodoItem::UpdateRef {
                ref_name: RefName::parse("refs/heads/topic").unwrap(),
            },
        ];
        let json = serde_json::to_value(&todo).unwrap();
        assert_eq!(json[0]["action"], "fixup");
        assert_eq!(json[0]["fixupMessage"], "use");
        assert_eq!(json[1]["action"], "break");
        assert_eq!(json[2]["action"], "update-ref");
        assert_eq!(json[2]["ref"], "refs/heads/topic");
        let back: RebaseTodo = serde_json::from_value(json).unwrap();
        assert_eq!(back, todo);

        for action in [
            RebaseCommitAction::Pick,
            RebaseCommitAction::Reword,
            RebaseCommitAction::Edit,
            RebaseCommitAction::Squash,
            RebaseCommitAction::Fixup,
            RebaseCommitAction::Drop,
        ] {
            let item = RebaseTodoItem::commit(action, RebaseCommitItem::new(oid('c')));
            assert_eq!(item.as_commit().map(|(a, _)| a), Some(action));
            assert_eq!(
                serde_json::to_value(&item).unwrap()["action"],
                serde_json::to_value(action).unwrap()
            );
        }
        assert!(RebaseTodoItem::Break.as_commit().is_none());
    }

    #[test]
    fn conflict_entries_use_the_ts_type_key() {
        let entry = ConflictEntry {
            path: RepoRelativePath::parse("a.txt").unwrap(),
            path_lossy: false,
            kind: ConflictKind::BothModified,
            entry_type: ConflictEntryType::Symlink,
            base: None,
            ours: Some(StageInfo {
                mode: "120000".to_owned(),
                oid: oid('d'),
            }),
            theirs: None,
        };
        let json = serde_json::to_value(&entry).unwrap();
        assert_eq!(json["type"], "symlink");
        assert_eq!(json["pathLossy"], false);
        assert!(json.get("base").is_none());
        let merge = MergeOptions::new(Revspec::parse("main").unwrap(), FastForwardMode::Only);
        assert!(!merge.squash && merge.message.is_none());
        assert_eq!(
            RebaseStartOptions::default().rebase_merges,
            RebaseMerges::Off
        );
    }
}
