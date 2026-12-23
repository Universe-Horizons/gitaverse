//! The contract between the store and the real-repository backend: the port of
//! `apps/desktop/shared/bridge.ts`.
//!
//! In Electron this was the IPC bridge `window.gitaverse` (renderer to main process). In Rust
//! the store calls [`GitBridge`] in process: `gitaverse-ui-repo` implements the repository half
//! over the core (`gitaverse-host`, `gitaverse-api`; TS `electron/repo/service.ts`) and
//! `gitaverse-desktop` completes it with the window half (folder picker, command-line paths,
//! terminal; TS `electron/main.ts`). The IPC channel names and the method allowlist of TS
//! (`channels`, `invokeMethods`) have no counterpart: there is no process boundary to guard.
//!
//! Ported by the wave 6 scaffold, because `gitaverse-ui-model`, `gitaverse-ui-repo` and
//! `gitaverse-desktop` are written against it in parallel.

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, Release, Secret};

use crate::analysis::{
    Analysis, AnalysisError, AnalysisPlan, AnalysisSettingChange, AnalysisSettings, AnalysisTarget,
    CliStatus, KeyStatus, Mark, Phase,
};
use crate::architecture::{
    ArchAges, ArchBaseline, ArchBaselines, ArchCachedFlows, ArchDiscovery, ArchDocument,
    ArchExportPlan, ArchExportRequest, ArchFlows, ArchFlowsPlan, ArchModel, ArchPhase,
    ArchRemovals, ArchRootSummary, ElementId, Excerpt,
};
use crate::fold::Fold;
use crate::folder_repos::{FolderRepo, FolderRepoSummaries, FolderScan};
use crate::init::{FolderSummary, InitDone, InitError, InitRequest, InitTemplates};
use crate::profile::{
    ProfileEdit, ProfileSaveError, ProfileView, RepoIdentityOverride, SshKeyChoice, SshKeyFiles,
};
use crate::state::FileArea;
use crate::types::{
    Author, BranchRef, Churn, Commit, FileChange, FileStat, Hunk, Lane, Stash, WipFile,
};
use crate::worktrees::{Worktree, WorktreeLoss, WorktreeSource};

/// A failure, already rendered to a user-facing sentence (TS `BridgeError`).
///
/// Like the API client's `ErrorDto` (rust-coding-standards.md §14.3) this is not an `AppError`:
/// the message was rendered by the backend (TS `renderMessage`) and only shown.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BridgeError {
    /// The core's error code (`NotARepository`, `Conflict`, ...).
    pub code: String,
    /// The user-facing sentence.
    pub message: String,
}

/// The result of a bridge call (TS `BridgeResult<T>`).
pub type BridgeResult<T> = Result<T, BridgeError>;

/// The kind of an operation in progress (TS `RepoOperation['kind']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperationKind {
    /// `none`.
    None,
    /// `merge`.
    Merge,
    /// `rebase`.
    Rebase,
    /// `cherryPick`.
    CherryPick,
    /// `revert`.
    Revert,
    /// `bisect`.
    Bisect,
}

/// An operation in progress, as git reports it (TS `RepoOperation`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoOperation {
    /// What is in progress.
    pub kind: OperationKind,
    /// Current step.
    pub current: Option<u32>,
    /// Number of steps.
    pub total: Option<u32>,
    /// The commit being rebased onto.
    pub onto: Option<String>,
}

/// A local branch, for the left panel (TS `LocalBranch`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LocalBranch {
    /// Branch name.
    pub name: String,
    /// Tip commit id.
    pub at: String,
    /// Checked out.
    pub current: bool,
    /// Upstream name.
    pub upstream: Option<String>,
    /// Commits ahead of the upstream.
    pub ahead: u32,
    /// Commits behind the upstream.
    pub behind: u32,
    /// Index into `lanes` when the branch has its own lane.
    pub lane: Option<usize>,
}

/// The branches of one remote (TS `RemoteBranches`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteBranches {
    /// Remote name.
    pub remote: String,
    /// Its branches.
    pub branches: Vec<BranchRef>,
}

/// One undo-journal entry, newest last (TS `JournalEntry`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JournalEntry {
    /// Entry id.
    pub id: String,
    /// Label shown in the toolbar.
    pub label: String,
    /// Already undone.
    pub undone: bool,
}

/// How HEAD stands (TS `RepoSnapshot['headState']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeadState {
    /// `branch`.
    Branch,
    /// `detached`.
    Detached,
    /// `unborn`.
    Unborn,
}

/// The core's change counters of a repository, one per change area (refs, HEAD, index,
/// worktree, stash, config, operation state, objects): what a `repo.changed` event reported, or
/// what the core had counted when a snapshot started reading. Each counter only grows, so a
/// snapshot that started at counters [`covering`](Self::covers) an event's already shows that
/// change (Rust addition: the store skips the event instead of reloading).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RepoGenerations(pub [u64; 8]);

impl RepoGenerations {
    /// Every counter is at least `other`'s.
    pub fn covers(&self, other: &Self) -> bool {
        self.0.iter().zip(&other.0).all(|(a, b)| a >= b)
    }

    /// The larger of each counter.
    #[must_use]
    pub fn max(mut self, other: &Self) -> Self {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a = (*a).max(*b);
        }
        self
    }

    /// The larger of each counter in `areas`; the others stay.
    #[must_use]
    pub fn max_in(mut self, other: &Self, areas: ChangedAreas) -> Self {
        for (i, (a, b)) in self.0.iter_mut().zip(&other.0).enumerate() {
            if areas.0 & (1 << i) != 0 {
                *a = (*a).max(*b);
            }
        }
        self
    }
}

/// A set of the core's change areas, one bit each in the order of [`RepoGenerations`] (refs,
/// HEAD, index, worktree, stash, config, operation state, objects): what a `repo.changed`
/// reported, or what a load reads (Rust addition: TS reloaded everything on every change).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ChangedAreas(pub u8);

impl ChangedAreas {
    /// Refs.
    pub const REFS: Self = Self(1);
    /// HEAD.
    pub const HEAD: Self = Self(1 << 1);
    /// The index.
    pub const INDEX: Self = Self(1 << 2);
    /// Worktree files.
    pub const WORKTREE: Self = Self(1 << 3);
    /// The stash.
    pub const STASH: Self = Self(1 << 4);
    /// Configuration.
    pub const CONFIG: Self = Self(1 << 5);
    /// In-progress operation state.
    pub const OP_STATE: Self = Self(1 << 6);
    /// The object database.
    pub const OBJECTS: Self = Self(1 << 7);
    /// Every area: a change whose areas are unknown.
    pub const ALL: Self = Self(u8::MAX);
    /// What [`StatusSnapshot`] shows: the working files, the index and the operation in
    /// progress.
    pub const STATUS: Self = Self(Self::INDEX.0 | Self::WORKTREE.0 | Self::OP_STATE.0);

