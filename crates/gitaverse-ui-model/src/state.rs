//! The state of the desktop app: the port of `apps/desktop/src/state/types.ts`, plus the few
//! model types it refers to (`SizeBy` of `model/graph.ts`, `ConflictChoice`/`MergeChoices` of
//! `model/merge.ts`, `RebaseAction`/`TodoItem` of `model/rebase.ts`).
//!
//! Field names are the TS names in snake case (rust-coding-standards.md §15.3). TS callbacks in
//! state (`ToastAction.run`, `Confirm.run`) are [`Callback`]s.
//!
//! Ported by the wave 6 scaffold, because every view crate renders from [`AppState`]; the
//! initial states (TS `initialState`) and `snapshotOf` are in [`crate::store`]. One addition to
//! TS: [`AppState::authors`], the author registry that TS kept as module state in
//! `data/demo.ts` (`registerAuthors`), so [`AppState::author`] needs no global.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::analysis::{
    Analysis, AnalysisError, AnalysisPlan, AnalysisSettings, CliStatus, KeyStatus, Mark, Phase,
    Side, TourPos,
};
use crate::architecture::{ArchView, ArchitectureState};
use crate::bridge::{
    CredentialPrompt, FileDiff, HeadState, JournalEntry, LocalBranch, RecentRepository,
    RemoteBranches, RepoOperation,
};
use gitaverse_change_map::LayerMap;

use crate::composition::Split;
use crate::file_tree::TreeUi;
use crate::fold::Fold;
use crate::init::{FolderHome, InitForm};
use crate::profile::{ProfileSaveError, ProfileSshState, ProfileView, RepoIdentityOverride};
use crate::shared::{Extras, Shared};
use crate::types::{
    Author, Authors, BranchRef, Churn, Commit, ConflictId, FileChange, FileStat, FileStatus, Lane,
    Stash, WipFile,
};
use crate::worktrees::{NewWorktree, RemoveWorktree, Worktree, WorktreeMenu, Worktrees};

/// A closure kept in state: a toast action, a confirmation (TS `() => void`).
///
/// Cloning shares the closure. Two callbacks are equal when they are the same closure, so
/// [`AppState`] can stay `PartialEq`. It may run on any thread.
#[derive(Clone)]
pub struct Callback(Arc<dyn Fn() + Send + Sync>);

impl Callback {
    /// Wraps a closure.
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    /// Runs the closure.
    pub fn run(&self) {
        (self.0)();
    }
}

impl fmt::Debug for Callback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Callback")
    }
}

impl PartialEq for Callback {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The colour theme (TS `Theme`: `'dark' | 'light' | 'hc'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ThemeKind {
    /// `dark` (the starfield, default).
    #[default]
    Dark,
    /// `light`.
    Light,
    /// `hc`: high contrast.
    HighContrast,
}

impl ThemeKind {
    /// The TS name (`dark`, `light`, `hc`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::HighContrast => "hc",
        }
    }
}

/// What a tab shows (TS `TabKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabKind {
    /// `repo`: a repository (the demo or a real one).
    Repo,
    /// `loading`: a repository being opened.
    Loading,
    /// `start`: the start screen.
    Start,
    /// Imagination, the sketchbook of a repository (Rust addition): `path` is the repository's
    /// (`None` for the demo) and `repo_id` is `None`, so repository actions never target it.
    Imagination,
    /// A folder that is not a git repository (Rust addition): its folder home, Imagination and
    /// "Initialize git". Its id is `folder:<path>`, `path` is the folder's and `repo_id` is
    /// `None`, so repository actions never target it.
    Folder,
}

/// The suffix of an Imagination tab's title (`<repo> · Imagination`).
pub const IMAGINATION_TITLE_SUFFIX: &str = " · Imagination";

/// The id of the Imagination tab of the repository shown by `repo` (keyed by the repository's
/// path, or by the tab id for the demo, so it survives the repository being reopened).
pub fn imagination_tab_id(repo: &Tab) -> String {
    format!("imagination:{}", repo.path.as_deref().unwrap_or(&repo.id))
}

/// The open modal dialog (TS `Modal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modal {
    /// `ir`: interactive rebase.
    InteractiveRebase,
    /// `force`: force push with lease.
    ForcePush,
    /// `pushUp`: push to a new upstream.
    PushUpstream,
    /// `reset`.
    Reset,
    /// `checkout`: checkout with local changes.
    Checkout,
    /// `branch`: create a branch.
    Branch,
    /// `keys`: keyboard shortcuts.
    Keys,
    /// `clone`.
    Clone,
    /// `pr`: create a pull request.
    PullRequest,
    /// `credential`: a credential prompt.
    Credential,
    /// "Send this change to Claude?" (Rust addition, ADR-0007).
    AnalysisConsent,
    /// "Claude analysis settings" (Rust addition).
    AnalysisSettings,
    /// "Profile and git identity": the active profile's editor (Rust addition, F-141).
    Profile,
    /// "Initialize git repository": [`AppState::init`] (Rust addition, F-028).
    Init,
    /// "What's new in Gitaverse": [`AppState::whats_new`] (Rust addition, F-148).
    WhatsNew,
    /// "Export architecture diagrams": the active tab's Architecture export (Rust addition,
    /// F-198; [`ArchView::export`](crate::architecture::ArchView::export)).
    ArchExport,
    /// "Send these lines to Claude?": the consent of the active tab's flows (Rust addition,
    /// F-200; [`FlowsState`](crate::architecture::FlowsState)). The analysis keeps
    /// [`AnalysisConsent`](Self::AnalysisConsent).
    FlowsConsent,
    /// "New worktree": [`AppState::new_worktree`] (Rust addition, F-066).
    NewWorktree,
    /// "Remove the worktree x?": [`AppState::remove_worktree`] (Rust addition, F-066).
    RemoveWorktree,
}

/// What the command palette lists (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PaletteMode {
    /// Commands, settings, branches to check out, files and repositories (Ctrl+P).
    #[default]
    Commands,
    /// Go to branch: branches, remote branches, tags and merged work (Ctrl+G).
    Branches,
}

/// The pull mode of the toolbar (TS `PullMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PullMode {
    /// `ff`: fast-forward if possible.
    Ff,
    /// `ffonly`: fast-forward only.
    FfOnly,
    /// `rebase`.
    Rebase,
}

/// Unified or split diff (TS `DiffMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffMode {
    /// `unified`.
    Unified,
    /// `split`.
    Split,
}

