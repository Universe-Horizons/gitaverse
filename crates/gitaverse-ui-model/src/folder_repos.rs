//! The repositories below a folder, for a folder tab's home (Rust addition, F-195).
//!
//! A folder tab lists the git repositories found below its folder, each with its branch, its
//! uncommitted changes and its last commit, and opens one or many of them. The core scans the
//! folder and reads each repository's status (`folders.scan`, `folders.repos`); the bridge maps
//! its records to the ones here ([`FolderScan`], [`FolderRepoSummaries`]). The store keeps one
//! [`FolderRepos`] per folder tab in [`AppState::folder_repos`](crate::AppState::folder_repos)
//! and the functions of this module write every text the view shows: the header line
//! ([`header_text`]), a row ([`row_text`], [`row_aria`]), the list's accessible name
//! ([`list_name`]), the open button ([`open_button`]) and the status bar's count
//! ([`status_bar_suffix`]). They are pure: the view renders what they return.
//!
//! The rows are kept in the order of their relative paths, folder by folder ([`sort_rows`]), so
//! siblings stay together and a deeper scan puts new rows where one would look for them. A row
//! can be ticked only when "Open selected" would open it ([`selectable`]): never a bare
//! repository, never one a tab shows already.
//!
//! Each row also gets a one-line summary of the repository's services (wave 4, F-199;
//! ui-spec.md section 12): its services, data stores and external systems, from its saved
//! model or a quick read of its manifests ([`services_line`]).

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::architecture::{ArchRootSummary, ArchSource, Tone, and_list, count};
use crate::demo::{format_date, relative_date};
use crate::graph::fmt_thousands;
use crate::init::is_filesystem_root;
use crate::state::folder_name;

/// The menu entry that opens a folder's repository in a tab; the words of these four are the
/// same in every menu of a folder.
pub const MENU_OPEN: &str = "Open";
/// The menu entry that opens a terminal in a folder.
pub const MENU_TERMINAL: &str = "Open in terminal";
/// The menu entry that shows a folder in the system's file browser.
pub const MENU_REVEAL: &str = "Reveal in file browser";
/// The menu entry that copies a folder's path.
pub const MENU_COPY_PATH: &str = "Copy path";

/// Levels below the folder a first scan searches.
pub const SCAN_DEPTH: u32 = 5;
/// Levels each "Scan deeper" adds.
pub const SCAN_DEPTH_STEP: u32 = 3;
/// The deepest a scan goes.
pub const SCAN_DEPTH_MAX: u32 = 32;
/// Folders a first scan reads at most.
pub const SCAN_DIRECTORIES: u32 = 20_000;
/// What each "Scan deeper" multiplies the folder budget by.
pub const SCAN_DIRECTORIES_FACTOR: u32 = 5;
/// The most folders a scan reads.
pub const SCAN_DIRECTORIES_MAX: u32 = 200_000;
/// Repositories whose summaries the store asks for after a scan; the rest load as the list
/// scrolls ([`AppStore::note_folder_rows_shown`](crate::AppStore::note_folder_rows_shown)).
pub const SUMMARY_FIRST: usize = 200;
/// Repositories per summary request.
pub const SUMMARY_BATCH: usize = 16;
/// Summaries older than this reload when the folder tab is shown again, in milliseconds.
pub const SUMMARIES_STALE_MS: i64 = 5_000;
/// A scan older than this runs again when the folder tab is shown again, in milliseconds.
pub const SCAN_STALE_MS: i64 = 60_000;
/// The filter field shows only above this many rows.
pub const FILTER_ABOVE: usize = 8;
/// Opening more repositories than this at once asks first.
pub const CONFIRM_ABOVE: usize = 8;

/// The toast of Open on a bare repository, and a bare row's tooltip.
pub const BARE_NO_WORKING_FOLDER: &str =
    "Bare repositories have no working folder, so there is nothing to show yet.";
/// The header of the home folder, which is not scanned until asked.
pub const ASK_HOME: &str = "Gitaverse does not search your whole home folder by itself.";
/// The header of a file-system root, which is not scanned until asked.
pub const ASK_DISK: &str = "Gitaverse does not search a whole disk by itself.";
/// The button that scans the home folder or a disk root.
pub const SCAN_FOR_REPOSITORIES: &str = "Scan for repositories…";
/// The header of a scan that found nothing.
pub const NONE_FOUND: &str = "No repositories in this folder";
/// The header while a scan runs, before it has read a folder.
pub const LOOKING: &str = "Looking for repositories…";
/// The dot every state starts with (drawn by the view before [`RowText::state`]).
pub const STATE_DOT: &str = "●";
/// A row whose summary is loading.
pub const READING: &str = "reading…";
/// A row whose summary failed (the reason is in its tooltip).
pub const COULD_NOT_BE_READ: &str = "could not be read";
/// A row without uncommitted changes.
pub const CLEAN: &str = "clean";
/// A row reached through a symbolic link, in words (its accessible name, its chips' tooltip).
pub const VIA_LINK: &str = "reached through a link";
/// A row whose repository a tab shows, in words (its accessible name, its chips' tooltip).
pub const OPEN_IN_A_TAB: &str = "open in a tab";
/// The filter field's placeholder.
pub const FILTER_PLACEHOLDER: &str = "Filter…";
/// The header's rescan button (its accessible name).
pub const SCAN_AGAIN: &str = "Scan again";
/// The link button of a running scan.
pub const STOP: &str = "Stop";
/// The button of a scan cut by its depth or folder budget.
pub const SCAN_DEEPER: &str = "Scan deeper";
/// The button of a failed scan.
pub const TRY_AGAIN: &str = "Try again";
/// Why a bare row's check box cannot be ticked (its accessible description).
pub const CHECK_BARE: &str = "A bare repository cannot be opened";
/// Why the check box of a row a tab shows cannot be ticked (its accessible description).
pub const CHECK_OPEN: &str = "Open in a tab already";
/// The toast of "Open all" when every repository listed has a tab already.
pub const ALL_OPEN_ALREADY: &str = "Every repository listed is open in a tab already";
/// The body of the confirmation before opening more than [`CONFIRM_ABOVE`] repositories.
pub const OPEN_MANY_BODY: &str =
    "Each one opens in a tab of its own, one after the other. The folder tab stays in front.";