    /// Both sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Every area of `self` is in `other`.
    pub const fn within(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    /// The sets share an area.
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

/// The working copy of one repository: the part of a [`RepoSnapshot`] that git status gives,
/// loaded alone when only the worktree, the index or the operation state changed (Rust
/// addition: the history, refs and layout stay as they are).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusSnapshot {
    /// The core's session id.
    pub repo_id: String,
    /// Working-copy files.
    pub wip: Vec<WipFile>,
    /// Operation in progress.
    pub operation: RepoOperation,
    /// Conflicted paths.
    pub conflicted: Vec<String>,
    /// The core's counters before the status was read; `None` when unknown.
    pub generations: Option<RepoGenerations>,
}

impl StatusSnapshot {
    /// The status part of a full snapshot.
    pub fn of(snap: &RepoSnapshot) -> Self {
        Self {
            repo_id: snap.repo_id.clone(),
            wip: snap.wip.clone(),
            operation: snap.operation.clone(),
            conflicted: snap.conflicted.clone(),
            generations: snap.generations,
        }
    }
}

/// Everything the window shows for one repository (TS `RepoSnapshot`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSnapshot {
    /// The core's session id.
    pub repo_id: String,
    /// Absolute path.
    pub path: String,
    /// Display name.
    pub name: String,
    /// Commits of the loaded history.
    pub commits: Vec<Commit>,
    /// The work of merged branches folded into its merge commits (Rust addition,
    /// [`crate::fold`]): not in `commits`.
    pub folds: Vec<Fold>,
    /// Lanes.
    pub lanes: Vec<Lane>,
    /// Index into `lanes` of the checked-out branch (or the detached-HEAD lane).
    pub head: usize,
    /// Branch name, or the short SHA when detached, or the unborn branch name.
    pub head_name: String,
    /// How HEAD stands.
    pub head_state: HeadState,
    /// Working-copy files.
    pub wip: Vec<WipFile>,
    /// Stashes.
    pub stashes: Vec<Stash>,
    /// Branches without a lane of their own (shown as pills on their tip).
    pub refs: Vec<BranchRef>,
    /// Local branches.
    pub branches: Vec<LocalBranch>,
    /// Tags.
    pub tags: Vec<BranchRef>,
    /// Remotes and their branches.
    pub remotes: Vec<RemoteBranches>,
    /// Authors by key.
    pub authors: BTreeMap<String, Author>,
    /// Operation in progress.
    pub operation: RepoOperation,
    /// Conflicted paths.
    pub conflicted: Vec<String>,
    /// Undo journal, newest last.
    pub journal: Vec<JournalEntry>,
    /// Commits loaded.
    pub loaded: usize,
    /// Whether the whole history is loaded.
    pub complete: bool,
    /// The core's counters before the snapshot was read; `None` when unknown (Rust addition).
    pub generations: Option<RepoGenerations>,
}

/// Details fetched when a commit is selected (TS `CommitDetail`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    /// Object id.
    pub oid: String,
    /// Message body without trailers.
    pub body: String,
    /// Changed files.
    pub files: Vec<FileChange>,
    /// The changed files with their line counts, rename sources and binary flags (Rust
    /// addition: the changed-files tree).
    pub stats: Arc<[FileStat]>,
    /// Lines and files changed.
    pub churn: Churn,
    /// Co-author keys.
    pub co_authors: Vec<String>,
    /// Authors by key (the commit's author and co-authors).
    pub authors: BTreeMap<String, Author>,
    /// The signature verified as good.
    pub signed: bool,
}

/// What a file diff compares (TS `DiffTarget`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffTarget {
    /// Working copy against the index.
    Unstaged,
    /// Index against HEAD.
    Staged,
    /// A commit against its first parent.
    Commit {
        /// The commit.
        oid: String,
    },
}

/// A file diff (TS `FileDiff`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileDiff {
    /// Repository-relative path.
    pub path: String,
    /// Hunks.
    pub hunks: Vec<Hunk>,
    /// Binary file.
    pub binary: bool,
    /// Set when the diff cannot be shown as text (untracked, binary, too large).
    pub note: Option<String>,
    /// The core cut the diff at the size cap: `hunks` holds the complete hunks before the cut
    /// (their indexes match the whole diff), and the whole diff loads on request.
    pub truncated: bool,
}

/// A selection of lines within one hunk: indexes into the hunk's lines (TS `HunkSelection`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HunkSelection {
    /// Hunk index.
    pub hunk: usize,
    /// Line indexes; `None` selects the whole hunk.
    pub lines: Option<Vec<usize>>,
}

/// Paths of a stage or unstage operation (TS `readonly string[] | 'all'`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PathSet {
    /// These paths.
    Paths(Vec<String>),
    /// Every changed path.
    All,
}

/// What `checkout` does with local changes (TS `'refuse' | 'autostash'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckoutPolicy {
    /// `refuse`.
    Refuse,
    /// `autostash`.
    Autostash,
}

/// How `pull` integrates (TS `'auto' | 'ff-only' | 'rebase'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PullStrategy {
    /// `auto`: fast-forward if possible, else merge.
    Auto,
    /// `ff-only`.
    FfOnly,
    /// `rebase`.
    Rebase,
}

/// A reset mode (TS `'soft' | 'mixed' | 'hard'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResetMode {
    /// `soft`.
    Soft,
    /// `mixed`.
    Mixed,
    /// `hard`.
    Hard,
}

/// The upstream of a push to a new remote branch (TS `setUpstream`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SetUpstream {
    /// Remote name.
    pub remote: String,
    /// Branch name on the remote.
    pub branch: String,
}