/// What star sizes follow (TS `SizeBy` of `model/graph.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeBy {
    /// `lines` changed.
    Lines,
    /// `files` changed.
    Files,
    /// `uniform`.
    Uniform,
}

/// The selected node: the working changes or a commit id (TS `Selection`, a string where
/// `'WIP'` is the working-changes node).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Selection {
    /// The working-changes node (TS `WIP`).
    Wip,
    /// A commit.
    Commit(String),
}

impl Selection {
    /// The selected commit id; `None` for the working changes.
    pub fn commit_id(&self) -> Option<&str> {
        match self {
            Self::Wip => None,
            Self::Commit(id) => Some(id),
        }
    }

    /// True when `id` is the selected commit.
    pub fn is_commit(&self, id: &str) -> bool {
        self.commit_id() == Some(id)
    }
}

/// The id prefix of a placeholder tab whose repository or folder is being opened: the session
/// restore's (of a repository or folder tab) and the bulk open's (Rust addition).
pub(crate) const RESTORE_REPO: &str = "restore:repo:";

/// A tab (TS `Tab`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tab {
    /// Stable identity (per-tab repository state is kept under it).
    pub id: String,
    /// Title.
    pub name: String,
    /// What it shows.
    pub kind: TabKind,
    /// A real repository: its path. `None` for the demo.
    pub path: Option<String>,
    /// A real repository: the core's session id.
    pub repo_id: Option<String>,
}

impl Tab {
    /// The tab shows a repository ([`TabKind::Repo`]) or is opening one: a placeholder of the
    /// session restore or of the bulk open ([`TabKind::Loading`] with a [`RESTORE_REPO`] id).
    /// An Imagination tab's restore placeholder does not count.
    pub(crate) fn shows_repo(&self) -> bool {
        self.kind == TabKind::Repo
            || (self.kind == TabKind::Loading && self.id.starts_with(RESTORE_REPO))
    }
}

/// Facts about a real repository that the view model does not carry (TS `RepoMeta`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoMeta {
    /// Absolute path.
    pub path: String,
    /// Display name.
    pub name: String,
    /// HEAD's branch name, short SHA or unborn name.
    pub head_name: String,
    /// How HEAD stands.
    pub head_state: HeadState,
    /// Local branches.
    pub branches: Vec<LocalBranch>,
    /// Tags.
    pub tags: Vec<BranchRef>,
    /// Remotes.
    pub remotes: Vec<RemoteBranches>,
    /// Operation in progress.
    pub operation: RepoOperation,
    /// Conflicted paths.
    pub conflicted: Vec<String>,
    /// Undo journal.
    pub journal: Vec<JournalEntry>,
    /// Whole history loaded.
    pub complete: bool,
}

impl RepoMeta {
    /// A branch as the graph names it, taken apart: its name, and its remote when it is one of
    /// a remote (`origin/feature/x` is `feature/x` of `origin`).
    pub fn branch_and_remote<'a>(&'a self, full: &'a str) -> (&'a str, Option<&'a str>) {
        let local = self.branches.iter().any(|b| b.name == full);
        self.remotes
            .iter()
            .filter(|r| !local && r.branches.iter().any(|b| b.name == full))
            .find_map(|r| {
                let name = full.strip_prefix(r.remote.as_str())?.strip_prefix('/')?;
                Some((name, Some(r.remote.as_str())))
            })
            .unwrap_or((full, None))
    }
}

/// The diff shown for the selected file of a real repository (TS `DiffState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffState {
    /// Which file and side it is for.
    pub key: String,
    /// Still loading.
    pub loading: bool,
    /// The whole diff was asked for ("Show full diff"), not the one cut at the size cap; kept
    /// while `key` stays the same.
    pub full: bool,
    /// The diff, once loaded; shared, so copies of the state (store updates, tab slices) and
    /// the diff view's rows do not copy its lines.
    pub data: Option<Arc<FileDiff>>,
    /// The error, if loading failed.
    pub error: Option<String>,
    /// Both sides of the file as bytes, for a drawing (`.imagination/**/drawing.json`) or a
    /// PNG, which the diff pane shows as pictures (Rust addition); `None` for other files and
    /// until loaded.
    pub versions: Option<Arc<crate::bridge::FileVersions>>,
}

/// Where a selected file comes from (TS `SelectedFile['src']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileSource {
    /// `wip`: the working copy.
    Wip,
    /// `commit`: the selected commit.
    Commit,
}

/// Which side of a working-copy file to show (TS `'unstaged' | 'staged'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileArea {
    /// `unstaged`.
    Unstaged,
    /// `staged`.
    Staged,
}

/// The selected file (TS `SelectedFile`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SelectedFile {
    /// Path.
    pub p: String,
    /// Status.
    pub s: FileStatus,
    /// Where it comes from.
    pub src: FileSource,
    /// For working-copy files: which side to show (default unstaged).
    pub area: Option<FileArea>,
}

impl SelectedFile {
    /// The file as a [`FileChange`] (path and status).
    pub fn change(&self) -> FileChange {
        FileChange {
            p: self.p.clone(),
            s: self.s,
        }
    }
}

/// A button of a toast (TS `ToastAction`).
#[derive(Debug, Clone, PartialEq)]
pub struct ToastAction {
    /// Button text.
    pub label: String,
    /// What it does.
    pub run: Callback,
}

/// The kind of a toast (TS `'error'`; absent for an ordinary toast).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToastKind {
    /// `error`: stays until closed.
    Error,
}

/// A toast (TS `Toast`).
#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    /// Id.
    pub id: String,
    /// Text.
    pub msg: String,
    /// Icon name (a Material Symbols name, as TS).
    pub icon: Option<String>,
    /// `Some(Error)` for errors.
    pub kind: Option<ToastKind>,
    /// Offers Undo.
    pub undo: bool,
    /// Fix hint.
    pub fix: Option<String>,
    /// Buttons.
    pub actions: Vec<ToastAction>,
}

/// Options of a new toast (TS `ToastOptions`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToastOptions {
    /// Icon name.
    pub icon: Option<String>,
    /// `Some(Error)` for errors.
    pub kind: Option<ToastKind>,
    /// Offers Undo.
    pub undo: bool,
    /// Fix hint.
    pub fix: Option<String>,
    /// Buttons.
    pub actions: Vec<ToastAction>,
    /// Display time in milliseconds (default 5200).
    pub ms: Option<u64>,
}

impl ToastOptions {
    /// Options with an icon (a Material Symbols name).
    pub fn with_icon(icon: &str) -> Self {
        Self {
            icon: Some(icon.to_owned()),
            ..Self::default()
        }
    }