/// What a folder found by a scan is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FolderRepoKind {
    /// A repository with a working folder.
    #[default]
    Repository,
    /// A linked worktree of another repository.
    LinkedWorktree {
        /// The main repository, as the row names it (relative to the folder when it is inside
        /// it); `None` when unknown.
        main: Option<String>,
    },
    /// A submodule's checkout found outside its repository.
    Submodule,
    /// A bare repository (no working folder).
    Bare,
}

/// A repository found below a folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderRepo {
    /// Its absolute path (the real folder, when it was also reached through a link).
    pub path: String,
    /// Its path relative to the scanned folder (`shop/api`).
    pub rel: String,
    /// What it is.
    pub kind: FolderRepoKind,
    /// It was reached through a symbolic link.
    pub via_symlink: bool,
    /// Levels below the scanned folder (1 for a direct child).
    pub depth: u32,
}

/// Why a scan stopped before it searched everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanCut {
    /// The list of repositories reached its limit.
    Repos,
    /// The scan read as many folders as it may.
    Directories,
}

/// What a scan of a folder found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderScan {
    /// The scanned folder.
    pub root: String,
    /// The repositories in the scan's order: nearer folders first, names in order within a
    /// folder (the same tree always gives the same list).
    pub repos: Vec<FolderRepo>,
    /// Why the scan stopped early, if it did.
    pub cut: Option<ScanCut>,
    /// Folders were left unsearched below the depth limit.
    pub depth_limited: bool,
    /// Folders that could not be read.
    pub unreadable: u32,
    /// Folders read.
    pub directories: u32,
}

/// What a repository's HEAD is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepoHead {
    /// On a branch.
    #[default]
    Branch,
    /// Detached at a commit.
    Detached,
    /// On a branch with no commits yet.
    Unborn,
}

/// A repository's last commit (HEAD's).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LastCommit {
    /// Its object id.
    pub oid: String,
    /// The first line of its message.
    pub summary: String,
    /// Its author's name.
    pub author: String,
    /// Its committer date, in milliseconds since the Unix epoch.
    pub time_ms: i64,
}

/// What a repository listed in a folder home holds now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderRepoSummary {
    /// The repository's path, as the scan listed it.
    pub path: String,
    /// What HEAD is.
    pub head: RepoHead,
    /// The branch (also an unborn one's); `None` when detached.
    pub branch: Option<String>,
    /// Commits ahead of the upstream; `None` without an upstream.
    pub ahead: Option<u32>,
    /// Commits behind the upstream; `None` without an upstream.
    pub behind: Option<u32>,
    /// Files with uncommitted changes (conflicted ones included).
    pub changed: u32,
    /// Files with conflicts.
    pub conflicted: u32,
    /// The working copy has uncommitted changes.
    pub dirty: bool,
    /// The unfinished operation (`merge`, `rebase`, `cherry-pick`, `revert`, `bisect`), if any.
    pub operation: Option<String>,
    /// The status listing was cut: there are at least `changed` changed files.
    pub truncated: bool,
    /// HEAD's commit; `None` without commits.
    pub last_commit: Option<LastCommit>,
}

/// The answer of a summary request: the summaries read and the paths that failed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderRepoSummaries {
    /// The summaries read.
    pub repos: Vec<FolderRepoSummary>,
    /// The paths that could not be read, with the reason (a user-facing sentence).
    pub failures: Vec<(String, String)>,
}

/// Where a row's summary stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SummaryState {
    /// Not asked for yet (a bare repository's is never asked for).
    #[default]
    Pending,
    /// Asked for.
    Loading,
    /// Read.
    Ready(FolderRepoSummary),
    /// Could not be read: the reason.
    Failed(String),
}

/// A group of a row's services line: a small square in the colour of its kind, then words.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LineGroup {
    /// The kind whose colour the square wears.
    pub tone: Tone,
    /// Its words: "2 services", or the names of the data stores or the external systems.
    pub text: String,
}