/// Every repository operation the window can ask for (TS `RepoOp`, tagged by `type`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RepoOp {
    /// `stage`.
    Stage {
        /// Paths.
        paths: PathSet,
    },
    /// `unstage`.
    Unstage {
        /// Paths.
        paths: PathSet,
    },
    /// `discard`.
    Discard {
        /// Paths.
        paths: Vec<String>,
    },
    /// `stageHunks`.
    StageHunks {
        /// Path.
        path: String,
        /// Hunks or lines.
        hunks: Vec<HunkSelection>,
    },
    /// `unstageHunks`.
    UnstageHunks {
        /// Path.
        path: String,
        /// Hunks or lines.
        hunks: Vec<HunkSelection>,
    },
    /// `discardHunks`.
    DiscardHunks {
        /// Path.
        path: String,
        /// Hunks or lines.
        hunks: Vec<HunkSelection>,
    },
    /// `commit`.
    Commit {
        /// Full message.
        message: String,
        /// Amend HEAD.
        amend: bool,
        /// Skip hooks.
        no_verify: bool,
    },
    /// `checkout`.
    Checkout {
        /// Branch or commit.
        target: String,
        /// What to do with local changes.
        policy: Option<CheckoutPolicy>,
        /// Detached checkout of a commit.
        detach: Option<bool>,
    },
    /// `createBranch`.
    CreateBranch {
        /// Name.
        name: String,
        /// Start point.
        at: String,
        /// Check it out.
        checkout: bool,
    },
    /// `deleteBranch`.
    DeleteBranch {
        /// Name.
        name: String,
        /// Delete unmerged.
        force: bool,
    },
    /// `createTag`.
    CreateTag {
        /// Name.
        name: String,
        /// Target commit.
        at: String,
    },
    /// `stashPush`.
    StashPush {
        /// Message.
        message: Option<String>,
    },
    /// `stashPop`.
    StashPop {
        /// Stash index.
        index: usize,
    },
    /// `stashApply`.
    StashApply {
        /// Stash index.
        index: usize,
    },
    /// `stashDrop`.
    StashDrop {
        /// Stash index.
        index: usize,
    },
    /// `fetch`.
    Fetch,
    /// `pull`.
    Pull {
        /// Integration mode.
        mode: PullStrategy,
    },
    /// `push`.
    Push {
        /// Force with lease.
        force: bool,
        /// Push to a new upstream.
        set_upstream: Option<SetUpstream>,
    },
    /// `cherryPick`.
    CherryPick {
        /// Commit.
        oid: String,
    },
    /// `revert`.
    Revert {
        /// Commit.
        oid: String,
    },
    /// `reset`.
    Reset {
        /// Target commit.
        oid: String,
        /// Mode.
        mode: ResetMode,
    },
    /// `merge`.
    Merge {
        /// Branch merged into HEAD.
        source: String,
    },
    /// `rebase`.
    Rebase {
        /// New base.
        onto: String,
    },
    /// `continue`.
    Continue,
    /// `abort`.
    Abort,
    /// `skip`.
    Skip,
    /// `undo`.
    Undo,
    /// `redo`.
    Redo,
    /// Adds a worktree (Rust addition, F-066, like the other worktree operations).
    WorktreeAdd {
        /// Its folder.
        path: String,
        /// What it checks out.
        source: WorktreeSource,
    },
    /// Removes a worktree: its folder is deleted.
    WorktreeRemove {
        /// Its folder.
        path: String,
        /// Delete changed and new files too; without it git refuses when there are some.
        force: bool,
        /// Delete its branch as well.
        delete_branch: bool,
        /// Delete the branch even when only it holds some commits.
        force_delete_branch: bool,
        /// The [`fingerprint`](WorktreeLoss::fingerprint) of the loss that was agreed to: with
        /// another one by then, nothing is removed.
        agreed: String,
    },
    /// Locks a worktree, so that git neither removes nor cleans it up.
    WorktreeLock {
        /// Its folder.
        path: String,
        /// Why.
        reason: Option<String>,
    },
    /// Unlocks a worktree.
    WorktreeUnlock {
        /// Its folder.
        path: String,
    },
    /// Makes git forget missing worktrees.
    WorktreePrune {
        /// Their folders: no other one is forgotten.
        paths: Vec<String>,
    },
}

impl RepoOp {
    /// The operation may add, remove or change worktrees.
    pub(crate) fn touches_worktrees(&self) -> bool {
        matches!(
            self,
            Self::WorktreeAdd { .. }
                | Self::WorktreeRemove { .. }
                | Self::WorktreeLock { .. }
                | Self::WorktreeUnlock { .. }
                | Self::WorktreePrune { .. }
                | Self::Undo
                | Self::Redo
        )
    }
}

/// The outcome of [`GitBridge::run`] (TS `OpOutcome`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpOutcome {
    /// Short description of what happened (for the toast).
    pub message: String,
    /// Warnings.
    pub warnings: Vec<String>,
    /// True when the operation stopped on conflicts.
    pub conflicts: bool,
    /// The repository after the operation.
    pub snapshot: RepoSnapshot,
}

/// A recently opened repository (TS `RecentRepository`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecentRepository {
    /// Absolute path.
    pub path: String,
    /// Display name.
    pub name: String,
    /// Last opened, milliseconds since the Unix epoch.
    pub last_opened_at: i64,
    /// The folder no longer exists.
    pub missing: bool,
    /// Pinned as a favourite.
    pub favourite: bool,
}

/// The kind of a credential prompt (TS `CredentialPrompt['kind']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CredentialKind {
    /// `username`.
    Username,
    /// `password`.
    Password,
    /// `passphrase`.
    Passphrase,
    /// `hostKey`.
    HostKey,
    /// `other`.
    Other,
}

/// A user-name, password, passphrase or host-key prompt raised by git (TS `CredentialPrompt`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CredentialPrompt {
    /// Request id to answer.
    pub request_id: String,
    /// Kind of prompt.
    pub kind: CredentialKind,
    /// git's prompt text.
    pub prompt: String,
    /// Host.
    pub host: Option<String>,
    /// User name already known.
    pub username: Option<String>,
}

/// How long a credential answer is remembered (TS `'session' | 'never'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Remember {
    /// `session`.
    Session,
    /// `never`.
    Never,
}

/// The answer to a [`CredentialPrompt`] (TS `CredentialAnswer`; `null` is [`Self::Decline`]).
///
/// The password is a plain `String` from the dialog to the core: `gitaverse-ui-repo` passes it
/// in the API's `credential.respond` parameters (as TS did over IPC), and the core's handler
/// wraps it in a kernel `Secret` (rust-coding-standards.md §7). `Debug` never prints it, and no
/// `tracing` call logs an answer.
#[derive(Clone, PartialEq, Eq)]
pub enum CredentialAnswer {
    /// A user name and/or password.
    Credentials {
        /// User name.
        username: Option<String>,
        /// Password or passphrase.
        password: Option<String>,
        /// How long to remember it.
        remember: Option<Remember>,
    },
    /// The answer to a host-key prompt.
    HostKey {
        /// Accept the key.
        accept: bool,
    },
    /// The user cancelled (TS `null`).
    Decline,
}