    /// An error toast (it stays until closed) with the `error` icon.
    pub fn error() -> Self {
        Self {
            kind: Some(ToastKind::Error),
            icon: Some("error".to_owned()),
            ..Self::default()
        }
    }

    /// These options, offering Undo.
    #[must_use]
    pub fn and_undo(mut self) -> Self {
        self.undo = true;
        self
    }

    /// These options with a fix hint.
    #[must_use]
    pub fn and_fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    /// These options with buttons.
    #[must_use]
    pub fn and_actions(mut self, actions: Vec<ToastAction>) -> Self {
        self.actions = actions;
        self
    }

    /// These options with a display time in milliseconds.
    #[must_use]
    pub fn and_ms(mut self, ms: u64) -> Self {
        self.ms = Some(ms);
        self
    }
}

/// A confirmation dialog (TS `Confirm`).
#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    /// Title.
    pub title: String,
    /// Body text.
    pub body: String,
    /// What is lost for good, on lines of their own after the body (Rust addition, F-066).
    pub lost: Vec<String>,
    /// Button label.
    pub label: String,
    /// Destructive styling.
    pub danger: bool,
    /// The dialog says "Undoable with Ctrl+Z" (Rust addition: TS said it in every one).
    pub undoable: bool,
    /// What the button does.
    pub run: Callback,
    /// Another way to go on, as a button before the first (Rust addition, F-066: "Keep on a
    /// branch").
    pub alternative: Option<Alternative>,
}

/// The second way to go on of a [`Confirm`].
#[derive(Debug, Clone, PartialEq)]
pub struct Alternative {
    /// Button label.
    pub label: String,
    /// What the button does.
    pub run: Callback,
}

/// An open context menu (TS `ContextMenu`).
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenu {
    /// Window x, in pixels.
    pub x: f64,
    /// Window y, in pixels.
    pub y: f64,
    /// Commit id, for the commit menu.
    pub id: Option<String>,
    /// Lane index, for the branch menu.
    pub lane: Option<usize>,
}

/// The open menu of a branch in the left panel (Rust addition, F-066).
#[derive(Debug, Clone, PartialEq)]
pub struct BranchMenu {
    /// Window x, in pixels.
    pub x: f64,
    /// Window y, in pixels.
    pub y: f64,
    /// The branch, without the name of its remote.
    pub name: String,
    /// The remote it is on; `None` for a local one.
    pub remote: Option<String>,
}

impl BranchMenu {
    /// Its name as git shows it: `fix`, or `origin/fix`.
    pub fn full_name(&self) -> String {
        match &self.remote {
            Some(remote) => format!("{remote}/{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// The menu shown after dropping a lane on another (TS `DropMenu`).
#[derive(Debug, Clone, PartialEq)]
pub struct DropMenu {
    /// Dragged lane.
    pub src: usize,
    /// Target lane.
    pub dst: usize,
    /// Window x, in pixels.
    pub x: f64,
    /// Window y, in pixels.
    pub y: f64,
}

/// The last segment of a folder path (`/` or `\` separated, trailing separators ignored), or
/// the path itself when it has none.
pub fn folder_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    match trimmed.rsplit(['/', '\\']).next() {
        Some(name) if !name.is_empty() => name,
        _ => path,
    }
}

/// A running operation in the status bar (TS `Operation`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Operation {
    /// Label.
    pub label: String,
    /// 0 to 100, or -1 while the progress is unknown.
    pub pct: i32,
}

/// The clone dialog (TS `CloneForm`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the TS form's check boxes, field for field"
)]
pub struct CloneForm {
    /// Repository URL.
    pub url: String,
    /// Destination folder.
    pub dest: String,
    /// Shallow.
    pub depth: bool,
    /// Single branch.
    pub single: bool,
    /// Blobless.
    pub blobless: bool,
    /// Sparse.
    pub sparse: bool,
    /// Progress while cloning, `None` when idle.
    pub pct: Option<i32>,
}

/// The create-PR dialog (TS `PrForm`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrForm {
    /// Source lane.
    pub src: usize,
    /// Target lane.
    pub dst: usize,
    /// Title.
    pub title: String,
    /// Draft.
    pub draft: bool,
}

/// Which sides of one conflict land in the merge output (TS `ConflictChoice` of
/// `model/merge.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ConflictChoice {
    /// Take the current (ours) side.
    pub c: bool,
    /// Take the incoming (theirs) side.
    pub i: bool,
}

/// The choices of every conflict (TS `MergeChoices`).
pub type MergeChoices = BTreeMap<ConflictId, ConflictChoice>;

/// An action of an interactive-rebase todo item (TS `RebaseAction` of `model/rebase.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RebaseAction {
    /// `pick`.
    Pick,
    /// `reword`.
    Reword,
    /// `squash`.
    Squash,
    /// `fixup`.
    Fixup,
    /// `edit`.
    Edit,
    /// `drop`.
    Drop,
}

/// An interactive-rebase todo item (TS `TodoItem`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TodoItem {
    /// Commit id.
    pub id: String,
    /// Action.
    pub action: RebaseAction,
    /// Summary.
    pub msg: String,
}

/// What the bottom pane shows (Rust addition, ADR-0007): the diff or one of the analysis
/// boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Board {
    /// The diff of the selected file.
    #[default]
    Diff,
    /// Board B: impact map.
    Impact,
    /// Board C: gained and lost.
    Ledger,
    /// Board D: review tour.
    Tour,
}

impl Board {
    /// Every board, in tab order.
    pub const ALL: [Self; 4] = [Self::Diff, Self::Impact, Self::Ledger, Self::Tour];

    /// The tab's label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Diff => "Diff",
            Self::Impact => "Impact",
            Self::Ledger => "Gained / lost",
            Self::Tour => "Review tour",
        }
    }

    /// A stable name (element ids).
    pub fn name(self) -> &'static str {
        match self {
            Self::Diff => "diff",
            Self::Impact => "impact",
            Self::Ledger => "ledger",
            Self::Tour => "tour",
        }
    }
}

/// Where an analysis stands for the bottom pane's target.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum AnalysisStatus {
    /// Nothing asked.
    #[default]
    Idle,
    /// Preparing the plan (local).
    Preparing,
    /// The consent dialog shows this plan.
    Consent(Arc<AnalysisPlan>),
    /// Sent or being sent; the phase once the core reports one.
    Running {
        /// The plan.
        plan: Arc<AnalysisPlan>,
        /// The latest phase.
        phase: Option<Phase>,
    },
    /// A result.
    Ready(Arc<Analysis>),
    /// A failure, with its card.
    Failed(Arc<AnalysisError>),
}