/// A row's second line: the services of the repository (ui-spec.md section 12).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServicesLine {
    /// The services, the data stores and the external systems, those found.
    pub groups: Vec<LineGroup>,
    /// Where the line comes from: "saved model" or "quick read".
    pub source: String,
    /// How the manifests differ from the saved model ("1 new, 1 gone since saved"), shown after
    /// the `Difference` icon in `warn`.
    pub drift: Option<String>,
    /// The line in words, the end of the row's accessible name.
    pub spoken: String,
}

/// Where a row's services line stands.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum ServicesState {
    /// Not asked for yet.
    #[default]
    Unknown,
    /// Asked for.
    Loading,
    /// The line.
    Ready(ServicesLine),
    /// Nothing was found: the row has no second line.
    Nothing,
}

/// The most names a group of the services line lists.
pub const LINE_NAMES: usize = 6;

/// A row of the list: a repository and its summary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderRepoRow {
    /// The repository.
    pub repo: FolderRepo,
    /// Its summary.
    pub summary: SummaryState,
    /// Its services line.
    pub services: ServicesState,
}

impl FolderRepoRow {
    /// A row of `repo` whose summary and services are not asked for yet.
    pub fn new(repo: FolderRepo) -> Self {
        Self {
            repo,
            summary: SummaryState::Pending,
            services: ServicesState::Unknown,
        }
    }

    /// The row's branch, once its summary is read.
    pub fn branch(&self) -> Option<&str> {
        match &self.summary {
            SummaryState::Ready(s) => s.branch.as_deref(),
            _ => None,
        }
    }

    /// The row is a bare repository (never read, never opened).
    pub fn is_bare(&self) -> bool {
        self.repo.kind == FolderRepoKind::Bare
    }
}

/// Where the scan of a folder stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ScanStatus {
    /// Not started yet.
    #[default]
    Idle,
    /// The home folder or a disk root: not scanned until the user asks.
    Ask,
    /// Running.
    Scanning {
        /// Folders read so far.
        directories: u32,
    },
    /// Finished.
    Done,
    /// Stopped by the user; the rows found so far are kept.
    Stopped,
    /// Failed: the reason.
    Failed(String),
}

/// The repositories of a folder tab's home (by folder path in
/// [`AppState::folder_repos`](crate::AppState::folder_repos)).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderRepos {
    /// The scan.
    pub status: ScanStatus,
    /// The repositories found, in the order of their relative paths ([`sort_rows`]).
    pub rows: Vec<FolderRepoRow>,
    /// Why the last scan stopped early, if it did.
    pub cut: Option<ScanCut>,
    /// The last scan left folders below its depth limit.
    pub depth_limited: bool,
    /// Folders the last scan could not read.
    pub unreadable: u32,
    /// How many times "Scan deeper" was pressed ([`scan_depth`], [`scan_directories`]).
    pub deeper: u8,
    /// The filter as typed.
    pub filter: String,
    /// The selected rows, by path. Only the [`selectable`] ones count ([`selected_paths`]): a
    /// row a tab shows now is left out until its tab closes.
    pub selected: BTreeSet<String>,
    /// The keyboard cursor (the list's active descendant), by path.
    pub cursor: Option<String>,
    /// The id of the latest scan (its progress events carry it).
    pub scan_id: u64,
    /// When the latest scan started, in milliseconds since the Unix epoch.
    pub scanned_at_ms: Option<i64>,
    /// When summaries were last asked for, in milliseconds since the Unix epoch.
    pub summaries_at_ms: Option<i64>,
}

impl FolderRepos {
    /// A folder's repositories before any scan: `ask` for the home folder or a disk root.
    pub fn new(ask: bool) -> Self {
        Self {
            status: if ask {
                ScanStatus::Ask
            } else {
                ScanStatus::Idle
            },
            ..Self::default()
        }
    }

    /// The row of `path`.
    pub fn row(&self, path: &str) -> Option<&FolderRepoRow> {
        self.rows.iter().find(|r| r.repo.path == path)
    }

    /// A scan is running.
    pub fn scanning(&self) -> bool {
        matches!(self.status, ScanStatus::Scanning { .. })
    }
}

/// The order of two relative paths: folder by folder, ignoring case first (`shop`, `shop/api`,
/// `shop/web`, `shop-x`, `Tools`), so a folder's repositories follow it.
pub fn path_order(a: &str, b: &str) -> Ordering {
    let mut left = a.trim_end_matches('/').split('/');
    let mut right = b.trim_end_matches('/').split('/');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(mine), Some(theirs)) => {
                let by = mine
                    .to_lowercase()
                    .cmp(&theirs.to_lowercase())
                    .then_with(|| mine.cmp(theirs));
                if by != Ordering::Equal {
                    return by;
                }
            }
        }
    }
}

/// Puts `rows` in the order of their relative paths ([`path_order`]).
pub fn sort_rows(rows: &mut [FolderRepoRow]) {
    rows.sort_by(|a, b| path_order(&a.repo.rel, &b.repo.rel));
}

/// A chip of a row: one word each, so none is ever cut short (the kind is said in full in the
/// chips' tooltip and the row's accessible name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowChip {
    /// A tab shows the repository: drawn first, filled in the accent with a check.
    Open,
    /// A linked worktree.
    Worktree,
    /// A submodule's checkout.
    Submodule,
    /// A bare repository.
    Bare,
    /// Reached through a symbolic link.
    Link,
}