impl std::fmt::Debug for CredentialAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Credentials {
                username,
                password,
                remember,
            } => f
                .debug_struct("Credentials")
                .field("username", username)
                .field("password", &password.as_ref().map(|_| "***"))
                .field("remember", remember)
                .finish(),
            Self::HostKey { accept } => f.debug_struct("HostKey").field("accept", accept).finish(),
            Self::Decline => f.write_str("Decline"),
        }
    }
}

/// An event from the backend (TS `onChanged`, `onCredential`, `onProgress`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeEvent {
    /// The repository changed on disk (watcher) or through another window.
    Changed {
        /// The repository.
        repo_id: String,
        /// The core's counters after the change; `None` when unknown (Rust addition).
        generations: Option<RepoGenerations>,
        /// What changed; [`ChangedAreas::ALL`] when unknown (Rust addition).
        areas: ChangedAreas,
    },
    /// The repository's live updates are degraded (Rust addition): the watcher does not cover
    /// it, or status skips untracked files.
    Degraded {
        /// The repository.
        repo_id: String,
        /// The core's reason (`worktreeWatchUnavailable`, `watchUnavailable`,
        /// `untrackedFilesOverThreshold`).
        reason: String,
    },
    /// git asks for a credential.
    Credential(CredentialPrompt),
    /// Progress of the running network operation.
    Progress {
        /// The repository.
        repo_id: String,
        /// Phase label.
        label: String,
        /// 0 to 100, or -1 when unknown.
        pct: i32,
    },
    /// A running analysis reached a phase (Rust addition, ADR-0007).
    AnalysisProgress {
        /// The repository.
        repo_id: String,
        /// The plan being run.
        plan_id: String,
        /// The phase.
        phase: Phase,
    },
    /// Analysis was turned off; the window may offer to clear the cache (Rust addition).
    AnalysisCacheOffer {
        /// The repository whose override turned it off, `None` for the global switch.
        repo_path: Option<String>,
    },
    /// A profile changed, here or in another process: the store reloads the active profile
    /// (Rust addition, F-141).
    ProfileChanged,
    /// A running scan of a folder for repositories read more folders (Rust addition, F-195):
    /// the core's `folders.scanProgress`.
    FolderScanProgress {
        /// The scan, as [`GitBridge::scan_folder_repos`] was given it.
        scan_id: String,
        /// Folders read so far.
        directories: u32,
        /// The repositories found since the previous event of this scan (may be empty).
        found: Vec<FolderRepo>,
    },
    /// A running discovery of a folder's architecture got further (Rust addition, F-197): the
    /// core's `architecture.progress`.
    ArchitectureProgress {
        /// The folder, as [`GitBridge::architecture_discover`] was given it.
        root: String,
        /// The phase.
        phase: ArchPhase,
        /// Files listed or read so far.
        files: u32,
    },
    /// A running flows run reached a phase (Rust addition, F-200): the core's
    /// `architecture.flows.progress`. The phase is the analysis run's, not discovery's.
    ArchitectureFlowsProgress {
        /// The plan being run, as [`GitBridge::architecture_flows_run`] was given it.
        plan_id: String,
        /// The phase.
        phase: Phase,
    },
}

/// A commit that changed a file, from the file's history (Rust addition: Imagination's history
/// of a drawing).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathCommit {
    /// Object id.
    pub oid: String,
    /// First line of the message.
    pub summary: String,
    /// The author's name.
    pub author: String,
    /// The author date, in milliseconds since the Unix epoch.
    pub time_ms: i64,
    /// The file's repository-relative path in that commit (it changes across renames).
    pub path: String,
}

/// The two sides of a file diff as bytes (Rust addition: the diff pane's pictures of a drawing
/// or an image). `None` where the file does not exist (added, deleted).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FileVersions {
    /// The older side: the commit's first parent, or HEAD for the working copy.
    pub before: Option<Arc<[u8]>>,
    /// The newer side: the commit, or the file on disk for the working copy.
    pub after: Option<Arc<[u8]>>,
}

/// The error of a repository method a backend does not implement (Rust addition).
fn repo_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "This repository's history is not available here.".to_owned(),
    }
}

/// The error of an analysis method a backend does not implement.
fn bridge_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Analyse with Claude is not available here.".to_owned(),
    }
}

/// The error of the profile methods a backend does not implement (Rust addition).
fn profile_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Profiles are not available here.".to_owned(),
    }
}

/// What the file picker shows (Rust addition, F-141).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePickRequest {
    /// The dialog's title ("Choose your SSH private key").
    pub title: String,
    /// The accept button ("Choose").
    pub accept: String,
    /// A path whose folder to start in; the host falls back to `~/.ssh`, then the home folder.
    pub near: Option<String>,
    /// The file types to offer, the first one chosen; empty shows every file.
    pub filters: Vec<FilePickFilter>,
}

/// A file type of the file picker ("SSH public keys (.pub)", `*.pub`; Rust addition, F-141).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePickFilter {
    /// The name the picker shows.
    pub name: String,
    /// Glob patterns of the file names (`*.pub`).
    pub patterns: Vec<String>,
}

/// The error of the SSH key methods a backend does not implement (Rust addition).
fn ssh_keys_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "SSH keys can only be checked in the desktop app.".to_owned(),
    }
}

/// The error of the init and folder methods a backend does not implement (Rust addition).
fn init_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Initializing repositories needs the desktop app.".to_owned(),
    }
}

/// The error of the folder-scan methods a backend does not implement (Rust addition, F-195).
fn folder_repos_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Looking for repositories in a folder needs the desktop app.".to_owned(),
    }
}

/// The error of the worktree methods a backend does not implement (Rust addition, F-066).
fn worktrees_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Worktrees need the desktop app.".to_owned(),
    }
}

/// The error of the Architecture methods a backend does not implement (Rust addition, F-197).
fn architecture_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Architecture needs the desktop app.".to_owned(),
    }
}

/// The error of the session methods a backend does not implement (Rust addition).
fn session_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Reopening where you left off is not available here.".to_owned(),
    }
}

fn whats_new_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "What's new is not available here.".to_owned(),
    }
}

fn analysis_unsupported() -> AnalysisError {
    AnalysisError {
        message: bridge_unsupported().message,
        ..AnalysisError::default()
    }
}

/// The layers of the composition bar as the `ui.diffLayers` setting holds them: `(name,
/// patterns)` in order; empty for the built-in layers (Rust addition).
pub type LayerSpec = Vec<(String, Vec<String>)>;