/// Lines the diff view scrolls to once (a claim was revealed).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reveal {
    /// Counts the reveals: the view acts once per value.
    pub seq: u64,
    /// The file.
    pub path: Arc<str>,
    /// Which numbering.
    pub side: Side,
    /// First line.
    pub start: u32,
    /// Last line.
    pub end: u32,
}

/// "Analyse with Claude" in the window (Rust addition, ADR-0007). The board, the tour position
/// and the target are per tab; results reload from the core's disk cache, so no result is kept
/// per tab. The API key is never here: its draft lives only in the settings dialog.
#[derive(Debug, Clone, PartialEq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of the boards and their status cards"
)]
pub struct AnalysisState {
    /// The target the status is for ([`AnalysisTarget::key`](crate::analysis::AnalysisTarget::key)).
    pub target_key: Option<String>,
    /// Where it stands.
    pub status: AnalysisStatus,
    /// The board shown.
    pub board: Board,
    /// The review tour's position.
    pub tour_pos: TourPos,
    /// The reviewer's marks of the result shown, by claim id.
    pub marks: Arc<BTreeMap<String, Mark>>,
    /// Paths whose default inclusion the user flipped in the consent dialog.
    pub excluded: Arc<std::collections::BTreeSet<Arc<str>>>,
    /// The result shown while a cached one reloads (no flicker).
    pub previous: Option<Arc<Analysis>>,
    /// The latest plan (the Analyse button's estimate tooltip).
    pub plan: Option<Arc<AnalysisPlan>>,
    /// The consent dialog's "Preview exact prompt" text.
    pub preview: Option<Arc<str>>,
    /// Lines the diff view scrolls to.
    pub reveal: Option<Reveal>,
    /// The `D` id whose candidate popover is open.
    pub candidate: Option<Arc<str>>,
    /// The highlighted chain of effect.
    pub chain: Option<usize>,
    /// The user cancelled after the request was sent ("may still be charged").
    pub cancelled_after_send: bool,
    /// The live region's text (phases, completion, errors).
    pub announce: String,
    /// The announcement is an error (`Role::Alert`).
    pub announce_error: bool,
    /// The analysis settings, once read (window-wide).
    pub settings: Option<AnalysisSettings>,
    /// The key's source and keychain, once read (window-wide; never the key).
    pub key_status: Option<KeyStatus>,
    /// The Claude Code CLI's status (window-wide): checked when the settings dialog opens and
    /// on its "Check" button only.
    pub cli_status: CliStatus,
    /// The settings dialog offers to delete this many cached analyses (analysis was turned
    /// off).
    pub cache_offer: Option<u64>,
    /// The settings dialog's key was saved (it clears its draft).
    pub key_saved: bool,
    /// The ledger section "Removed public symbols" is expanded.
    pub show_removed: bool,
    /// Skim chapters the user opened, by index.
    pub opened_chapters: Arc<std::collections::BTreeSet<usize>>,
}

impl AnalysisState {
    /// The result shown: the current one, or the previous while a reload is pending.
    pub fn shown(&self) -> Option<&Arc<Analysis>> {
        match &self.status {
            AnalysisStatus::Ready(a) => Some(a),
            AnalysisStatus::Idle | AnalysisStatus::Preparing => self.previous.as_ref(),
            _ => None,
        }
    }

    /// A run is being prepared or sent: the Analyse button is disabled.
    pub fn busy(&self) -> bool {
        matches!(
            self.status,
            AnalysisStatus::Preparing | AnalysisStatus::Running { .. }
        )
    }
}

/// The bottom pane (TS `'diff' | 'merge'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BottomPane {
    /// `diff`.
    Diff,
    /// `merge`: the merge tool.
    Merge,
}

/// The part of the state that undo/redo restores in the demo (TS `Snapshot`).
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Commits (copy-on-write: a snapshot shares them with the state it was taken from).
    pub commits: Shared<Commit>,
    /// Merged work folded into its merge commits.
    pub folds: Shared<Fold>,
    /// Lanes.
    pub lanes: Shared<Lane>,
    /// Working-copy files.
    pub wip: Vec<WipFile>,
    /// Stashes.
    pub stashes: Vec<Stash>,
    /// Pills.
    pub refs: Vec<BranchRef>,
    /// Scripted rebase in progress.
    pub rebase: Option<Box<RebaseState>>,
    /// Checked-out lane.
    pub head: usize,
    /// Staged hunks per path (TS `Record<string, Record<number, boolean>>`).
    pub hunk_staged: BTreeMap<String, BTreeMap<usize, bool>>,
    /// Merge-tool choices.
    pub mc: MergeChoices,
    /// Bottom pane.
    pub bottom: BottomPane,
    /// Selection.
    pub sel: Selection,
}

/// A scripted (demo) rebase stopped on a conflict (TS `RebaseState`).
#[derive(Debug, Clone, PartialEq)]
pub struct RebaseState {
    /// State before the rebase.
    pub snap: Snapshot,
    /// The commit being replayed.
    pub pending: Commit,
    /// Conflict resolved.
    pub resolved: bool,
}

/// An undo or redo entry (TS `HistoryEntry`).
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    /// Label.
    pub label: String,
    /// The state to restore (demo only; real repositories undo through the core's journal).
    pub snap: Option<Box<Snapshot>>,
}

/// The pre-commit hook state of the commit form (TS `{ running?, failed? } | null`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct HookState {
    /// Running.
    pub running: bool,
    /// Failed.
    pub failed: bool,
}

/// The line counts of the working copy (Rust addition: the changed-files trees), loaded while
/// the working changes are shown; `None` until loaded. Shared, so the views compare them by
/// identity.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WipStats {
    /// The staged files.
    pub staged: Option<Arc<[FileStat]>>,
    /// The unstaged files, untracked included.
    pub unstaged: Option<Arc<[FileStat]>>,
    /// Counts the loads applied (a newer load cancels an older one, whose answer is dropped).
    pub generation: u64,
}

/// Which working-copy files the composition bar splits (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WipScope {
    /// Staged and unstaged.
    #[default]
    All,
    /// Staged only.
    Staged,
    /// Unstaged only.
    Unstaged,
}

/// What the changed-files trees keep between renders (Rust addition): the commit tree's and the
/// working-copy trees' expansion and filter, the composition bar's split and scope.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TreeUiState {
    /// The commit's tree.
    pub commit: TreeUi,
    /// The staged and unstaged trees (their keys carry the side, so they share the overrides).
    pub wip: TreeUi,
    /// How the composition bar splits.
    pub split: Split,
    /// Which working-copy files the bar splits.
    pub wip_scope: WipScope,
}