impl RowChip {
    /// Every chip, `open` first.
    pub const ALL: [Self; 5] = [
        Self::Open,
        Self::Worktree,
        Self::Submodule,
        Self::Bare,
        Self::Link,
    ];

    /// What the chip says.
    pub fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Worktree => "worktree",
            Self::Submodule => "submodule",
            Self::Bare => "bare",
            Self::Link => "link",
        }
    }
}

/// The chips a repository has whether or not a tab shows it: its kind, then `link`. The view
/// sizes the chips' column for `open` and these, for every row listed.
pub fn kind_chips(repo: &FolderRepo) -> Vec<RowChip> {
    let mut chips = Vec::with_capacity(2);
    chips.extend(match repo.kind {
        FolderRepoKind::Repository => None,
        FolderRepoKind::LinkedWorktree { .. } => Some(RowChip::Worktree),
        FolderRepoKind::Submodule => Some(RowChip::Submodule),
        FolderRepoKind::Bare => Some(RowChip::Bare),
    });
    if repo.via_symlink {
        chips.push(RowChip::Link);
    }
    chips
}

/// The row's check box can be ticked: "Open selected" would open it. A bare repository cannot
/// be opened and one a tab shows (`open`) is open already.
pub fn selectable(row: &FolderRepoRow, open: bool) -> bool {
    !row.is_bare() && !open
}

/// Why the row's check box cannot be ticked (its accessible description); `None` when it can.
pub fn check_note(row: &FolderRepoRow, open: bool) -> Option<&'static str> {
    if row.is_bare() {
        Some(CHECK_BARE)
    } else if open {
        Some(CHECK_OPEN)
    } else {
        None
    }
}

/// The selected rows that count, in the list's order: the [`selectable`] ones, by the paths
/// tabs show (`open`).
pub fn selected_paths(r: &FolderRepos, open: &BTreeSet<String>) -> Vec<String> {
    r.rows
        .iter()
        .filter(|row| r.selected.contains(&row.repo.path))
        .filter(|row| selectable(row, open.contains(&row.repo.path)))
        .map(|row| row.repo.path.clone())
        .collect()
}

/// A move of the list's keyboard cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMove {
    /// Up.
    Up,
    /// Down.
    Down,
    /// Home: the first row.
    Home,
    /// End: the last row.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
}

/// The header line of the list (a live region).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "which of the header's controls show, one flag each"
)]
pub struct HeaderText {
    /// The text.
    pub text: String,
    /// An error: shown in the error colour, as an alert.
    pub alert: bool,
    /// A scan runs: the **Stop** link button shows.
    pub scanning: bool,
    /// **Scan deeper** shows.
    pub scan_deeper: bool,
    /// **Try again** shows.
    pub try_again: bool,
    /// Not scanned until asked: **Scan for repositories…** shows (the text is a card-width line).
    pub ask: bool,
}

/// A part of a row that has a tooltip ([`RowText::tooltip`]). Each tooltip belongs to its
/// part alone, so it never covers the next row's check box while the pointer is on this one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooltipOn {
    /// The last commit and its age: its full summary, author and date.
    LastCommit,
    /// The state: `could not be read` and the reason, or the whole state (an operation in
    /// progress, the changes, ahead and behind), which its column may cut short.
    State,
    /// The chips: what the kind's one-word chip says in full (`worktree of shop/api`), or why a
    /// bare repository has nothing to show.
    Kind,
}

/// What a row shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "how the branch and the state are drawn, one flag each"
)]
pub struct RowText {
    /// The parent folders, faint, with the trailing `/` (`shop/`); empty for a direct child.
    pub parent: String,
    /// The last segment, in semibold (`api`).
    pub name: String,
    /// The chips, in order: `open`, then the kind (`worktree`, `submodule`, `bare`) and `link`
    /// ([`kind_chips`]).
    pub chips: Vec<RowChip>,
    /// The branch, or `(detached a1b2c3d)` or `(no commits yet)`; empty until read.
    pub branch: String,
    /// The branch is drawn as a pill (on a branch); otherwise it is muted text.
    pub branch_pill: bool,
    /// Ahead and behind (`↑2 ↓1`), only with an upstream; empty otherwise.
    pub sync: String,
    /// The uncommitted changes (`3 changed`, `clean`), `reading…` or `could not be read`; the
    /// view draws a dot ([`STATE_DOT`]) before every one, so the words line up. Empty for a bare
    /// repository.
    pub state: String,
    /// `state` is drawn in the warning colour (changes or an operation in progress).
    pub state_warn: bool,
    /// `state` is drawn in the error colour (the summary failed).
    pub state_error: bool,
    /// `state` is drawn faint (the summary is being read: `reading…`).
    pub state_faint: bool,
    /// `state` is `clean`: its dot in the added colour, its word muted.
    pub state_clean: bool,
    /// The last commit's summary (`fix login`); empty without one.
    pub last: String,
    /// When the last commit was made (`2 days ago`, `3 years ago`); empty without one.
    pub age: String,
    /// The chips' tooltip ([`TooltipOn::Kind`]); empty for none.
    pub kind_tooltip: String,
    /// The state's tooltip ([`TooltipOn::State`]); empty for none.
    pub state_tooltip: String,
    /// The last commit's tooltip ([`TooltipOn::LastCommit`]); empty for none.
    pub last_tooltip: String,
}