/// A listener of [`BridgeEvent`]s. It may run on any thread.
pub type BridgeListener = Box<dyn Fn(&BridgeEvent) + Send + Sync>;

/// The real-repository backend of the store (TS `GitBridge`, `window.gitaverse`).
///
/// Every method returns a `'static` future, so the store can hand it to its spawner; an
/// implementation clones what it needs (`Arc`s) into the future. Futures are `Send`
/// (rust-coding-standards.md §9). The TS `pathForFile` has no counterpart: GPUI delivers dropped
/// folders as paths.
///
/// The methods that reach the core take the caller's [`CallOptions`] last
/// (rust-coding-standards.md §15.4): the store cancels the token of a superseded diff, details
/// or churn load and every token when it is disposed, and the backend passes it on to the core.
/// A call whose token is cancelled may fail with the core's `Cancelled` error; the store ignores
/// the results of cancelled calls.
pub trait GitBridge: Send + Sync {
    /// Repositories passed on the command line (`gitaverse <path>`).
    fn launch_paths(&self) -> BoxFuture<'static, Vec<String>>;
    /// Asks the user for a folder; `None` when cancelled.
    fn pick_folder(&self) -> BoxFuture<'static, Option<String>>;
    /// Recent and favourite repositories.
    fn recents(&self, opts: CallOptions)
    -> BoxFuture<'static, BridgeResult<Vec<RecentRepository>>>;
    /// Opens a repository.
    fn open(
        &self,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>>;
    /// Closes a repository session; the backend cancels the session's calls still running.
    fn close(&self, repo_id: String, opts: CallOptions) -> BoxFuture<'static, ()>;
    /// A fresh snapshot, with up to `limit` commits.
    fn refresh(
        &self,
        repo_id: String,
        limit: Option<usize>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>>;
    /// A fresh [`StatusSnapshot`]: only the working copy, for a change of the worktree, the
    /// index or the operation state (Rust addition). The default reads a whole snapshot.
    fn refresh_status(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<StatusSnapshot>> {
        let full = self.refresh(repo_id, None, opts);
        Box::pin(async move { full.await.map(|snap| StatusSnapshot::of(&snap)) })
    }
    /// Looks for changes the watcher missed (Rust addition: the window gained focus, or the
    /// store's slow poll); a change found arrives as [`BridgeEvent::Changed`]. Resolves to why
    /// the repository's live updates are degraded (empty when they are not). The default finds
    /// nothing.
    fn check(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        let _ = (repo_id, opts);
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    /// Details of a commit.
    fn details(
        &self,
        repo_id: String,
        oid: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<CommitDetail>>;
    /// Lines and files changed per commit.
    fn churn(
        &self,
        repo_id: String,
        oids: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<BTreeMap<String, Churn>>>;
    /// The diff of one file, cut at the size cap unless `full`.
    fn diff(
        &self,
        repo_id: String,
        target: DiffTarget,
        path: String,
        full: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FileDiff>>;
    /// Runs an operation.
    fn run(
        &self,
        repo_id: String,
        op: RepoOp,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<OpOutcome>>;
    /// The worktrees of the repository, without their changes (Rust addition, F-066).
    fn worktrees(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<Worktree>>> {
        let _ = (repo_id, opts);
        Box::pin(std::future::ready(Err(worktrees_unsupported())))
    }
    /// The number of changed files in each of the worktrees `paths`, read side by side; `None`
    /// for one that can't be read (Rust addition, F-066).
    fn worktree_changes(
        &self,
        repo_id: String,
        paths: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Vec<Option<u32>>> {
        let _ = (repo_id, opts);
        Box::pin(std::future::ready(vec![None; paths.len()]))
    }
    /// What removing the worktree `path` loses (Rust addition, F-066).
    fn worktree_loss(
        &self,
        repo_id: String,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<WorktreeLoss>> {
        let _ = (repo_id, path, opts);
        Box::pin(std::future::ready(Err(worktrees_unsupported())))
    }
    /// Whether the worktree in the folder `path` is gone for sure: the folder isn't there, or no
    /// longer connected to a repository. `false` when that can't be told (Rust addition, F-066).
    fn worktree_gone(&self, path: String, opts: CallOptions) -> BoxFuture<'static, bool> {
        let _ = (path, opts);
        Box::pin(std::future::ready(false))
    }
    /// Where the worktree `was`, which is gone from its folder, is now; `None` when it was
    /// removed, or when that can't be told. `main` is the main folder, which knows its worktrees
    /// (Rust addition, F-066).
    fn worktree_moved(
        &self,
        was: Worktree,
        main: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, Option<String>> {
        let _ = (was, main, opts);
        Box::pin(std::future::ready(None))
    }
    /// `path` when nothing is there and it is not one of `taken`, else the first of `path-2`,
    /// `path-3`, ... that is free (Rust addition, F-066).
    fn free_folder(
        &self,
        path: String,
        taken: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<String>> {
        let _ = (path, taken, opts);
        Box::pin(std::future::ready(Err(worktrees_unsupported())))
    }
    /// Answers a credential prompt.
    fn respond_credential(
        &self,
        request_id: String,
        answer: CredentialAnswer,
        opts: CallOptions,
    ) -> BoxFuture<'static, ()>;
    /// Whether "Show merged work" is on (Rust addition: the `ui.showMergedWork` setting). The
    /// default answers off.
    fn show_merged_work(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<bool>> {
        let _ = opts;
        Box::pin(std::future::ready(Ok(false)))
    }
    /// Turns "Show merged work" on or off: the snapshots read after it lay merged history out
    /// on lanes of its own, or folded into its merge commits, and the setting is saved (Rust
    /// addition). The default does nothing.
    fn set_show_merged_work(
        &self,
        on: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (on, opts);
        Box::pin(std::future::ready(Ok(())))
    }
    /// The line counts of the working copy's staged (`FileArea::Staged`) or unstaged files,
    /// untracked files included (Rust addition: the changed-files tree). The default answers
    /// no files.
    fn wip_stats(
        &self,
        repo_id: String,
        area: FileArea,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<[FileStat]>>> {
        let _ = (repo_id, area, opts);
        Box::pin(std::future::ready(Ok(Arc::from(Vec::new()))))
    }
    /// The repository's layers of the composition bar: the `ui.diffLayers` setting as `(name,
    /// patterns)` in order, empty for the built-in ones (Rust addition). The default answers
    /// empty.
    fn diff_layers(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<LayerSpec>> {
        let _ = (repo_id, opts);
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
    /// Whether the changed-files tree shows tests under the code they test (Rust addition: the
    /// `ui.diffTestsNested` setting). The default answers on.
    fn tests_nested(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<bool>> {
        let _ = opts;
        Box::pin(std::future::ready(Ok(true)))
    }
    /// Saves "Tests under code" (Rust addition). The default does nothing.
    fn set_tests_nested(
        &self,
        on: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (on, opts);
        Box::pin(std::future::ready(Ok(())))
    }
    /// Imagination's settings (Rust addition: the `ui.imagination` setting) as JSON text,
    /// `None` when unset. The default answers `None`.
    fn imagination_settings(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        let _ = opts;
        Box::pin(std::future::ready(Ok(None)))
    }
    /// Saves Imagination's settings (JSON text of an object; Rust addition). The default does
    /// nothing.
    fn set_imagination_settings(
        &self,
        json: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (json, opts);
        Box::pin(std::future::ready(Ok(())))
    }
    /// "Analyse with Claude" (Rust addition, ADR-0007), step one: what would be sent for
    /// `target` with the user's `excluded` flips, and what it may cost. Local only: nothing
    /// leaves the machine. `probe` identifies a working-copy area for the cached lookup. The
    /// default answers unsupported.
    fn analysis_prepare(
        &self,
        repo_id: String,
        target: AnalysisTarget,
        excluded: Vec<String>,
        probe: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<AnalysisPlan, AnalysisError>> {
        let _ = (repo_id, target, excluded, probe, opts);
        Box::pin(std::future::ready(Err(analysis_unsupported())))
    }
    /// The exact prompt of a prepared plan (local).
    fn analysis_preview(
        &self,
        plan_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<str>>> {
        let _ = (plan_id, opts);
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// Sends a prepared plan (`accept_consent` records the user's confirmation) and returns the
    /// validated analysis. Progress arrives as [`BridgeEvent::AnalysisProgress`].
    fn analysis_run(
        &self,
        repo_id: String,
        plan_id: String,
        accept_consent: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<Analysis, AnalysisError>> {
        let _ = (repo_id, plan_id, accept_consent, opts);
        Box::pin(std::future::ready(Err(analysis_unsupported())))
    }
    /// A commit's cached analysis (a pointer lookup: no git work, nothing sent).
    fn analysis_cached_commit(
        &self,
        repo_id: String,
        oid: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Analysis>>> {
        let _ = (repo_id, oid, opts);
        Box::pin(std::future::ready(Ok(None)))
    }
    /// A working-copy area's cached analysis for `probe`.
    fn analysis_cached_wip(
        &self,
        repo_id: String,
        area: FileArea,
        probe: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Analysis>>> {
        let _ = (repo_id, area, probe, opts);
        Box::pin(std::future::ready(Ok(None)))
    }
    /// The Claude Code CLI's status: installed, its version, logged in (`claude --version` and
    /// `claude auth status`; no prompt is sent).
    fn analysis_cli_status(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<CliStatus>> {
        let _ = opts;
        Box::pin(std::future::ready(Ok(CliStatus::Unchecked)))
    }
    /// Where the API key comes from and which keychain there is; never the key.
    fn analysis_key_status(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<KeyStatus>> {
        let _ = opts;
        Box::pin(std::future::ready(Ok(KeyStatus::default())))
    }
    /// Stores the API key in the keychain. The key crosses the bridge as a [`Secret`] and
    /// becomes text only in the request the backend builds.
    fn analysis_set_key(
        &self,
        key: Secret,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (key, opts);
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// Removes the stored API key.
    fn analysis_clear_key(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = opts;
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// Saves a reviewer's mark on a claim of a result.
    fn analysis_set_mark(
        &self,
        repo_id: String,
        result_key: String,
        claim_id: String,
        mark: Mark,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (repo_id, result_key, claim_id, mark, opts);
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// The marks of a result, by claim id.
    fn analysis_marks(
        &self,
        repo_id: String,
        result_key: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<BTreeMap<String, Mark>>> {
        let _ = (repo_id, result_key, opts);
        Box::pin(std::future::ready(Ok(BTreeMap::new())))
    }
    /// How many analyses are cached.
    fn analysis_cache_count(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<u64>> {
        let _ = opts;
        Box::pin(std::future::ready(Ok(0)))
    }
    /// Deletes every cached analysis, pointer and mark.
    fn analysis_clear_cache(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = opts;
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// The analysis settings (`analysis.*`), with `repo_id`'s override of `analysis.enabled`.
    fn analysis_settings(
        &self,
        repo_id: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<AnalysisSettings>> {
        let _ = (repo_id, opts);
        Box::pin(std::future::ready(Ok(AnalysisSettings::default())))
    }
    /// Saves one analysis setting (`EnabledRepo` writes `repo_id`'s override).
    fn set_analysis_setting(
        &self,
        repo_id: Option<String>,
        change: AnalysisSettingChange,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (repo_id, change, opts);
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// The active profile with the global git config's identity (Rust addition, F-141). The
    /// default answers `Unsupported`.
    fn profile(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<ProfileView>> {
        let _ = opts;
        Box::pin(std::future::ready(Err(profile_unsupported())))
    }
    /// Saves the editor's draft to profile `id` (written to the global git config when its
    /// sync is on) and answers the profile as stored, or the error with the field it belongs
    /// to. The default fails.
    fn save_profile(
        &self,
        id: String,
        edit: ProfileEdit,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ProfileView, ProfileSaveError>> {
        let _ = (id, edit, opts);
        Box::pin(std::future::ready(Err(ProfileSaveError {
            field: None,
            message: profile_unsupported().message,
        })))
    }
    /// The `user.name`/`user.email` that repository `repo_id`'s own config (local or worktree
    /// scope) sets, which beat the profile's in that repository; `None` when it sets neither.
    /// The default answers `None`.
    fn repo_identity_override(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<RepoIdentityOverride>>> {
        let _ = (repo_id, opts);
        Box::pin(std::future::ready(Ok(None)))
    }
    /// Asks the user for one file (Rust addition, F-141): `Ok(None)` when cancelled, `Err` when
    /// no picker can open (no file chooser portal). The default answers `Ok(None)`.
    fn pick_file(
        &self,
        request: FilePickRequest,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        let _ = request;
        Box::pin(std::future::ready(Ok(None)))
    }
    /// The SSH keys of `~/.ssh` (`signing.listSshKeys`; Rust addition, F-141). The default
    /// answers `Unsupported`.
    fn ssh_keys(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<Vec<SshKeyChoice>>> {
        let _ = opts;
        Box::pin(std::future::ready(Err(ssh_keys_unsupported())))
    }
    /// What the two halves of an SSH key pair are (`signing.inspectSshKeyFiles`; Rust addition,
    /// F-141). The default answers `Unsupported`.
    fn inspect_ssh_key_files(
        &self,
        private_key: Option<String>,
        public_key: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<SshKeyFiles>> {
        let _ = (private_key, public_key, opts);
        Box::pin(std::future::ready(Err(ssh_keys_unsupported())))
    }
    /// The template catalogue of `init.create` (`init.templates`; Rust addition, F-028). The
    /// default answers `Unsupported`.
    fn init_templates(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<InitTemplates>> {
        let _ = opts;
        Box::pin(std::future::ready(Err(init_unsupported())))
    }
    /// Creates a repository in a folder and writes the chosen templates (`init.create`; Rust
    /// addition, F-028). Existing files are never overwritten. The error names the dialog field
    /// it belongs to when it belongs to one (an invalid branch name, an unknown template). The
    /// default fails.
    fn init_repository(
        &self,
        request: InitRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<InitDone, InitError>> {
        let _ = (request, opts);
        Box::pin(std::future::ready(Err(InitError::general(
            init_unsupported().message,
        ))))
    }
    /// What the folder at `path` holds, for a folder tab's home: its drawings, its files, whether
    /// it has a `.git` now and whether it is the user's home folder (Rust addition).
    ///
    /// Fails with `NotFound` when `path` does not exist and `NotADirectory` when it is not a
    /// folder. The default answers `Unsupported`.
    fn folder_summary(
        &self,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderSummary>> {
        let _ = (path, opts);
        Box::pin(std::future::ready(Err(init_unsupported())))
    }
    /// Records `path` in the recent list, as opening a repository does (Rust addition: a folder
    /// without git is remembered too). The default does nothing.
    fn remember_folder(&self, path: String, opts: CallOptions) -> BoxFuture<'static, ()> {
        let _ = (path, opts);
        Box::pin(std::future::ready(()))
    }
    /// Looks for the git repositories below the folder at `path` (`folders.scan`; Rust
    /// addition, F-195). `scan_id` names the scan in its [`BridgeEvent::FolderScanProgress`]
    /// events. `deeper` is how many times "Scan deeper" was pressed: the backend searches
    /// [`scan_depth`](crate::folder_repos::scan_depth) levels and reads at most
    /// [`scan_directories`](crate::folder_repos::scan_directories) folders. Cancelling `opts`
    /// stops the scan (it fails with `Cancelled`). The default answers `Unsupported`.
    fn scan_folder_repos(
        &self,
        path: String,
        scan_id: String,
        deeper: u8,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderScan>> {
        let _ = (path, scan_id, deeper, opts);
        Box::pin(std::future::ready(Err(folder_repos_unsupported())))
    }
    /// The branch, uncommitted changes and last commit of each repository of `paths`
    /// (`folders.repos`; Rust addition, F-195); a repository that cannot be read is one of the
    /// answer's failures. The default answers `Unsupported`.
    fn folder_repo_summaries(
        &self,
        paths: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderRepoSummaries>> {
        let _ = (paths, opts);
        Box::pin(std::future::ready(Err(folder_repos_unsupported())))
    }
    /// Opens the platform terminal in a folder.
    fn open_terminal(&self, path: String) -> BoxFuture<'static, BridgeResult<()>>;
    /// The commits that changed `path` (repository-relative) in the repository at `repo_path`,
    /// newest first, following renames, at most `limit` (Rust addition: Imagination's history,
    /// whose tab has a repository path but no session). The default answers `Unsupported`.
    fn path_history(
        &self,
        repo_path: String,
        path: String,
        limit: usize,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<PathCommit>>> {
        let _ = (repo_path, path, limit, opts);
        Box::pin(std::future::ready(Err(repo_unsupported())))
    }
    /// The bytes of `path` at commit `rev` in the repository at `repo_path`; `None` when the
    /// file is not in that commit (Rust addition). The default answers `Unsupported`.
    fn read_at(
        &self,
        repo_path: String,
        rev: String,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Vec<u8>>>> {
        let _ = (repo_path, rev, path, opts);
        Box::pin(std::future::ready(Err(repo_unsupported())))
    }
    /// The repository-relative paths under `prefix` with uncommitted changes (staged, unstaged
    /// or untracked) in the repository at `repo_path` (Rust addition). The default answers
    /// `Unsupported`.
    fn uncommitted_paths(
        &self,
        repo_path: String,
        prefix: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        let _ = (repo_path, prefix, opts);
        Box::pin(std::future::ready(Err(repo_unsupported())))
    }
    /// Both sides of a file's diff as bytes (Rust addition: the diff pane shows a drawing's or
    /// an image's versions as pictures). For the working copy the older side is HEAD's and the
    /// newer the file on disk. The default answers `Unsupported`.
    fn file_versions(
        &self,
        repo_id: String,
        target: DiffTarget,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FileVersions>> {
        let _ = (repo_id, target, path, opts);
        Box::pin(std::future::ready(Err(repo_unsupported())))
    }
    /// The saved session (Rust addition, F-020): the tabs, the active tab, the layout and the
    /// window. `Ok(None)` when nothing was saved. The default answers `Unsupported`.
    fn load_session(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<crate::session::SessionState>>> {
        let _ = opts;
        Box::pin(std::future::ready(Err(session_unsupported())))
    }
    /// Saves the session (Rust addition, F-020); only the documents that differ from
    /// `previous` (the session saved last) are written. The default answers `Unsupported`.
    fn save_session(
        &self,
        session: crate::session::SessionState,
        previous: Option<crate::session::SessionState>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (session, previous, opts);
        Box::pin(std::future::ready(Err(session_unsupported())))
    }
    /// What the user last saw in "What's new" (Rust addition, F-148); `Ok(None)` when nothing
    /// was ever recorded. The default answers `Unsupported`.
    fn whats_new_seen(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<crate::whats_new::SeenNotes>>> {
        let _ = opts;
        Box::pin(std::future::ready(Err(whats_new_unsupported())))
    }
    /// Records what the user saw in "What's new" (Rust addition, F-148). The default answers
    /// `Unsupported`.
    fn record_whats_new(
        &self,
        seen: crate::whats_new::SeenNotes,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (seen, opts);
        Box::pin(std::future::ready(Err(whats_new_unsupported())))
    }
    /// Discovers the architecture of the folder at `root` (`architecture.discover`; Rust
    /// addition, F-197): the model as discovered, beside what is saved in
    /// `.gitaverse/architecture.json`. `repo_id` is the repository open at `root`, whose ignore
    /// rules the walk follows. A folder whose files did not change answers the model the core
    /// kept for it, unless `fresh` asks to read every file again (Refresh). Progress arrives as
    /// [`BridgeEvent::ArchitectureProgress`]; cancelling `opts` stops the discovery. The default
    /// answers `Unsupported`.
    fn architecture_discover(
        &self,
        root: String,
        repo_id: Option<String>,
        fresh: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchDiscovery>> {
        let _ = (root, repo_id, fresh, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// Writes `document` to `.gitaverse/architecture.json` in the folder at `root`
    /// (`architecture.saved.write`; Rust addition, F-197). The default answers `Unsupported`.
    fn architecture_save(
        &self,
        root: String,
        document: ArchDocument,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = (root, document, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// The files an export of `model` into the folder at `root` would write, with the text
    /// (`architecture.export.preview`; Rust addition, F-198). The default answers `Unsupported`.
    fn architecture_export_preview(
        &self,
        root: String,
        model: Arc<ArchModel>,
        request: ArchExportRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchExportPlan>> {
        let _ = (root, model, request, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// Writes the export of `model` into the folder at `root` and answers the
    /// repository-relative paths written (`architecture.export.write`; Rust addition, F-198).
    /// The default answers `Unsupported`.
    fn architecture_export_write(
        &self,
        root: String,
        model: Arc<ArchModel>,
        request: ArchExportRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        let _ = (root, model, request, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// The `lines` cited lines from line `start` (1-based) of the repository-relative `path` in
    /// the folder at `root`, with some context; the values of an `.env` file masked
    /// (`architecture.excerpt`; Rust addition, F-197). The default answers `Unsupported`.
    fn architecture_excerpt(
        &self,
        root: String,
        path: String,
        start: u32,
        lines: u32,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Excerpt>> {
        let _ = (root, path, start, lines, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// The architecture of the repository at `repo_path` at the commit `rev` (`HEAD`, `HEAD~10`,
    /// a commit id, a tag or what the user typed) with the commit it resolved to
    /// (`architecture.discoverAt`; Rust addition, F-199). The core caches each commit's model.
    /// The default answers `Unsupported`.
    fn architecture_at(
        &self,
        repo_path: String,
        rev: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchBaseline>> {
        let _ = (repo_path, rev, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// The commits the Since menu of the repository at `repo_path` offers: HEAD, 10 and 50
    /// commits back, 7, 30 and 90 days back, the newest tags (`architecture.baselines`; Rust
    /// addition, F-199). The default answers `Unsupported`.
    fn architecture_baselines(
        &self,
        repo_path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchBaselines>> {
        let _ = (repo_path, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// When the young parts of the model of HEAD of the repository at `repo_path` first appear
    /// on its first-parent history of the last 90 days (`architecture.ages`; Rust addition,
    /// F-199). The default answers `Unsupported`.
    fn architecture_ages(
        &self,
        repo_path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchAges>> {
        let _ = (repo_path, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// For each of `ids` that the model of the commit `base` of the repository at `repo_path`
    /// holds and the model of HEAD lacks, the commit that removed it, searched on HEAD's
    /// first-parent history (`architecture.removals`; Rust addition, the owner's decision D8 of
    /// 2026-12-17). A baseline off that history answers no parts. The default answers
    /// `Unsupported`.
    fn architecture_removals(
        &self,
        repo_path: String,
        base: String,
        ids: Vec<ElementId>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchRemovals>> {
        let _ = (repo_path, base, ids, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// A one-line summary of the services of each repository of `roots`, from its saved model
    /// or a quick read of its manifests (`architecture.summaries`; Rust addition, F-199). The
    /// default answers `Unsupported`.
    fn architecture_summaries(
        &self,
        roots: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<ArchRootSummary>>> {
        let _ = (roots, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// The `lines` cited lines from line `start` (1-based) of the repository-relative `path` at
    /// the commit `rev` of the repository at `repo_path`, with some context: the evidence of a
    /// removed part (`architecture.excerptAt`; Rust addition, F-199). The default answers
    /// `Unsupported`.
    fn architecture_excerpt_at(
        &self,
        repo_path: String,
        rev: String,
        path: String,
        start: u32,
        lines: u32,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Excerpt>> {
        let _ = (repo_path, rev, path, start, lines, opts);
        Box::pin(std::future::ready(Err(architecture_unsupported())))
    }
    /// Flows with Claude (Rust addition, F-200; ADR-0009), step one: the evidence windows of
    /// the repository at `repo_path` a flows prompt about `model` would send, with the user's
    /// `excluded` flips, what is never sent and what it may cost
    /// (`architecture.flows.prepare`). Local only: nothing leaves the machine. The default
    /// answers the analysis's "unsupported" error.
    fn architecture_flows_prepare(
        &self,
        repo_path: String,
        model: Arc<ArchModel>,
        excluded: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ArchFlowsPlan, AnalysisError>> {
        let _ = (repo_path, model, excluded, opts);
        Box::pin(std::future::ready(Err(analysis_unsupported())))
    }
    /// The exact prompt of a prepared flows plan (`architecture.flows.preview`; local). The
    /// default answers unsupported.
    fn architecture_flows_preview(
        &self,
        plan_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<str>>> {
        let _ = (plan_id, opts);
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// Sends a prepared flows plan (`accept_consent` records the user's confirmation) and
    /// returns the flows, verified against the model (`architecture.flows.run`). Progress
    /// arrives as [`BridgeEvent::ArchitectureFlowsProgress`]. The default answers the
    /// analysis's "unsupported" error.
    fn architecture_flows_run(
        &self,
        plan_id: String,
        accept_consent: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ArchFlows, AnalysisError>> {
        let _ = (plan_id, accept_consent, opts);
        Box::pin(std::future::ready(Err(analysis_unsupported())))
    }
    /// The newest flows result stored for the repository at `repo_path`, checked again against
    /// `model` (`architecture.flows.cached`): nothing is sent and no file is read. The default
    /// answers unsupported.
    fn architecture_flows_cached(
        &self,
        repo_path: String,
        model: Arc<ArchModel>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<ArchCachedFlows>>> {
        let _ = (repo_path, model, opts);
        Box::pin(std::future::ready(Err(bridge_unsupported())))
    }
    /// Subscribes to backend events; dropping the guard unsubscribes (TS returned an
    /// unsubscribe function per event kind).
    fn subscribe(&self, listener: BridgeListener) -> Release;
}