/// The right panel's mode (TS `'auto' | 'pr'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RightPanelMode {
    /// `auto`: follows the selection.
    Auto,
    /// `pr`: the pull request.
    PullRequest,
}

/// The whole state of the window (TS `AppState`, which extends `Snapshot`; the snapshot fields
/// come first here, flattened as in TS).
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the TS state's flags, field for field (rust-coding-standards.md §15.3)"
)]
pub struct AppState {
    // Snapshot fields.
    /// Commits (copy-on-write, [`Shared`]: copying the state does not copy the history).
    pub commits: Shared<Commit>,
    /// The work of merged branches folded into its merge commits, by merge
    /// (Rust addition, [`crate::fold`]); empty while "Show merged work" is on.
    pub folds: Shared<Fold>,
    /// Lanes.
    pub lanes: Shared<Lane>,
    /// Working-copy files.
    pub wip: Vec<WipFile>,
    /// Stashes.
    pub stashes: Vec<Stash>,
    /// Pills.
    pub refs: Vec<BranchRef>,
    /// Scripted rebase in progress.
    pub rebase: Option<Box<RebaseState>>,
    /// Checked-out lane.
    pub head: usize,
    /// Staged hunks per path.
    pub hunk_staged: BTreeMap<String, BTreeMap<usize, bool>>,
    /// Merge-tool choices.
    pub mc: MergeChoices,
    /// Bottom pane.
    pub bottom: BottomPane,
    /// Selection.
    pub sel: Selection,

    // Tab state outside snapshots.
    /// What a real repository loaded for its commits after the history (details, sizes), by
    /// commit id; beside [`commits`](Self::commits) so loading it leaves the list untouched.
    /// Read it through [`detailed`](Self::detailed) and [`loaded_churn`](Self::loaded_churn).
    pub extras: Extras,

    // Window state.
    /// Tabs.
    pub tabs: Vec<Tab>,
    /// Active tab index.
    pub active: usize,
    /// Theme.
    pub theme: ThemeKind,
    /// Hovered lane.
    pub hover_lane: Option<usize>,
    /// Hovered commit.
    pub hover_node: Option<String>,
    /// Hidden lanes.
    pub hidden: BTreeMap<usize, bool>,
    /// Solo lane.
    pub solo: Option<usize>,
    /// Focus HEAD.
    pub focus_head: bool,
    /// Selected file.
    pub sel_file: Option<SelectedFile>,
    /// Diff layout.
    pub diff_mode: DiffMode,
    /// Ignore whitespace.
    pub ws: bool,
    /// Selected diff lines (TS `Record<string, true>`: a set of keys).
    pub sel_lines: std::collections::BTreeSet<String>,
    /// Commit summary.
    pub summary: String,
    /// Commit description.
    pub desc: String,
    /// Amend.
    pub amend: bool,
    /// Skip hooks.
    pub skip_hooks: bool,
    /// Pre-commit hook state.
    pub hook: Option<HookState>,
    /// The demo hook failed once.
    pub hook_failed_once: bool,
    /// Show the base pane of the merge tool.
    pub show_base: bool,
    /// Right panel mode.
    pub rp: RightPanelMode,
    /// Open modal.
    pub modal: Option<Modal>,
    /// Open confirmation.
    pub confirm: Option<Confirm>,
    /// Command palette open.
    pub palette: bool,
    /// Palette query.
    pub pq: String,
    /// Palette highlighted index.
    pub p_idx: usize,
    /// What the palette lists (Rust addition); back to commands when it closes.
    pub palette_mode: PaletteMode,
    /// Context menu.
    pub ctx: Option<ContextMenu>,
    /// Toasts (at most four).
    pub toasts: Vec<Toast>,
    /// Undo stack.
    pub hist: Vec<HistoryEntry>,
    /// Redo stack.
    pub fut: Vec<HistoryEntry>,
    /// Running operation.
    pub op: Option<Operation>,
    /// The folder being opened (`AppStore::open_repository`), until its tab shows or the open
    /// failed; the start screen shows it while it covers the window.
    pub opening: Option<String>,
    /// Last fetch text.
    pub last_fetch: String,
    /// Why the live updates of each real repository are degraded, by repository id (Rust
    /// addition: the core's `repo.degraded` reasons; no entry when they are not).
    pub degraded: BTreeMap<String, Vec<String>>,
    /// Commit search.
    pub search: String,
    /// Interactive-rebase todo list.
    pub ir: Vec<TodoItem>,
    /// Focused todo row.
    pub ir_focus: usize,
    /// Lane being rebased.
    pub ir_lane: usize,
    /// Lane rebased onto.
    pub ir_onto: usize,
    /// Drop menu.
    pub drop: Option<DropMenu>,
    /// Lane under a dragged lane.
    pub drag_over: Option<usize>,
    /// Pull options menu open.
    pub pull_menu: bool,
    /// Pull mode.
    pub pull_mode: PullMode,
    /// Left panel open.
    pub left_open: bool,
    /// Right panel open.
    pub right_open: bool,
    /// Bottom pane open (Rust addition).
    pub bottom_open: bool,
    /// The left panel's chosen width; `None` for the automatic one (Rust addition).
    pub left_width: Option<f32>,
    /// The right panel's chosen width; `None` for the automatic one (Rust addition).
    pub right_width: Option<f32>,
    /// The bottom pane's chosen height; `None` for the automatic one (Rust addition).
    pub bottom_height: Option<f32>,
    /// Collapsed left-panel sections by title; the worktrees' under
    /// [`WORKTREES_SECTION`](crate::worktrees::WORKTREES_SECTION) and
    /// [`MAIN_FOLDER_SECTION`](crate::worktrees::MAIN_FOLDER_SECTION).
    pub collapsed: BTreeMap<String, bool>,
    /// Left-panel filter.
    pub filter: String,
    /// Files as a tree.
    pub list_tree: bool,
    /// The working copy's line counts (Rust addition; per tab).
    pub wip_stats: WipStats,
    /// The changed-files trees' expansion, filter and composition split (Rust addition; per
    /// tab).
    pub tree_ui: TreeUiState,
    /// The repository's layers of the composition bar (Rust addition: `ui.diffLayers`, or the
    /// built-in rules; per tab).
    pub layer_map: Arc<LayerMap>,
    /// Clone dialog.
    pub clone: CloneForm,
    /// Reset dialog mode.
    pub reset_mode: crate::bridge::ResetMode,
    /// Reset target commit.
    pub reset_target: Option<String>,
    /// Create-PR dialog.
    pub pr_form: PrForm,
    /// New branch name.
    pub new_branch: String,
    /// New branch start point.
    pub branch_at: Option<String>,
    /// Checkout target lane (checkout with local changes).
    pub co_target: Option<usize>,
    /// Commits loaded.
    pub loaded: usize,
    /// "Show merged work": the history of merged and deleted branches on lanes of its own
    /// instead of folded into its merge commits (Rust addition; the `ui.showMergedWork`
    /// setting).
    pub show_merged: bool,
    /// Start-screen filter.
    pub start_q: String,
    /// Graph zoom.
    pub zoom: f64,
    /// Star sizes.
    pub size_by: SizeBy,
    /// Real repositories only.
    pub repo: Option<RepoMeta>,
    /// Diff of the selected file (real repositories).
    pub diff: Option<DiffState>,
    /// Open credential prompt.
    pub credential: Option<CredentialPrompt>,
    /// Recent repositories, `None` until loaded.
    pub recents: Option<Vec<RecentRepository>>,
    /// Remote of a push to a new upstream.
    pub push_remote: String,
    /// Authors of the real repositories opened in this window, by key (lower-cased e-mail);
    /// filled from snapshots and commit details (TS `registerAuthors`, module state in TS).
    pub authors: Authors,
    /// "Analyse with Claude": the bottom pane's boards, the run and its dialogs (Rust addition,
    /// ADR-0007).
    pub analysis: AnalysisState,
    /// A drawing to open in the active Imagination tab, as a repository-relative path
    /// (`.imagination/<drawing>/drawing.json`): "Open in Imagination" in the diff pane sets it
    /// and the window takes it (Rust addition).
    pub imagination_open: Option<String>,
    /// The active profile, its editor's save state and the active repository's own identity
    /// (Rust addition, F-141).
    pub profile: ProfileState,
    /// The "Initialize git repository" dialog's form (Rust addition, F-028).
    pub init: InitForm,
    /// What the folder tabs' homes show, by folder path (Rust addition).
    pub folder_homes: BTreeMap<String, FolderHome>,
    /// The repositories found below each folder tab's folder, by folder path like
    /// [`folder_homes`](Self::folder_homes) (Rust addition, F-195).
    pub folder_repos: BTreeMap<String, crate::folder_repos::FolderRepos>,
    /// The folders opened in a folder tab that are not git repositories (yet), by path (Rust
    /// addition): their Imagination tabs have no history ([`AppState::imagination_git`]). A
    /// folder leaves it when it is initialised or found to have become a repository.
    pub no_git: std::collections::BTreeSet<String>,
    /// "What's new in Gitaverse": the release notes the dialog lists (Rust addition, F-148).
    pub whats_new: WhatsNewState,
    /// Architecture, a second view of a repository or folder tab, by the tab's folder path
    /// (Rust addition, F-197; [`crate::architecture`]).
    pub architecture: ArchitectureState,
    /// The worktrees of each open repository, by repository id (Rust addition, F-066); no entry
    /// until read, or when they can't be read.
    pub worktrees: BTreeMap<String, Arc<Worktrees>>,
    /// The open menu of a worktree in the left panel.
    pub worktree_menu: Option<WorktreeMenu>,
    /// The open menu of a branch of a real repository in the left panel.
    pub branch_menu: Option<BranchMenu>,
    /// The "New worktree" dialog's form, while it is open.
    pub new_worktree: Option<NewWorktree>,
    /// The question about removing a worktree, while it is open.
    pub remove_worktree: Option<RemoveWorktree>,
    /// The folder of a worktree that was just made: the left panel scrolls to its row once it
    /// shows it.
    pub reveal_worktree: Option<String>,
    /// The system asks for reduced motion (Rust addition): the window sets it, and nothing in
    /// Architecture moves while it is set.
    pub reduce_motion: bool,
}