impl RowText {
    /// The tooltip of a part of the row; empty for none.
    pub fn tooltip(&self, on: TooltipOn) -> &str {
        match on {
            TooltipOn::LastCommit => &self.last_tooltip,
            TooltipOn::State => &self.state_tooltip,
            TooltipOn::Kind => &self.kind_tooltip,
        }
    }
}

/// How many levels a scan searches after `deeper` presses of "Scan deeper".
pub fn scan_depth(deeper: u8) -> u32 {
    SCAN_DEPTH
        .saturating_add(SCAN_DEPTH_STEP.saturating_mul(u32::from(deeper)))
        .min(SCAN_DEPTH_MAX)
}

/// How many folders a scan reads at most after `deeper` presses of "Scan deeper".
pub fn scan_directories(deeper: u8) -> u32 {
    SCAN_DIRECTORIES_FACTOR
        .checked_pow(u32::from(deeper))
        .and_then(|f| SCAN_DIRECTORIES.checked_mul(f))
        .unwrap_or(SCAN_DIRECTORIES_MAX)
        .min(SCAN_DIRECTORIES_MAX)
}

/// `1 folder` or `12 folders`.
fn folders(n: u32) -> String {
    if n == 1 {
        "1 folder".to_owned()
    } else {
        format!("{} folders", fmt_thousands(u64::from(n)))
    }
}

/// `1 repository` or `12 repositories`.
fn repositories(n: usize) -> String {
    if n == 1 {
        "1 repository".to_owned()
    } else {
        format!(
            "{} repositories",
            fmt_thousands(u64::try_from(n).unwrap_or(u64::MAX))
        )
    }
}

/// The indices of the rows the filter lets through, in order. The filter matches the relative
/// path and the branch, ignoring case; an empty one lets every row through.
pub fn visible_rows(r: &FolderRepos) -> Vec<usize> {
    let query = r.filter.trim().to_lowercase();
    r.rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            query.is_empty()
                || row.repo.rel.to_lowercase().contains(&query)
                || row
                    .branch()
                    .is_some_and(|b| b.to_lowercase().contains(&query))
        })
        .map(|(i, _)| i)
        .collect()
}

/// The header line of the folder home's repositories; `folder` is the folder's path (it picks
/// the sentence shown before the home folder or a disk root is scanned).
pub fn header_text(r: &FolderRepos, folder: &str) -> HeaderText {
    let mut h = HeaderText::default();
    let n = r.rows.len();
    match &r.status {
        ScanStatus::Idle => {}
        ScanStatus::Ask => {
            let line = if is_filesystem_root(folder) {
                ASK_DISK
            } else {
                ASK_HOME
            };
            line.clone_into(&mut h.text);
            h.ask = true;
        }
        ScanStatus::Scanning { directories } => {
            h.text = if *directories == 0 {
                LOOKING.to_owned()
            } else {
                format!("{LOOKING} {} read", folders(*directories))
            };
            h.scanning = true;
        }
        ScanStatus::Failed(reason) => {
            h.text = format!("Could not look for repositories: {reason}");
            h.alert = true;
            h.try_again = true;
        }
        ScanStatus::Done | ScanStatus::Stopped => {
            let found = if n == 0 {
                "No repositories found".to_owned()
            } else {
                format!(
                    "{} found",
                    fmt_thousands(u64::try_from(n).unwrap_or(u64::MAX))
                )
            };
            let deeper = r.deeper.saturating_add(1);
            let mut parts = vec![found];
            if r.status == ScanStatus::Stopped {
                parts.push("scan stopped".to_owned());
            } else if r.cut == Some(ScanCut::Repos) {
                parts.push(format!(
                    "the list stops at {}",
                    fmt_thousands(u64::try_from(n).unwrap_or(u64::MAX))
                ));
            } else if r.cut == Some(ScanCut::Directories) {
                parts.push(format!(
                    "scan stopped after {}",
                    folders(scan_directories(r.deeper))
                ));
                h.scan_deeper = scan_directories(deeper) > scan_directories(r.deeper);
            } else if r.depth_limited {
                parts.push(format!("searched {} levels", scan_depth(r.deeper)));
                h.scan_deeper = scan_depth(deeper) > scan_depth(r.deeper);
            } else if n == 0 {
                parts = vec![NONE_FOUND.to_owned()];
            }
            if r.unreadable > 0 {
                parts.push(format!("{} could not be read", folders(r.unreadable)));
            }
            h.text = parts.join(" · ");
        }
    }
    h
}

/// `cherryPick` as words: `cherry-pick`.
fn operation_words(op: &str) -> String {
    match op {
        "cherryPick" | "cherry_pick" | "CherryPick" => "cherry-pick".to_owned(),
        other => other.to_lowercase(),
    }
}