/// What the "What's new in Gitaverse" dialog lists (Rust addition, F-148).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WhatsNewState {
    /// The entries shown; the dialog shows only while it is set.
    pub view: Option<Arc<crate::whats_new::WhatsNewView>>,
    /// The build has no release notes: the dialog says so.
    pub empty_notes: bool,
}

/// The active profile as the title bar and the profile editor show it (Rust addition, F-141).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileState {
    /// The active profile; `None` without a bridge or until loaded.
    pub view: Option<ProfileView>,
    /// Why the profile could not be read.
    pub load_error: Option<String>,
    /// A save is running.
    pub saving: bool,
    /// Why the last save failed (or the client-side check's finding).
    pub error: Option<ProfileSaveError>,
    /// The active real repository's own `user.name`/`user.email` (local or worktree config),
    /// read when the editor opens.
    pub repo_override: Option<RepoIdentityOverride>,
    /// The editor's SSH key part: its draft, the keys of `~/.ssh` and the file checks.
    pub ssh: ProfileSshState,
}

impl AppState {
    /// The state of a window with a real-repository backend before anything is opened: one
    /// start tab and an empty repository slice (TS `initialState(true)`, that is `emptySlice()`
    /// plus the window defaults). The demo state (TS `initialState(false)`) needs the demo data
    /// and is the `gitaverse-ui-model` porter's.
    pub fn start_screen() -> Self {
        Self {
            commits: Shared::new(),
            folds: Shared::new(),
            lanes: Shared::new(),
            extras: Extras::default(),
            wip: Vec::new(),
            stashes: Vec::new(),
            refs: Vec::new(),
            rebase: None,
            head: 0,
            hunk_staged: BTreeMap::new(),
            mc: [
                (ConflictId::H1, ConflictChoice::default()),
                (ConflictId::H2, ConflictChoice::default()),
            ]
            .into_iter()
            .collect(),
            bottom: BottomPane::Diff,
            sel: Selection::Wip,
            tabs: vec![Tab {
                id: "start".to_owned(),
                name: "New tab".to_owned(),
                kind: TabKind::Start,
                path: None,
                repo_id: None,
            }],
            active: 0,
            theme: ThemeKind::Dark,
            hover_lane: None,
            hover_node: None,
            hidden: BTreeMap::new(),
            solo: None,
            focus_head: false,
            sel_file: None,
            diff_mode: DiffMode::Unified,
            ws: false,
            sel_lines: std::collections::BTreeSet::new(),
            summary: String::new(),
            desc: String::new(),
            amend: false,
            skip_hooks: false,
            hook: None,
            hook_failed_once: false,
            show_base: false,
            rp: RightPanelMode::Auto,
            modal: None,
            confirm: None,
            palette: false,
            pq: String::new(),
            p_idx: 0,
            palette_mode: PaletteMode::Commands,
            ctx: None,
            toasts: Vec::new(),
            hist: Vec::new(),
            fut: Vec::new(),
            op: None,
            opening: None,
            last_fetch: "never".to_owned(),
            degraded: BTreeMap::new(),
            search: String::new(),
            ir: Vec::new(),
            ir_focus: 0,
            // TS `LANE.minimap` and `LANE.develop` of the demo data.
            ir_lane: 3,
            ir_onto: 2,
            drop: None,
            drag_over: None,
            pull_menu: false,
            pull_mode: PullMode::Ff,
            left_open: true,
            right_open: true,
            bottom_open: true,
            left_width: None,
            right_width: None,
            bottom_height: None,
            collapsed: [("Submodules".to_owned(), true)].into_iter().collect(),
            filter: String::new(),
            list_tree: true,
            wip_stats: WipStats::default(),
            tree_ui: TreeUiState::default(),
            layer_map: Arc::new(LayerMap::default_rules()),
            // The URL starts empty, so nobody has to clear a sample address; the dialog shows
            // an example as the field's hint (TS pre-filled a demo URL).
            clone: CloneForm {
                url: String::new(),
                dest: "~/code/gitaverse-demo".to_owned(),
                depth: false,
                single: false,
                blobless: true,
                sparse: false,
                pct: None,
            },
            reset_mode: crate::bridge::ResetMode::Mixed,
            reset_target: None,
            // TS `LANE.oauth` and `LANE.develop` of the demo data.
            pr_form: PrForm {
                src: 4,
                dst: 2,
                title: String::new(),
                draft: true,
            },
            new_branch: String::new(),
            branch_at: None,
            co_target: None,
            loaded: 0,
            show_merged: false,
            start_q: String::new(),
            zoom: 1.0,
            size_by: SizeBy::Lines,
            repo: None,
            diff: None,
            credential: None,
            recents: None,
            push_remote: "origin".to_owned(),
            authors: Authors::new(),
            analysis: AnalysisState::default(),
            imagination_open: None,
            profile: ProfileState::default(),
            init: InitForm::default(),
            folder_homes: BTreeMap::new(),
            folder_repos: BTreeMap::new(),
            no_git: std::collections::BTreeSet::new(),
            whats_new: WhatsNewState::default(),
            architecture: ArchitectureState::default(),
            worktrees: BTreeMap::new(),
            worktree_menu: None,
            branch_menu: None,
            new_worktree: None,
            remove_worktree: None,
            reveal_worktree: None,
            reduce_motion: false,
        }
    }

    /// The author shown for `id` (TS `author`): a registered author of a real repository, a
    /// demo author, or "Unknown".
    pub fn author(&self, id: &str) -> Author {
        crate::demo::author(&self.authors, id)
    }

    /// Two letters for an author's avatar (TS `initials`).
    pub fn initials(&self, id: &str) -> String {
        crate::demo::initials(&self.authors, id)
    }

    /// The active tab.
    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    /// The worktrees of the active tab's repository; `None` until read and when they can't be
    /// read. The demo's are invented.
    pub fn active_worktrees(&self) -> Option<&Worktrees> {
        if self.in_demo() {
            return Some(crate::demo::worktrees());
        }
        let repo_id = self.active_tab()?.repo_id.as_ref()?;
        self.worktrees.get(repo_id).map(Arc::as_ref)
    }

    /// The other worktree of the active tab's repository that has the local branch `name`
    /// checked out: the branch can be neither checked out nor deleted here.
    pub fn worktree_of_branch(&self, name: &str) -> Option<&Worktree> {
        self.active_worktrees()?.with_branch(name)
    }

    /// The changed files of `worktree`, a row of [`active_worktrees`](Self::active_worktrees);
    /// `None` when not known. The tab's own are the ones its working copy shows.
    pub fn worktree_changes(&self, worktree: &Worktree) -> Option<u32> {
        if worktree.is_current && !worktree.is_bare {
            return u32::try_from(self.wip.len()).ok();
        }
        worktree.changes
    }

    /// The folder of the active tab when it is a folder tab ([`TabKind::Folder`]).
    pub fn active_folder(&self) -> Option<&str> {
        self.active_tab()
            .filter(|t| t.kind == TabKind::Folder)
            .and_then(|t| t.path.as_deref())
    }

    /// A menu or an overlay of the window is open: a dialog, a confirmation, the palette, a
    /// credential prompt, a context menu, the drop menu or the pull options. Hover tooltips do
    /// not show then, so none draws over it.
    pub fn menu_or_overlay_open(&self) -> bool {
        self.modal.is_some()
            || self.confirm.is_some()
            || self.palette
            || self.credential.is_some()
            || self.ctx.is_some()
            || self.worktree_menu.is_some()
            || self.branch_menu.is_some()
            || self.drop.is_some()
            || self.pull_menu
    }

    /// The key of the active tab's Architecture in [`ArchitectureState::views`]: the folder
    /// path of a repository or folder tab, [`DEMO_KEY`](crate::architecture::DEMO_KEY) for the
    /// demo repository's tab; `None` on the start, loading and Imagination tabs.
    pub fn architecture_key(&self) -> Option<String> {
        let tab = self.active_tab()?;
        match tab.kind {
            TabKind::Repo => Some(
                tab.path
                    .clone()
                    .unwrap_or_else(|| crate::architecture::DEMO_KEY.to_owned()),
            ),
            TabKind::Folder => tab.path.clone(),
            TabKind::Loading | TabKind::Start | TabKind::Imagination => None,
        }
    }

    /// The active tab's Architecture, when it has one.
    pub fn active_architecture(&self) -> Option<&ArchView> {
        self.architecture.views.get(&self.architecture_key()?)
    }

    /// Whether the active tab shows its Architecture instead of its usual content.
    pub fn architecture_shown(&self) -> bool {
        self.active_architecture().is_some_and(|v| v.shown)
    }

    /// The repositories of the active folder tab's home, when the active tab is a folder tab.
    pub fn active_folder_repos(&self) -> Option<&crate::folder_repos::FolderRepos> {
        self.folder_repos.get(self.active_folder()?)
    }

    /// Whether a tab shows the repository at `path` or is opening it, by the rule of
    /// [`open_repo_paths`](Self::open_repo_paths) (a folder home's row is then marked `open`).
    pub fn repo_open(&self, path: &str) -> bool {
        self.tabs
            .iter()
            .any(|t| t.shows_repo() && t.path.as_deref() == Some(path))
    }