/// The first seven digits of an object id.
fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// The kind in full, as its tooltip and the row's accessible name say it (`worktree of
/// shop/api`, `submodule checkout`); its chip is one word ([`RowChip`]).
fn kind_words(kind: &FolderRepoKind) -> Option<String> {
    match kind {
        FolderRepoKind::Repository => None,
        FolderRepoKind::LinkedWorktree { main: Some(main) } => Some(format!("worktree of {main}")),
        FolderRepoKind::LinkedWorktree { main: None } => Some("linked worktree".to_owned()),
        FolderRepoKind::Submodule => Some("submodule checkout".to_owned()),
        FolderRepoKind::Bare => Some("bare repository".to_owned()),
    }
}

/// What a row shows; `open` when a tab shows its repository, `now_ms` for the relative date.
pub fn row_text(row: &FolderRepoRow, open: bool, now_ms: i64) -> RowText {
    let rel = row.repo.rel.trim_end_matches('/');
    let (parent, name) = match rel.rsplit_once('/') {
        Some((parent, name)) => (format!("{parent}/"), name.to_owned()),
        None => (String::new(), rel.to_owned()),
    };
    let mut t = RowText {
        parent,
        name,
        ..RowText::default()
    };
    // `open` first, so the open chips line up; the kind's chip is one word and its tooltip says
    // it in full (it gives way only on a row with three chips).
    if open {
        t.chips.push(RowChip::Open);
    }
    t.chips.extend(kind_chips(&row.repo));
    if let Some(spoken) = kind_words(&row.repo.kind) {
        let mut said = vec![spoken];
        if row.repo.via_symlink {
            said.push(VIA_LINK.to_owned());
        }
        if open {
            said.push(OPEN_IN_A_TAB.to_owned());
        }
        t.kind_tooltip = said.join("\n");
    }
    if row.is_bare() {
        BARE_NO_WORKING_FOLDER.clone_into(&mut t.kind_tooltip);
        return t;
    }
    let s = match &row.summary {
        SummaryState::Pending | SummaryState::Loading => {
            READING.clone_into(&mut t.state);
            t.state_faint = true;
            return t;
        }
        SummaryState::Failed(reason) => {
            COULD_NOT_BE_READ.clone_into(&mut t.state);
            t.state_error = true;
            reason.clone_into(&mut t.state_tooltip);
            return t;
        }
        SummaryState::Ready(s) => s,
    };
    match s.head {
        RepoHead::Branch => {
            t.branch = s.branch.clone().unwrap_or_default();
            t.branch_pill = !t.branch.is_empty();
        }
        RepoHead::Detached => {
            t.branch = match &s.last_commit {
                Some(c) => format!("(detached {})", short(&c.oid)),
                None => "(detached)".to_owned(),
            };
        }
        RepoHead::Unborn => "(no commits yet)".clone_into(&mut t.branch),
    }
    if s.ahead.is_some() || s.behind.is_some() {
        let mut sync = Vec::new();
        if let Some(a) = s.ahead.filter(|a| *a > 0) {
            sync.push(format!("↑{a}"));
        }
        if let Some(b) = s.behind.filter(|b| *b > 0) {
            sync.push(format!("↓{b}"));
        }
        t.sync = sync.join(" ");
    }
    let changes = (s.changed > 0 || s.truncated).then(|| {
        format!(
            "{}{} changed",
            fmt_thousands(u64::from(s.changed)),
            if s.truncated { "+" } else { "" }
        )
    });
    let op = s
        .operation
        .as_deref()
        .map(|o| format!("{} in progress", operation_words(o)));
    t.state = match (op, changes) {
        (Some(o), Some(c)) => format!("{o} · {c}"),
        (Some(o), None) => o,
        (None, Some(c)) => c,
        (None, None) => CLEAN.to_owned(),
    };
    t.state_warn = t.state != CLEAN;
    t.state_clean = !t.state_warn;
    // The state's column may cut it short: anything but `clean` is said in full, with ahead and
    // behind in words.
    if t.state_warn {
        let mut said = vec![t.state.clone()];
        said.extend(sync_words(s));
        t.state_tooltip = said.join("\n");
    }
    if let Some(c) = &s.last_commit {
        t.last.clone_from(&c.summary);
        t.age = relative_date(c.time_ms, now_ms);
        t.last_tooltip = format!("{}\n{} · {}", c.summary, c.author, format_date(c.time_ms));
    }
    t
}

/// The names of a group, cut at [`LINE_NAMES`] with "and 3 more" when its count holds more.
fn names_of(names: &[String], total: u32) -> Vec<String> {
    let mut out: Vec<String> = names.iter().take(LINE_NAMES).cloned().collect();
    let shown = u32::try_from(out.len()).unwrap_or(u32::MAX);
    if total > shown && !out.is_empty() {
        out.push(format!("{} more", total - shown));
    }
    out
}

/// The visible words of a list of names: "PostgreSQL, Redis", "A, B, C, D, E, F and 3 more".
fn shown_names(names: &[String]) -> String {
    match names.split_last() {
        Some((last, rest)) if last.ends_with(" more") && !rest.is_empty() => {
            format!("{} and {last}", rest.join(", "))
        }
        _ => names.join(", "),
    }
}

/// The services line of a repository's summary (ui-spec.md section 12): "2 services" (the
/// services' colour), the data stores by name (the database's colour, or the cache's when every
/// data store is a cache: the core judges that, never the names), the external systems by name
/// (the external colour), each list cut at six names with "and 3 more"; where it comes from
/// ("saved model", "quick read"); how the manifests differ from the saved model ("1 new, 1 gone
/// since saved"); and the same in words for the row's accessible name. `None` when nothing was
/// found.
pub fn services_line(s: &ArchRootSummary) -> Option<ServicesLine> {
    let source = match s.source {
        ArchSource::Saved => "saved model",
        ArchSource::Quick => "quick read",
        ArchSource::Nothing => return None,
    };
    let mut groups = Vec::new();
    let mut spoken = Vec::new();
    let services = s.counts.services;
    if services > 0 {
        let text = count(u64::from(services), "service", "services");
        spoken.push(text.clone());
        groups.push(LineGroup {
            tone: Tone::Service,
            text,
        });
    }
    let stores = names_of(&s.data_stores, s.counts.data_stores);
    if !stores.is_empty() {
        let word = if s.counts.data_stores == 1 {
            "data store"
        } else {
            "data stores"
        };
        spoken.push(format!("{word} {}", and_list(&stores)));
        groups.push(LineGroup {
            tone: if s.caches_only {
                Tone::Cache
            } else {
                Tone::Database
            },
            text: shown_names(&stores),
        });
    }
    let externals = names_of(&s.externals, s.counts.external_systems);
    if !externals.is_empty() {
        let word = if s.counts.external_systems == 1 {
            "external system"
        } else {
            "external systems"
        };
        spoken.push(format!("{word} {}", and_list(&externals)));
        groups.push(LineGroup {
            tone: Tone::External,
            text: shown_names(&externals),
        });
    }
    if groups.is_empty() {
        return None;
    }
    spoken.push(match s.source {
        ArchSource::Saved => "from the saved model".to_owned(),
        _ => "from a quick read".to_owned(),
    });
    let drift = s
        .drift
        .filter(|d| s.source == ArchSource::Saved && (d.added > 0 || d.removed > 0));
    let drift_text = drift.map(|d| {
        let mut parts = Vec::new();
        if d.added > 0 {
            parts.push(format!("{} new", d.added));
        }
        if d.removed > 0 {
            parts.push(format!("{} gone", d.removed));
        }
        (parts.join(", "), parts.join(" and "))
    });
    if let Some((_, words)) = &drift_text {
        spoken.push(format!("{words} since it was saved"));
    }
    Some(ServicesLine {
        groups,
        source: source.to_owned(),
        drift: drift_text.map(|(text, _)| format!("{text} since saved")),
        spoken: spoken.join(", "),
    })
}

/// A row's accessible name: `shop/api, branch main, 3 changed files, last commit fix login,
/// 2 days ago`, then its kind, `reached through a link`, `open in a tab` and `selected` when
/// they apply, and last its services line in words (`2 services, data stores PostgreSQL and
/// Redis, …, from the saved model`) when there is one.
pub fn row_aria(row: &FolderRepoRow, open: bool, selected: bool, now_ms: i64) -> String {
    let mut parts = vec![row.repo.rel.clone()];
    if !row.is_bare() {
        match &row.summary {
            SummaryState::Pending | SummaryState::Loading => parts.push("reading".to_owned()),
            SummaryState::Failed(reason) => parts.push(format!("could not be read: {reason}")),
            SummaryState::Ready(s) => parts.extend(summary_aria(s, now_ms)),
        }
    }
    parts.extend(kind_words(&row.repo.kind));
    if row.repo.via_symlink {
        parts.push(VIA_LINK.to_owned());
    }
    if open {
        parts.push(OPEN_IN_A_TAB.to_owned());
    }
    if selected {
        parts.push("selected".to_owned());
    }
    if let ServicesState::Ready(line) = &row.services {
        parts.push(line.spoken.clone());
    }
    parts.join(", ")
}

/// Ahead and behind in words (`2 ahead, 1 behind`); `None` without either.
fn sync_words(s: &FolderRepoSummary) -> Option<String> {
    let mut words = Vec::new();
    if let Some(a) = s.ahead.filter(|a| *a > 0) {
        words.push(format!("{} ahead", fmt_thousands(u64::from(a))));
    }
    if let Some(b) = s.behind.filter(|b| *b > 0) {
        words.push(format!("{} behind", fmt_thousands(u64::from(b))));
    }
    (!words.is_empty()).then(|| words.join(", "))
}

/// The spoken parts of a read summary.
fn summary_aria(s: &FolderRepoSummary, now_ms: i64) -> Vec<String> {
    let mut parts = Vec::new();
    parts.push(match s.head {
        RepoHead::Branch => format!("branch {}", s.branch.as_deref().unwrap_or("")),
        RepoHead::Detached => match &s.last_commit {
            Some(c) => format!("detached at {}", short(&c.oid)),
            None => "detached".to_owned(),
        },
        RepoHead::Unborn => "no commits yet".to_owned(),
    });
    parts.extend(sync_words(s));
    if let Some(op) = &s.operation {
        parts.push(format!("{} in progress", operation_words(op)));
    }
    parts.push(match (s.changed, s.truncated) {
        (n, true) => format!("{} or more changed files", fmt_thousands(u64::from(n))),
        (0, false) => CLEAN.to_owned(),
        (1, false) => "1 changed file".to_owned(),
        (n, false) => format!("{} changed files", fmt_thousands(u64::from(n))),
    });
    if let Some(c) = &s.last_commit {
        parts.push(format!(
            "last commit {}, {}",
            c.summary,
            relative_date(c.time_ms, now_ms)
        ));
    }
    parts
}