    /// The paths of the repositories a tab shows ([`TabKind::Repo`]) or is opening (the
    /// placeholders of the session restore and of the bulk open). A folder tab and an
    /// Imagination tab's restore placeholder do not count. A folder home marks these rows
    /// `open`.
    pub fn open_repo_paths(&self) -> std::collections::BTreeSet<String> {
        self.tabs
            .iter()
            .filter(|t| t.shows_repo())
            .filter_map(|t| t.path.clone())
            .collect()
    }

    /// Whether the Imagination tab `tab` (or any tab of a folder) has a git history: a folder
    /// opened as a folder tab and not initialised since has none, so Imagination shows its
    /// "Version history appears once this folder is a git repository." state instead of the
    /// History panel and the compare entry points (Rust addition).
    pub fn imagination_git(&self, tab: &Tab) -> crate::imagination::ImaginationGitState {
        use crate::imagination::ImaginationGitState;
        match tab.path.as_deref() {
            Some(path) if tab.kind == TabKind::Folder || self.no_git.contains(path) => {
                ImaginationGitState::NoGit {
                    folder: path.to_owned(),
                }
            }
            _ => ImaginationGitState::Repository,
        }
    }

    /// Who the init dialog's first commit is by, for its label "Make a first commit (as …)":
    /// the global git config's name, else the profile's git name, else its display name; `None`
    /// until the profile has loaded.
    pub fn init_commit_as(&self) -> Option<String> {
        let v = self.profile.view.as_ref()?;
        v.global
            .name
            .clone()
            .or_else(|| v.identity.name.clone())
            .or_else(|| Some(v.display_name.clone()).filter(|n| !n.trim().is_empty()))
    }

    /// The lanes the graph shows, in order: Hide, Solo and Focus HEAD applied
    /// ([`crate::graph::visible_lanes`]). The graph and the keyboard both read it.
    pub fn visible_lanes(&self) -> Vec<usize> {
        crate::graph::visible_lanes(crate::graph::LaneVisibility {
            lanes: &self.lanes,
            hidden: &self.hidden,
            solo: self.solo,
            focus_head: self.focus_head,
            head: self.head,
        })
    }

    /// The lane that carries the working changes: HEAD's, or the rebased one during the demo's
    /// scripted rebase.
    pub fn wip_lane(&self) -> usize {
        if self.rebase.is_some() {
            crate::demo::lane::CRLF
        } else {
            self.head
        }
    }

    /// The commit HEAD points at, as far as the repository says: a full id on a branch, the
    /// short one when HEAD is detached; `None` without commits and in the demo.
    pub fn head_commit_id(&self) -> Option<&str> {
        let repo = self.repo.as_ref()?;
        match repo.head_state {
            HeadState::Branch => repo
                .branches
                .iter()
                .find(|b| b.current)
                .map(|b| b.at.as_str()),
            HeadState::Detached => Some(repo.head_name.as_str()),
            HeadState::Unborn => None,
        }
    }

    /// The name of lane `i`, empty when there is none (TS `s.lanes[i]?.name ?? ''`).
    pub fn lane_name(&self, i: usize) -> &str {
        self.lanes.get(i).map_or("", |l| l.name.as_str())
    }

    /// The name of the lane commit `c` is drawn on, for that commit: on a row of merged
    /// history shared by several chains, the name of the commit's own chain
    /// ([`Lane::chain_of`](crate::Lane::chain_of)), else [`lane_name`](Self::lane_name).
    pub fn lane_name_at(&self, c: &Commit) -> &str {
        let Some(lane) = self.lanes.get(c.lane) else {
            return "";
        };
        lane.chain_of
            .get(&c.id)
            .and_then(|&k| lane.names.get(k))
            .map_or(lane.name.as_str(), String::as_str)
    }

    /// The commit with id `id`, drawn or folded into a merge ([`fold_of`](Self::fold_of)).
    pub fn commit(&self, id: &str) -> Option<&Commit> {
        self.commits.iter().find(|c| c.id == id).or_else(|| {
            self.folds
                .iter()
                .flat_map(|f| f.commits.iter())
                .find(|c| c.id == id)
        })
    }

    /// The fold of merge commit `merge`, when it brought in folded work.
    pub fn fold_at(&self, merge: &str) -> Option<&Fold> {
        self.folds.iter().find(|f| f.merge == merge)
    }

    /// The fold that holds commit `id`, when it is folded.
    pub fn fold_of(&self, id: &str) -> Option<&Fold> {
        self.folds
            .iter()
            .find(|f| f.commits.iter().any(|c| c.id == id))
    }

    /// The commit the graph shows for `id`: its merge when it is folded, else itself.
    pub fn drawn_id<'a>(&'a self, id: &'a str) -> &'a str {
        self.fold_of(id).map_or(id, |f| f.merge.as_str())
    }

    /// Commit `c` with what was loaded for it after the history ([`extras`](Self::extras)):
    /// its files, body, co-authors, size and signature. Borrowed when nothing was loaded; a
    /// field the commit already carries (the demo) wins.
    pub fn detailed<'a>(&self, c: &'a Commit) -> Cow<'a, Commit> {
        let Some(e) = self.extras.get(&c.id) else {
            return Cow::Borrowed(c);
        };
        let mut out = c.clone();
        if out.files.is_none() {
            out.files.clone_from(&e.files);
        }
        if out.body.is_empty() {
            out.body.clone_from(&e.body);
        }
        if out.co.is_empty() {
            out.co.clone_from(&e.co);
        }
        out.churn = out.churn.or(e.churn);
        out.signed = out.signed.or(e.signed);
        Cow::Owned(out)
    }

    /// The changed files of commit `id` with their line counts: what its details loaded, or for
    /// a demo commit counts made from its demo hunks; `None` while a real commit's details
    /// load.
    pub fn commit_stats(&self, id: &str) -> Option<Arc<[FileStat]>> {
        if let Some(stats) = self.extras.get(id).and_then(|e| e.stats.clone()) {
            return Some(stats);
        }
        let c = self.commit(id)?;
        if crate::demo::is_object_id(&c.id) && c.files.is_none() {
            return None;
        }
        Some(crate::demo::stats_for(c))
    }

    /// The size loaded for commit `id` after the history, when there is one (what the graph
    /// passes to [`node_size`](crate::graph::node_size) for each star).
    pub fn loaded_churn(&self, id: &str) -> Option<Churn> {
        self.extras.get(id).and_then(|e| e.churn)
    }
}