/// The list's accessible name: `Repositories in sketches` for `/home/alex/art/sketches`.
pub fn list_name(folder: &str) -> String {
    format!("Repositories in {}", folder_name(folder))
}

/// The header's open button: its label and its accessible name. With a selection it opens the
/// selected rows that can be ticked (`Open selected (3)`, [`selected_paths`]), otherwise every
/// visible row that can be opened (`Open all`); `open` are the paths tabs show.
pub fn open_button(r: &FolderRepos, open: &BTreeSet<String>) -> (String, String) {
    let selected = selected_paths(r, open).len();
    if selected > 0 {
        let name = if selected == 1 {
            "Open 1 selected repository".to_owned()
        } else {
            format!("Open {selected} selected repositories")
        };
        return (format!("Open selected ({selected})"), name);
    }
    let all = visible_rows(r)
        .into_iter()
        .filter(|i| r.rows.get(*i).is_some_and(|row| !row.is_bare()))
        .count();
    let name = if all == 1 {
        "Open 1 repository".to_owned()
    } else {
        format!("Open all {}", repositories(all))
    };
    ("Open all".to_owned(), name)
}

/// What the status bar of a folder tab adds after "● Not a git repository" (`12
/// repositories`), once some are found.
pub fn status_bar_suffix(r: &FolderRepos) -> Option<String> {
    let n = r.rows.len();
    let listed = matches!(
        r.status,
        ScanStatus::Done | ScanStatus::Stopped | ScanStatus::Scanning { .. }
    );
    (listed && n > 0).then(|| repositories(n))
}

/// Where the keyboard cursor goes after `mv` over the visible rows, `page` rows to a page;
/// `None` when no row is visible. A cursor on no visible row starts at the first row (the last
/// for End).
pub fn moved_cursor(r: &FolderRepos, mv: ListMove, page: usize) -> Option<String> {
    let visible = visible_rows(r);
    let paths: Vec<&str> = visible
        .iter()
        .filter_map(|i| r.rows.get(*i))
        .map(|row| row.repo.path.as_str())
        .collect();
    let last = paths.len().checked_sub(1)?;
    let page = page.max(1);
    let current = r
        .cursor
        .as_deref()
        .and_then(|c| paths.iter().position(|p| *p == c));
    let next = match (current, mv) {
        (_, ListMove::End) => last,
        (_, ListMove::Home) | (None, _) => 0,
        (Some(i), ListMove::Up) => i.saturating_sub(1),
        (Some(i), ListMove::Down) => (i + 1).min(last),
        (Some(i), ListMove::PageUp) => i.saturating_sub(page),
        (Some(i), ListMove::PageDown) => i.saturating_add(page).min(last),
    };
    paths.get(next).map(|p| (*p).to_owned())
}

/// `a`, `a and b`, `a, b and c`, `a, b, c and 2 more`.
fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] if names.len() <= 3 => format!("{} and {last}", init.join(", ")),
        _ => {
            let shown = names.get(..3).unwrap_or(names).join(", ");
            format!("{shown} and {} more", names.len() - 3)
        }
    }
}

/// The toast that ends opening many repositories: its message and its fix line. `opened`
/// repositories were opened; `failures` are the folders left out with why (`(name, reason)`);
/// `limited` more were left out because the window holds at most `tabs_max` tabs.
pub fn bulk_open_notice(
    opened: usize,
    failures: &[(String, String)],
    limited: usize,
    tabs_max: usize,
) -> (String, Option<String>) {
    let mut msg = if opened == 0 {
        "No repositories were opened".to_owned()
    } else {
        format!("Opened {}", repositories(opened))
    };
    let left = failures.len() + limited;
    if left > 0 && opened > 0 {
        msg = format!("{msg}, {left} left out");
    }
    let mut fix = Vec::new();
    if !failures.is_empty() {
        let names: Vec<String> = failures
            .iter()
            .map(|(name, why)| format!("{name} ({why})"))
            .collect();
        fix.push(format!("Not opened: {}.", join_names(&names)));
    }
    if limited > 0 {
        fix.push(format!(
            "{limited} more would go past the limit of {tabs_max} tabs."
        ));
    }
    (msg, (!fix.is_empty()).then(|| fix.join(" ")))
}

/// Why a folder of "Open all" was not opened, as the closing toast says it: a folder that is
/// no longer a repository, one that has a tab already, or the open's error.
pub fn bulk_open_reason(code: &str, message: &str) -> String {
    match code {
        "NotARepository" => "not a git repository any more".to_owned(),
        "NotFound" | "NotADirectory" => "folder not found".to_owned(),
        _ => message.to_owned(),
    }
}

/// The reason of [`bulk_open_notice`] for a repository that turned out to have a tab already.
pub const OPEN_ALREADY: &str = "open in a tab already";

#[cfg(test)]
mod tests;
