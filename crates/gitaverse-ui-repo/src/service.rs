//! The window's side of the core: calls the headless core and returns view models. Port of
//! `apps/desktop/electron/repo/service.ts` (`RepoService` and its helpers).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_lite::future::zip;
use gitaverse_api::methods::{
    AppstateGet, AppstateSet, CommitDetails, CommitsSearch, DiffFile, DiffSummary, RefsList,
    ReposCheck, ReposClose, ReposList, ReposOpen, StatusGet,
};
use gitaverse_api::{
    ApiCallOptions, ApiClient, AppstateGetParams, AppstateGetResult, AppstateSetParams,
    CommitDetailsParams, CommitQueryParam, CommitSummaryDto, CommitsSearchParams,
    DiffFileOptionsParam, DiffFileParams, DiffOptionsParam, DiffSpecParam, DiffSummaryParams,
    ErrorDto, FileDiffDto, FileDiffSummaryDto, JsonValue, MessageDto, NoParams, RecentsOp,
    RefsParam, RepoIdParams, ReposOpenParams,
};
use gitaverse_api_local::methods::{
    BranchCheckout, BranchCreate, BranchDelete, CommitCreate, HistoryReset, HistoryRevert,
    StagingDiscard, StagingStage, StagingStageHunks, StagingUnstage, StagingUnstageHunks,
    StashApply, StashDrop, StashPop, StashPush, TagCreate, UndoEntries, UndoRedo, UndoUndo,
    WorktreeLock, WorktreePrune, WorktreeUnlock,
};
use gitaverse_api_local::{
    BranchCheckoutParams, BranchCreateParams, BranchDeleteParams, CommitCreateParams,
    DiscardTargetParam, HistoryResetParams, HistoryRevertParams, SelectedHunkParam, SelectionParam,
    StagingDiscardParams, StagingStageHunksParams, StagingStageParams, StagingUnstageHunksParams,
    StagingUnstageParams, StashApplyParams, StashDropParams, StashPopParams, StashPushParams,
    TagCreateParams, WorktreeLockParams, WorktreePruneParams, WorktreeRemoveParams,
    WorktreeUnlockParams,
};
use gitaverse_api_productivity::methods::{FilesRead, FilesVersion, SettingsGet, SettingsSet};
use gitaverse_api_productivity::{
    FilesReadParams, FilesVersionParams, SettingsGetParams, SettingsSetParams,
};
use gitaverse_api_remote::methods::{CredentialRespond, FetchRun, PullRun, PushRun};
use gitaverse_api_remote::{
    CredentialAnswerParam, CredentialRespondParams, FetchRunParams, NamesOrAll, PullRunParams,
    PushRunParams, SetUpstreamParam, UpstreamTarget,
};
use gitaverse_api_rewrite::methods::{
    CherryPickRun, MergeRun, OperationAbort, OperationContinue, OperationSkip, RebaseRun,
};
use gitaverse_api_rewrite::{
    CherryPickRunParams, MergeRunParams, RebaseRangeDto, RebaseRunParams, SequencerParams,
};
use gitaverse_application::{
    CheckoutPolicy as CorePolicy, CredentialRemember, EntryStatus, LocalPathList, LocalResetMode,
    PullMode, PushForce,
};
use gitaverse_domain::{
    CHANGE_AREAS, DiffLineKind, Generations, HeadKind, SignatureState, StatusCode,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, LinkedToken, Lru};
use gitaverse_ui_model::{
    Author, BridgeError, BridgeResult, CheckoutPolicy, Churn, CommitDetail, CredentialAnswer,
    DiffLine, DiffTarget, FileArea, FileChange, FileDiff, FileStat, FileStatus, Hunk,
    HunkSelection, JournalEntry, LineKind, OpOutcome, PathSet, PullStrategy, RecentRepository,
    Remember, RepoGenerations, RepoOp, RepoSnapshot, ResetMode, StatusSnapshot,
};

use crate::layout::{
    LayoutInput, author_key, base_name, build_snapshot, conflicted_paths, make_author,
    operation_of, wip_files,
};

/// The core's change counters as the window compares them (in `CHANGE_AREAS` order).
pub fn repo_generations(g: &Generations) -> RepoGenerations {
    RepoGenerations(CHANGE_AREAS.map(|a| g.get(a)))
}

mod analysis;
mod architecture;
mod architecture_flows;
mod folder_repos;
pub(crate) use folder_repos::to_repo as folder_repo;
mod history;
mod init;
mod profile;
mod session;
mod ssh_keys;
mod whats_new;
mod worktrees;

pub use self::analysis::{
    ANALYSIS_ALWAYS_CONFIRM, ANALYSIS_CONFIRM_ABOVE_USD, ANALYSIS_EFFORT, ANALYSIS_ENABLED,
    ANALYSIS_MODEL, analysis_error, analysis_of, effort_of, key_status_of, phase_of, plan_of,
};
pub use self::architecture::phase_of as arch_phase_of;
pub use self::architecture_flows::{cached_flows_of, flows_of, flows_plan_of};
pub use self::session::{
    geometry_of, imagination_state_of, imagination_view_of, open_tabs_of, peek_session_window,
    session_layout_of, session_tabs_of, window_geometry_of, window_layout_of, writes_for,
};
pub use self::whats_new::{seen_notes_of, whats_new_seen_of};
pub use self::worktrees::free_folder;
pub(crate) use self::worktrees::moved_to;

/// The setting of "Show merged work" (`gitaverse-app-settings`).
pub const SHOW_MERGED_WORK: &str = "ui.showMergedWork";
/// The setting of the composition bar's layers (`gitaverse-app-settings`).
pub const DIFF_LAYERS: &str = "ui.diffLayers";
/// The setting of "Tests under code" in the changed-files tree (`gitaverse-app-settings`).
pub const DIFF_TESTS_NESTED: &str = "ui.diffTestsNested";
/// The setting of Imagination's pen pressure curve, puck and brush presets
/// (`gitaverse-app-settings`).
pub const IMAGINATION_SETTINGS: &str = "ui.imagination";
/// Untracked files counted per call of [`RepoService::wip_stats`]; the rest are reported as not
/// counted.
pub const MAX_UNTRACKED_COUNTED: usize = 500;
/// Line counts of untracked files kept between calls, by repository, path, modification time
/// and size.
pub const UNTRACKED_CACHE_ENTRIES: usize = 4096;

/// Commits loaded when a repository opens; "Load older" adds more (TS `DEFAULT_LIMIT`).
pub const DEFAULT_LIMIT: usize = 600;
/// Page size of `commits.search` (its maximum).
const PAGE: usize = 1000;
/// `diff.summary` calls in flight while loading churn (four `zip`ped workers in `churn`).
pub const CHURN_CONCURRENCY: usize = 4;
/// Largest untracked file shown as an all-added diff (TS `MAX_UNTRACKED_BYTES`).
pub const MAX_UNTRACKED_BYTES: u64 = 512 * 1024;

/// Hunk bytes of a file diff kept unless the whole diff is asked for: the core keeps the
/// complete hunks before the cut and reports `truncated` (the view then offers "Show full
/// diff"). A 4 MiB patch is about 100 000 lines, far more than anyone reads, and bounds what a
/// rewritten lockfile or generated file costs to show (ADR-0006, decision 6 notes).
pub const MAX_DIFF_BYTES: u64 = 4 * 1024 * 1024;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// TS `renderMessage` of `@gitaverse/host-node`: one home in `gitaverse-api`, shared with the
/// CLI (re-exported here for the desktop app).
pub use gitaverse_api::render_message;

/// A core error as the window shows it (TS `fail`).
pub fn bridge_error(e: &ErrorDto) -> BridgeError {
    BridgeError {
        code: e.code.as_str().to_owned(),
        message: render_message(&e.message),
    }
}

fn file_status(s: gitaverse_domain::DiffStatus) -> FileStatus {
    use gitaverse_domain::DiffStatus;
    match s {
        DiffStatus::Added => FileStatus::Added,
        DiffStatus::Deleted => FileStatus::Deleted,
        DiffStatus::Renamed => FileStatus::Renamed,
        // A file with conflicts has the letter `C` here too, as in the status (`layout::badge`).
        DiffStatus::Copied | DiffStatus::Unmerged => FileStatus::Copied,
        _ => FileStatus::Modified,
    }
}

/// The hunks of a core file diff as the view model draws them (TS `toHunks`).
pub fn to_hunks(d: &FileDiffDto) -> Vec<Hunk> {
    d.hunks
        .iter()
        .map(|h| {
            let hd = &h.header;
            let head = format!(
                "@@ -{},{} +{},{} @@",
                hd.old_start, hd.old_lines, hd.new_start, hd.new_lines
            );
            let lines = h
                .lines
                .iter()
                .map(|l| DiffLine {
                    kind: match l.kind {
                        DiffLineKind::Add => LineKind::Add,
                        DiffLineKind::Del => LineKind::Del,
                        DiffLineKind::Context => LineKind::Context,
                    },
                    old: l.old_no,
                    new: l.new_no,
                    text: l.text.clone(),
                })
                .collect();
            Hunk {
                h: match hd.section.as_deref() {
                    Some(section) if !section.is_empty() => format!("{head} {section}"),
                    _ => head,
                },
                lines,
            }
        })
        .collect()
}

/// A changed file of a core diff with its line counts, rename source and binary flag, as the
/// changed-files tree shows it. A file without counts that is not binary is not counted.
pub fn file_stat(f: &FileDiffSummaryDto) -> FileStat {
    FileStat {
        path: Arc::from(f.path.as_str()),
        orig_path: f.orig_path.as_deref().map(Arc::from),
        similarity: f
            .similarity
            .map(|s| u8::try_from(s.min(100)).unwrap_or(100)),
        status: file_status(f.status),
        add: f.additions.unwrap_or(0),
        del: f.deletions.unwrap_or(0),
        binary: f.binary,
        uncounted: !f.binary && f.additions.is_none() && f.deletions.is_none(),
        untracked: false,
    }
}

/// The files of a working-copy diff as the list of `area` shows them. Git names a file with
/// conflicts on both sides, and twice among the unstaged ones: as unmerged, without lines, and
/// with its lines against "ours". It is one unstaged file with the letter `C`; none of it is
/// staged.
fn wip_file_stats(files: &[FileDiffSummaryDto], area: FileArea) -> Vec<FileStat> {
    let unmerged = |f: &FileDiffSummaryDto| f.status == gitaverse_domain::DiffStatus::Unmerged;
    // The place of each file with conflicts in `out`, once it has one.
    let mut conflicted: HashMap<&str, Option<usize>> = files
        .iter()
        .filter(|f| unmerged(f))
        .map(|f| (f.path.as_str(), None))
        .collect();
    let mut out: Vec<FileStat> = Vec::with_capacity(files.len());
    for f in files {
        let Some(place) = conflicted.get_mut(f.path.as_str()) else {
            out.push(file_stat(f));
            continue;
        };
        if area == FileArea::Staged {
            continue;
        }
        let stat = FileStat {
            status: FileStatus::Copied,
            ..file_stat(f)
        };
        match place.and_then(|ix| out.get_mut(ix)) {
            Some(first) if !unmerged(f) => *first = stat,
            Some(_) => {}
            None => {
                *place = Some(out.len());
                out.push(stat);
            }
        }
    }
    out
}

/// The lines of a text file, as [`added_file_hunk`] counts them (a final newline ends the last
/// line, CRLF counts once).
pub fn line_count(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let breaks = text.matches('\n').count();
    let n = if text.ends_with('\n') {
        breaks
    } else {
        breaks + 1
    };
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The counted line total of an untracked file and the version it was counted at.
#[derive(Debug, Clone)]
struct CountedFile {
    mtime_ms: f64,
    size: u64,
    stat: FileStat,
}

/// The layers of a `ui.diffLayers` value (`[{name, patterns}]`); entries of another shape are
/// skipped (the settings already validated it).
pub fn layers_of(value: &JsonValue) -> Vec<(String, Vec<String>)> {
    let JsonValue::Array(items) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_owned();
            let JsonValue::Array(list) = item.get("patterns")? else {
                return None;
            };
            let patterns = list
                .iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect();
            Some((name, patterns))
        })
        .collect()
}

/// A text file as one all-added hunk: untracked files have no git diff (TS `addedFileHunk`).
pub fn added_file_hunk(text: &str) -> Vec<Hunk> {
    let normalized = text.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    if lines.is_empty() {
        return Vec::new();
    }
    vec![Hunk {
        h: format!("@@ -0,0 +1,{} @@", lines.len()),
        lines: lines
            .iter()
            .zip(1_u32..)
            .map(|(t, n)| DiffLine {
                kind: LineKind::Add,
                old: None,
                new: Some(n),
                text: (*t).to_owned(),
            })
            .collect(),
    }]
}

/// Whether `line` reads as a trailer (`/^[A-Za-z][A-Za-z0-9-]*:\s+\S/`).
fn is_trailer(line: &str) -> bool {
    let mut chars = line.char_indices();
    if !chars.next().is_some_and(|(_, c)| c.is_ascii_alphabetic()) {
        return false;
    }
    let Some(colon) = line.find(':') else {
        return false;
    };
    if !line[..colon]
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return false;
    }
    let after = &line[colon + 1..];
    let value = after.trim_start();
    value.len() < after.len() && value.chars().next().is_some_and(|c| !c.is_whitespace())
}

/// Splits on blank lines (TS `split(/\n\s*\n/)`): a newline, any whitespace, a newline.
fn paragraphs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            // The whitespace run after this newline; it separates paragraphs when it holds
            // another newline (backtrack to the last newline in the run, as the regex does).
            let run_end = text[i + 1..]
                .char_indices()
                .find(|(_, c)| !c.is_whitespace())
                .map_or(text.len(), |(k, _)| i + 1 + k);
            if let Some(last_nl) = text[i + 1..run_end].rfind('\n') {
                out.push(&text[start..i]);
                start = i + 1 + last_nl + 1;
                i = start;
                continue;
            }
        }
        i += 1;
    }
    out.push(&text[start..]);
    out
}

/// The message body without its trailer block (`Co-authored-by:`, `Signed-off-by:`, ...): the
/// details panel shows co-authors as avatars, so the raw lines would only repeat them (TS
/// `bodyWithoutTrailers`).
pub fn body_without_trailers(body: &str) -> String {
    let paragraphs = paragraphs(body.trim());
    let last = paragraphs.last().copied().unwrap_or("");
    let lines: Vec<&str> = last.split('\n').filter(|l| !l.trim().is_empty()).collect();
    let trailers = !lines.is_empty() && lines.iter().all(|l| is_trailer(l));
    let kept = if trailers {
        &paragraphs[..paragraphs.len() - 1]
    } else {
        &paragraphs[..]
    };
    kept.join("\n\n").trim().to_owned()
}

fn churn_of(files: &[FileDiffSummaryDto]) -> Churn {
    Churn {
        add: files
            .iter()
            .map(|f| u64::from(f.additions.unwrap_or(0)))
            .sum(),
        del: files
            .iter()
            .map(|f| u64::from(f.deletions.unwrap_or(0)))
            .sum(),
        files: files.len() as u64,
    }
}

/// A warning's message, whichever group's DTO carries it.
trait WarningText {
    fn rendered(&self) -> String;
}

impl WarningText for MessageDto {
    fn rendered(&self) -> String {
        render_message(self)
    }
}

impl WarningText for gitaverse_api_remote::WarningMessageDto {
    fn rendered(&self) -> String {
        render_message(&MessageDto {
            key: self.key.clone(),
            fallback: self.fallback.clone(),
            params: self.params.clone(),
        })
    }
}

fn warnings<'a, W: WarningText + 'a>(messages: impl Iterator<Item = &'a W>) -> Vec<String> {
    messages.map(WarningText::rendered).collect()
}

fn ok_note(path: &str, binary: bool, note: &str) -> FileDiff {
    FileDiff {
        path: path.to_owned(),
        hunks: Vec::new(),
        binary,
        note: Some(note.to_owned()),
        truncated: false,
    }
}

/// Options of one core call: the caller's, linked to the repository session's token, so closing
/// the repository cancels its work (rust-coding-standards.md §15.4).
struct Scoped {
    opts: ApiCallOptions,
    _link: Option<LinkedToken>,
}

#[derive(Default)]
struct Sessions {
    /// Commits to load per repository (grows with "Load older").
    limits: HashMap<String, usize>,
    /// The repository roots.
    paths: HashMap<String, String>,
    /// Cancelled when the repository closes.
    tokens: HashMap<String, CancellationToken>,
}

/// The repository backend of the window over the core's in-process client (TS `RepoService`).
///
/// Every method takes the caller's [`CallOptions`] last; the core sees its token linked to the
/// repository's, so [`close`](Self::close) cancels the repository's calls in flight. Failures
/// are [`BridgeError`]s with the core's code and rendered message.
pub struct RepoService {
    client: ApiClient,
    sessions: Mutex<Sessions>,
    /// Commits loaded when a repository opens ([`DEFAULT_LIMIT`] unless
    /// [`with_initial_limit`](Self::with_initial_limit) changed it).
    initial_limit: usize,
    /// "Show merged work", once read from the settings or set.
    show_merged: Mutex<Option<bool>>,
    /// Line counts of untracked files, by repository and path, with the version counted.
    untracked_counts: Mutex<Option<Lru<(String, String), CountedFile>>>,
    /// Untracked files read to count their lines (for tests: unchanged files are not read
    /// again).
    untracked_reads: AtomicUsize,
    /// The target of each recent analysis plan (a run's result is tagged with it).
    plan_targets: Mutex<analysis::PlanTargets>,
}

impl std::fmt::Debug for RepoService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepoService").finish_non_exhaustive()
    }
}

impl RepoService {
    /// A service over a client of the core (TS `new RepoService(core.client)`).
    pub fn new(client: ApiClient) -> Self {
        Self {
            client,
            sessions: Mutex::default(),
            initial_limit: DEFAULT_LIMIT,
            show_merged: Mutex::new(None),
            untracked_counts: Mutex::new(Lru::new(UNTRACKED_CACHE_ENTRIES).ok()),
            untracked_reads: AtomicUsize::new(0),
            plan_targets: Mutex::default(),
        }
    }

    /// How many untracked files were read to count their lines.
    pub fn untracked_reads(&self) -> usize {
        self.untracked_reads.load(Ordering::Relaxed)
    }

    /// The service loading `limit` commits (at least one) when a repository opens instead of
    /// [`DEFAULT_LIMIT`]: the whole-history scenarios of `cargo xtask measure-memory` set it
    /// through `GITAVERSE_MEMORY_HISTORY_LIMIT`.
    #[must_use]
    pub fn with_initial_limit(mut self, limit: usize) -> Self {
        self.initial_limit = limit.max(1);
        self
    }

    /// The core's client.
    pub fn client(&self) -> &ApiClient {
        &self.client
    }

    fn scoped(&self, repo_id: Option<&str>, o: &CallOptions) -> Scoped {
        let repo = repo_id.and_then(|id| lock(&self.sessions).tokens.get(id).cloned());
        let link = repo.map(|t| CancellationToken::linked(&[&o.cancel, &t]));
        let cancel = link
            .as_ref()
            .map_or_else(|| o.cancel.clone(), |l| l.token().clone());
        Scoped {
            opts: ApiCallOptions {
                cancel: Some(cancel),
                timeout: o.timeout,
                priority: o.priority,
                correlation_id: o.correlation_id.clone(),
                request_id: None,
            },
            _link: link,
        }
    }

    /// Recent and favourite repositories (TS `recents`).
    ///
    /// # Errors
    ///
    /// The core's error when the recents cannot be read.
    pub async fn recents(&self, o: &CallOptions) -> BridgeResult<Vec<RecentRepository>> {
        let s = self.scoped(None, o);
        let (recents, favourites) = zip(
            self.client
                .call::<AppstateGet>(AppstateGetParams::Recents {}, &s.opts),
            self.client
                .call::<AppstateGet>(AppstateGetParams::Favourites {}, &s.opts),
        )
        .await;
        let recents = recents.map_err(|e| bridge_error(&e))?;
        let favs: Vec<String> = match favourites {
            Ok(AppstateGetResult::Favourites { value }) => {
                value.into_iter().map(|f| f.path).collect()
            }
            _ => Vec::new(),
        };
        let AppstateGetResult::Recents { value } = recents else {
            return Ok(Vec::new());
        };
        Ok(value
            .into_iter()
            .map(|r| RecentRepository {
                name: r
                    .alias
                    .clone()
                    .unwrap_or_else(|| base_name(&r.path).to_owned()),
                last_opened_at: i64::try_from(r.last_opened_at).unwrap_or(i64::MAX),
                missing: r.missing,
                favourite: favs.contains(&r.path),
                path: r.path,
            })
            .collect())
    }

    /// Opens a repository and loads its snapshot; records it in the recents (TS `open`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a relative path; the core's error when it is no repository.
    pub async fn open(&self, path: &str, o: &CallOptions) -> BridgeResult<RepoSnapshot> {
        if !Path::new(path).is_absolute() {
            return Err(BridgeError {
                code: ErrorCode::InvalidArgument.as_str().to_owned(),
                message: format!("Not an absolute path: {path}"),
            });
        }
        let s = self.scoped(None, o);
        let opened = self
            .client
            .call::<ReposOpen>(
                ReposOpenParams {
                    path: path.to_owned(),
                    visibility: None,
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        let repo_id = opened.repo_id;
        let root = opened.info.worktree.unwrap_or(opened.info.git_dir);
        {
            let mut sessions = lock(&self.sessions);
            sessions.paths.insert(repo_id.clone(), root.clone());
            sessions.limits.insert(repo_id.clone(), self.initial_limit);
            sessions.tokens.entry(repo_id.clone()).or_default();
        }
        let touched = self
            .client
            .call::<AppstateSet>(
                AppstateSetParams::Recents {
                    op: RecentsOp::Touch,
                    path: root,
                    alias: None,
                },
                &s.opts,
            )
            .await;
        if let Err(e) = touched {
            tracing::debug!(code = e.code.as_str(), "ui.repo.recentsTouchFailed");
        }
        self.snapshot(&repo_id, None, o).await
    }

    /// Closes a repository session, cancelling its calls in flight (TS `close`).
    pub async fn close(&self, repo_id: &str, o: &CallOptions) {
        let token = {
            let mut sessions = lock(&self.sessions);
            sessions.limits.remove(repo_id);
            sessions.paths.remove(repo_id);
            sessions.tokens.remove(repo_id)
        };
        if let Some(t) = token {
            t.cancel();
        }
        let s = self.scoped(None, o);
        let closed = self
            .client
            .call::<ReposClose>(
                RepoIdParams {
                    repo_id: repo_id.to_owned(),
                },
                &s.opts,
            )
            .await;
        if let Err(e) = closed {
            tracing::debug!(code = e.code.as_str(), "ui.repo.closeFailed");
        }
    }

    /// Asks the core to look for changes its watcher missed (`repos.check`); resolves to why
    /// the repository's live updates are degraded.
    ///
    /// # Errors
    ///
    /// The core's error (the repository is not open, ...).
    pub async fn check(&self, repo_id: &str, o: &CallOptions) -> BridgeResult<Vec<String>> {
        let s = self.scoped(Some(repo_id), o);
        let checked = self
            .client
            .call::<ReposCheck>(
                RepoIdParams {
                    repo_id: repo_id.to_owned(),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(checked.degraded)
    }

    /// Whether "Show merged work" is on: the `ui.showMergedWork` setting, read once (off when
    /// it cannot be read).
    pub async fn show_merged_work(&self, o: &CallOptions) -> bool {
        if let Some(on) = *lock(&self.show_merged) {
            return on;
        }
        let s = self.scoped(None, o);
        let read = self
            .client
            .call::<SettingsGet>(
                SettingsGetParams {
                    key: SHOW_MERGED_WORK.to_owned(),
                    repo_id: None,
                },
                &s.opts,
            )
            .await;
        let on = match read {
            Ok(entry) => entry.value == JsonValue::Bool(true),
            Err(e) => {
                tracing::debug!(code = e.code.as_str(), "ui.repo.showMergedWorkUnread");
                false
            }
        };
        *lock(&self.show_merged).get_or_insert(on)
    }

    /// Turns "Show merged work" on or off for the snapshots read from now on, and saves it in
    /// the app's settings.
    ///
    /// # Errors
    ///
    /// The core's error when the setting cannot be saved (the snapshots still follow `on`).
    pub async fn set_show_merged_work(&self, on: bool, o: &CallOptions) -> BridgeResult<()> {
        *lock(&self.show_merged) = Some(on);
        let s = self.scoped(None, o);
        self.client
            .call::<SettingsSet>(
                SettingsSetParams {
                    key: SHOW_MERGED_WORK.to_owned(),
                    value: Some(JsonValue::Bool(on)),
                    repo_id: None,
                },
                &s.opts,
            )
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e))
    }

    /// Up to `limit` commits of every ref, newest first; `complete` when the history ended.
    async fn commits(
        &self,
        repo_id: &str,
        limit: usize,
        opts: &ApiCallOptions,
    ) -> Result<(Vec<CommitSummaryDto>, bool), ErrorDto> {
        let mut items: Vec<CommitSummaryDto> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let want = PAGE.min(limit.saturating_sub(items.len())).max(1);
            let page = self
                .client
                .call::<CommitsSearch>(
                    CommitsSearchParams {
                        repo_id: repo_id.to_owned(),
                        query: CommitQueryParam {
                            refs: Some(RefsParam::All),
                            ..CommitQueryParam::default()
                        },
                        cursor: cursor.take(),
                        limit: Some(u32::try_from(want).unwrap_or(1000)),
                    },
                    opts,
                )
                .await?;
            items.extend(page.items);
            cursor = page.next;
            if cursor.is_none() {
                return Ok((items, true));
            }
            if items.len() >= limit {
                return Ok((items, false));
            }
        }
    }

    /// Reloads everything the window shows; `limit` (when given) changes how many commits load
    /// (TS `snapshot`, the `refresh` of the bridge).
    ///
    /// # Errors
    ///
    /// The core's error when the refs, the status or the history cannot be read.
    pub async fn snapshot(
        &self,
        repo_id: &str,
        limit: Option<usize>,
        o: &CallOptions,
    ) -> BridgeResult<RepoSnapshot> {
        let (n, path) = {
            let mut sessions = lock(&self.sessions);
            if let Some(l) = limit {
                sessions.limits.insert(repo_id.to_owned(), l);
            }
            (
                sessions
                    .limits
                    .get(repo_id)
                    .copied()
                    .unwrap_or(self.initial_limit),
                sessions.paths.get(repo_id).cloned().unwrap_or_default(),
            )
        };
        let show_merged = self.show_merged_work(o).await;
        let s = self.scoped(Some(repo_id), o);
        let id = || RepoIdParams {
            repo_id: repo_id.to_owned(),
        };
        // The counters first, then the reads: every `repo.changed` they cover is shown (the
        // store skips it instead of loading again).
        let generations = self.generations(repo_id, &s.opts).await;
        let ((refs, status), journal) = zip(
            zip(
                self.client.call::<RefsList>(id(), &s.opts),
                self.client.call::<StatusGet>(id(), &s.opts),
            ),
            self.client.call::<UndoEntries>(id(), &s.opts),
        )
        .await;
        let refs = refs.map_err(|e| bridge_error(&e))?;
        let status = status.map_err(|e| bridge_error(&e))?;
        // An unborn branch has no history to search.
        let (commits, complete) = if refs.head.kind == HeadKind::Unborn && refs.local.is_empty() {
            (Vec::new(), true)
        } else {
            self.commits(repo_id, n, &s.opts)
                .await
                .map_err(|e| bridge_error(&e))?
        };
        let journal: Vec<JournalEntry> = journal
            .map(|j| {
                j.entries
                    .iter()
                    .map(|e| JournalEntry {
                        id: e.id.clone(),
                        label: render_message(&e.description),
                        undone: e.status == EntryStatus::Undone,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(RepoSnapshot {
            generations,
            ..build_snapshot(LayoutInput {
                repo_id,
                path: &path,
                commits: &commits,
                complete,
                refs: &refs,
                status: &status,
                journal,
                show_merged,
            })
        })
    }

    /// The core's change counters of `repo_id`; `None` when the listing fails.
    async fn generations(&self, repo_id: &str, opts: &ApiCallOptions) -> Option<RepoGenerations> {
        self.client
            .call::<ReposList>(NoParams {}, opts)
            .await
            .ok()
            .and_then(|l| l.repos.into_iter().find(|r| r.id == repo_id))
            .and_then(|r| r.generations)
            .map(|g| repo_generations(&g))
    }

    /// Reloads the working copy alone: the files, the operation in progress and the conflicts,
    /// for a change of the worktree, the index or the operation state (Rust addition: no refs,
    /// history or undo journal are read, so a file saved in an editor costs one status).
    ///
    /// # Errors
    ///
    /// The core's error when the status cannot be read.
    pub async fn status_snapshot(
        &self,
        repo_id: &str,
        o: &CallOptions,
    ) -> BridgeResult<StatusSnapshot> {
        let s = self.scoped(Some(repo_id), o);
        let generations = self.generations(repo_id, &s.opts).await;
        let status = self
            .client
            .call::<StatusGet>(
                RepoIdParams {
                    repo_id: repo_id.to_owned(),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(StatusSnapshot {
            repo_id: repo_id.to_owned(),
            wip: wip_files(&status),
            operation: operation_of(&status),
            conflicted: conflicted_paths(&status),
            generations,
        })
    }

    /// Details of a commit: body without trailers, files, churn, co-authors, signature (TS
    /// `details`).
    ///
    /// # Errors
    ///
    /// The core's error (unknown commit, ...).
    pub async fn details(
        &self,
        repo_id: &str,
        oid: &str,
        o: &CallOptions,
    ) -> BridgeResult<CommitDetail> {
        let s = self.scoped(Some(repo_id), o);
        let d = self
            .client
            .call::<CommitDetails>(
                CommitDetailsParams {
                    repo_id: repo_id.to_owned(),
                    oid: oid.to_owned(),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        let files: Vec<FileChange> = d
            .files
            .files
            .iter()
            .map(|f| FileChange {
                p: f.path.clone(),
                s: file_status(f.status),
            })
            .collect();
        let mut authors: BTreeMap<String, Author> = BTreeMap::new();
        let co_authors = d
            .co_authors
            .iter()
            .map(|a| {
                let key = author_key(&a.email, &a.name);
                authors.insert(key.clone(), make_author(&a.name, &a.email));
                key
            })
            .collect();
        let sig = d.signature.as_ref().or(d.commit.signature.as_ref());
        Ok(CommitDetail {
            oid: oid.to_owned(),
            body: body_without_trailers(&d.commit.body),
            churn: churn_of(&d.files.files),
            stats: d
                .files
                .files
                .iter()
                .map(file_stat)
                .collect::<Vec<_>>()
                .into(),
            files,
            co_authors,
            authors,
            signed: sig.is_some_and(|s| s.state == SignatureState::Good),
        })
    }

    /// The line counts of the working copy's staged (index against HEAD) or unstaged (worktree
    /// against the index) files, with rename sources and binary flags. The unstaged side adds
    /// the untracked files, counted from disk: at most [`MAX_UNTRACKED_COUNTED`] per call, each
    /// read up to [`MAX_UNTRACKED_BYTES`] and kept by version (modification time and size), so
    /// an unchanged file is not read again; the others are reported as not counted.
    ///
    /// # Errors
    ///
    /// The core's error when the diff or the status cannot be read.
    pub async fn wip_stats(
        &self,
        repo_id: &str,
        area: FileArea,
        o: &CallOptions,
    ) -> BridgeResult<Arc<[FileStat]>> {
        let s = self.scoped(Some(repo_id), o);
        let spec = match area {
            FileArea::Staged => DiffSpecParam::Index {},
            FileArea::Unstaged => DiffSpecParam::Worktree {},
        };
        let d = self
            .client
            .call::<DiffSummary>(
                DiffSummaryParams {
                    repo_id: repo_id.to_owned(),
                    spec,
                    options: Some(DiffOptionsParam {
                        renames: Some(true),
                        ..DiffOptionsParam::default()
                    }),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        let mut out = wip_file_stats(&d.files, area);
        if area == FileArea::Unstaged {
            let status = self
                .client
                .call::<StatusGet>(
                    RepoIdParams {
                        repo_id: repo_id.to_owned(),
                    },
                    &s.opts,
                )
                .await
                .map_err(|e| bridge_error(&e))?;
            let untracked: Vec<&str> = status
                .entries
                .iter()
                .filter(|e| e.worktree == StatusCode::Untracked || e.index == StatusCode::Untracked)
                .map(|e| e.path.as_str())
                .collect();
            for (i, path) in untracked.into_iter().enumerate() {
                let stat = if i < MAX_UNTRACKED_COUNTED {
                    self.count_untracked(repo_id, path, &s.opts).await
                } else {
                    FileStat::uncounted(path, FileStatus::Added)
                };
                out.push(FileStat {
                    untracked: true,
                    ..stat
                });
            }
        }
        Ok(out.into())
    }

    /// The lines of untracked file `path`: from the cache when its version did not change, else
    /// read through the core's `files.read` (its size limit and encoding rules). Binary files
    /// have no lines; a file over [`MAX_UNTRACKED_BYTES`] or that cannot be read is not counted.
    async fn count_untracked(&self, repo_id: &str, path: &str, opts: &ApiCallOptions) -> FileStat {
        let version = self
            .client
            .call::<FilesVersion>(
                FilesVersionParams {
                    repo_id: repo_id.to_owned(),
                    path: path.to_owned(),
                },
                opts,
            )
            .await
            .ok()
            .and_then(|v| v.version);
        let key = (repo_id.to_owned(), path.to_owned());
        if let Some(v) = &version
            && let Some(hit) = lock(&self.untracked_counts)
                .as_mut()
                .and_then(|c| c.get(&key).cloned())
            && hit.size == v.size
            && hit.mtime_ms.to_bits() == v.mtime_ms.to_bits()
        {
            return hit.stat;
        }
        self.untracked_reads.fetch_add(1, Ordering::Relaxed);
        let read = self
            .client
            .call::<FilesRead>(
                FilesReadParams {
                    repo_id: repo_id.to_owned(),
                    path: path.to_owned(),
                    encoding: None,
                    max_bytes: Some(MAX_UNTRACKED_BYTES),
                },
                opts,
            )
            .await;
        let stat = match read {
            Ok(f) if f.binary => FileStat {
                binary: true,
                ..FileStat::new(path, FileStatus::Added, 0, 0)
            },
            Ok(f) => FileStat::new(path, FileStatus::Added, line_count(&f.content), 0),
            Err(_) => FileStat::uncounted(path, FileStatus::Added),
        };
        if let Some(v) = version
            && let Some(cache) = lock(&self.untracked_counts).as_mut()
        {
            cache.set(
                key,
                CountedFile {
                    mtime_ms: v.mtime_ms,
                    size: v.size,
                    stat: stat.clone(),
                },
            );
        }
        stat
    }

    /// The composition bar's layers of `repo_id`: the `ui.diffLayers` setting (with the
    /// repository's override) as `(name, patterns)`; empty for the built-in layers, or when it
    /// cannot be read.
    pub async fn diff_layers(&self, repo_id: &str, o: &CallOptions) -> Vec<(String, Vec<String>)> {
        let s = self.scoped(Some(repo_id), o);
        let read = self
            .client
            .call::<SettingsGet>(
                SettingsGetParams {
                    key: DIFF_LAYERS.to_owned(),
                    repo_id: Some(repo_id.to_owned()),
                },
                &s.opts,
            )
            .await;
        match read {
            Ok(entry) => layers_of(&entry.value),
            Err(e) => {
                tracing::debug!(code = e.code.as_str(), "ui.repo.diffLayersUnread");
                Vec::new()
            }
        }
    }

    /// Whether the changed-files tree shows tests under their code: the `ui.diffTestsNested`
    /// setting (on when it cannot be read).
    pub async fn tests_nested(&self, o: &CallOptions) -> bool {
        let s = self.scoped(None, o);
        let read = self
            .client
            .call::<SettingsGet>(
                SettingsGetParams {
                    key: DIFF_TESTS_NESTED.to_owned(),
                    repo_id: None,
                },
                &s.opts,
            )
            .await;
        match read {
            Ok(entry) => entry.value != JsonValue::Bool(false),
            Err(e) => {
                tracing::debug!(code = e.code.as_str(), "ui.repo.testsNestedUnread");
                true
            }
        }
    }

    /// Saves "Tests under code".
    ///
    /// # Errors
    ///
    /// The core's error when the setting cannot be saved.
    pub async fn set_tests_nested(&self, on: bool, o: &CallOptions) -> BridgeResult<()> {
        let s = self.scoped(None, o);
        self.client
            .call::<SettingsSet>(
                SettingsSetParams {
                    key: DIFF_TESTS_NESTED.to_owned(),
                    value: Some(JsonValue::Bool(on)),
                    repo_id: None,
                },
                &s.opts,
            )
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e))
    }

    /// Imagination's settings (`ui.imagination`) as JSON text; `None` when unset (the empty
    /// default object) or unreadable.
    pub async fn imagination_settings(&self, o: &CallOptions) -> Option<String> {
        let s = self.scoped(None, o);
        let read = self
            .client
            .call::<SettingsGet>(
                SettingsGetParams {
                    key: IMAGINATION_SETTINGS.to_owned(),
                    repo_id: None,
                },
                &s.opts,
            )
            .await;
        match read {
            Ok(entry) => match entry.value {
                JsonValue::Object(map) if !map.is_empty() => {
                    Some(JsonValue::Object(map).to_serde().to_string())
                }
                _ => None,
            },
            Err(e) => {
                tracing::debug!(code = e.code.as_str(), "ui.repo.imaginationSettingsUnread");
                None
            }
        }
    }

    /// Saves Imagination's settings (`json`: the text of an object).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when `json` is not JSON; the core's error when the setting cannot be
    /// saved (for example a value out of range).
    pub async fn set_imagination_settings(&self, json: &str, o: &CallOptions) -> BridgeResult<()> {
        let value: JsonValue = serde_json::from_str::<serde_json::Value>(json)
            .map_err(|e| BridgeError {
                code: "InvalidArgument".to_owned(),
                message: format!("Imagination settings are not JSON: {e}"),
            })?
            .into();
        let s = self.scoped(None, o);
        self.client
            .call::<SettingsSet>(
                SettingsSetParams {
                    key: IMAGINATION_SETTINGS.to_owned(),
                    value: Some(value),
                    repo_id: None,
                },
                &s.opts,
            )
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e))
    }

    /// Lines and files changed per commit; merges compare with their first parent. Commits whose
    /// diff fails are left out (TS `churn`).
    ///
    /// # Errors
    ///
    /// None so far: failures of single commits are skipped, as in TS.
    pub async fn churn(
        &self,
        repo_id: &str,
        oids: &[String],
        o: &CallOptions,
    ) -> BridgeResult<BTreeMap<String, Churn>> {
        let s = self.scoped(Some(repo_id), o);
        let queue: Mutex<VecDeque<String>> = Mutex::new(oids.iter().cloned().collect());
        let out: Mutex<BTreeMap<String, Churn>> = Mutex::default();
        let worker = || async {
            loop {
                let next = lock(&queue).pop_front();
                let Some(oid) = next else { break };
                let r = self
                    .client
                    .call::<DiffSummary>(
                        DiffSummaryParams {
                            repo_id: repo_id.to_owned(),
                            spec: DiffSpecParam::Commit {
                                oid: oid.clone(),
                                parent: Some("first".to_owned()),
                            },
                            options: Some(DiffOptionsParam {
                                renames: Some(true),
                                ..DiffOptionsParam::default()
                            }),
                        },
                        &s.opts,
                    )
                    .await;
                if let Ok(d) = r {
                    lock(&out).insert(oid, churn_of(&d.files));
                }
            }
        };
        // CHURN_CONCURRENCY workers.
        zip(zip(worker(), worker()), zip(worker(), worker())).await;
        Ok(out.into_inner().unwrap_or_else(PoisonError::into_inner))
    }

    /// The diff of one file: working copy, index, or a commit against its first parent, cut
    /// at [`MAX_DIFF_BYTES`] unless `full`. An untracked file shows as all added (TS `diff`).
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn diff(
        &self,
        repo_id: &str,
        target: &DiffTarget,
        path: &str,
        full: bool,
        o: &CallOptions,
    ) -> BridgeResult<FileDiff> {
        let s = self.scoped(Some(repo_id), o);
        let spec = match target {
            DiffTarget::Commit { oid } => DiffSpecParam::Commit {
                oid: oid.clone(),
                parent: Some("first".to_owned()),
            },
            DiffTarget::Staged => DiffSpecParam::Index {},
            DiffTarget::Unstaged => DiffSpecParam::Worktree {},
        };
        let unstaged = *target == DiffTarget::Unstaged;
        let r = self
            .client
            .call::<DiffFile>(
                DiffFileParams {
                    repo_id: repo_id.to_owned(),
                    spec,
                    path: path.to_owned(),
                    options: Some(DiffFileOptionsParam {
                        renames: Some(true),
                        max_bytes: (!full).then_some(MAX_DIFF_BYTES),
                        ..DiffFileOptionsParam::default()
                    }),
                },
                &s.opts,
            )
            .await;
        let d = match r {
            Ok(d) => d,
            // An untracked file is not in git's diff; show it as all-added from disk.
            Err(e) if unstaged && e.code == ErrorCode::NotFound => {
                return Ok(self.untracked(repo_id, path, &s.opts).await);
            }
            Err(e) => return Err(bridge_error(&e)),
        };
        let hunks = to_hunks(&d);
        let binary = d.summary.binary;
        if hunks.is_empty() && unstaged && !binary {
            return Ok(self.untracked(repo_id, path, &s.opts).await);
        }
        let note = if binary {
            Some("Binary file".to_owned())
        } else if d.truncated {
            Some("Diff truncated".to_owned())
        } else {
            None
        };
        Ok(FileDiff {
            path: path.to_owned(),
            hunks,
            binary,
            note,
            truncated: d.truncated && !binary,
        })
    }

    /// An untracked file read through the core's `files.read` (its size limit and encoding
    /// rules), as one all-added hunk (TS `#untracked`, which read the file with `node:fs`).
    async fn untracked(&self, repo_id: &str, path: &str, opts: &ApiCallOptions) -> FileDiff {
        if !lock(&self.sessions).paths.contains_key(repo_id) {
            return ok_note(path, false, "No changes");
        }
        let read = self
            .client
            .call::<FilesRead>(
                FilesReadParams {
                    repo_id: repo_id.to_owned(),
                    path: path.to_owned(),
                    encoding: None,
                    max_bytes: Some(MAX_UNTRACKED_BYTES),
                },
                opts,
            )
            .await;
        match read {
            Ok(f) if f.binary => ok_note(path, true, "Binary file"),
            Ok(f) => FileDiff {
                path: path.to_owned(),
                hunks: added_file_hunk(&f.content),
                binary: false,
                note: None,
                truncated: false,
            },
            Err(e) if e.message.key == "files.tooLarge" => {
                ok_note(path, false, "File too large to show")
            }
            Err(e) if e.message.key == "files.notAFile" => {
                ok_note(path, false, "Not a regular file")
            }
            Err(_) => ok_note(path, false, "No changes"),
        }
    }

    /// Runs an operation and reloads the snapshot (TS `run`).
    ///
    /// # Errors
    ///
    /// The core's error of the operation, or of the reload after it.
    pub async fn run(
        &self,
        repo_id: &str,
        op: &RepoOp,
        o: &CallOptions,
    ) -> BridgeResult<OpOutcome> {
        let s = self.scoped(Some(repo_id), o);
        let warnings = self
            .call(repo_id, op, &s.opts)
            .await
            .map_err(|e| bridge_error(&e))?;
        let snapshot = self.snapshot(repo_id, None, o).await?;
        Ok(OpOutcome {
            message: String::new(),
            warnings,
            conflicts: !snapshot.conflicted.is_empty(),
            snapshot,
        })
    }

    /// The core call of `op`; resolves with its rendered warnings (TS `#call`).
    async fn call(
        &self,
        repo_id: &str,
        op: &RepoOp,
        opts: &ApiCallOptions,
    ) -> Result<Vec<String>, ErrorDto> {
        let c = &self.client;
        let repo = || repo_id.to_owned();
        let sel = |path: &str, hunks: &[HunkSelection]| SelectionParam {
            path: path.to_owned(),
            hunks: hunks
                .iter()
                .map(|h| SelectedHunkParam {
                    index: h.hunk,
                    lines: h.lines.clone().filter(|l| !l.is_empty()),
                })
                .collect(),
        };
        let paths = |p: &PathSet| match p {
            PathSet::All => LocalPathList::All,
            PathSet::Paths(p) => LocalPathList::Paths(p.clone()),
        };
        macro_rules! local {
            ($m:ty, $p:expr) => {
                c.call::<$m>($p, opts)
                    .await
                    .map(|r| warnings(r.warnings.iter().map(|w| &w.message)))
            };
        }
        match op {
            RepoOp::Stage { paths: p } => local!(
                StagingStage,
                StagingStageParams {
                    repo_id: repo(),
                    paths: paths(p),
                }
            ),
            RepoOp::Unstage { paths: p } => local!(
                StagingUnstage,
                StagingUnstageParams {
                    repo_id: repo(),
                    paths: paths(p),
                }
            ),
            RepoOp::Discard { paths: p } => local!(
                StagingDiscard,
                StagingDiscardParams {
                    repo_id: repo(),
                    target: DiscardTargetParam::Paths {
                        paths: LocalPathList::Paths(p.clone()),
                    },
                    staged: None,
                    untracked: Some(true),
                    ignored: None,
                }
            ),
            RepoOp::StageHunks { path, hunks } => local!(
                StagingStageHunks,
                StagingStageHunksParams {
                    repo_id: repo(),
                    selection: sel(path, hunks),
                    context: None,
                }
            ),
            RepoOp::UnstageHunks { path, hunks } => local!(
                StagingUnstageHunks,
                StagingUnstageHunksParams {
                    repo_id: repo(),
                    selection: sel(path, hunks),
                    context: None,
                }
            ),
            RepoOp::DiscardHunks { path, hunks } => local!(
                StagingDiscard,
                StagingDiscardParams {
                    repo_id: repo(),
                    target: DiscardTargetParam::Hunks {
                        selection: sel(path, hunks),
                        context: None,
                    },
                    staged: None,
                    untracked: None,
                    ignored: None,
                }
            ),
            RepoOp::Commit {
                message,
                amend,
                no_verify,
            } => local!(
                CommitCreate,
                CommitCreateParams {
                    repo_id: repo(),
                    message: message.clone(),
                    amend: Some(*amend),
                    no_verify: Some(*no_verify),
                    sign: None,
                    co_authors: None,
                    allow_empty: None,
                }
            ),
            RepoOp::Checkout {
                target,
                policy,
                detach,
            } => local!(
                BranchCheckout,
                BranchCheckoutParams {
                    repo_id: repo(),
                    target: target.clone(),
                    policy: Some(match policy.unwrap_or(CheckoutPolicy::Refuse) {
                        CheckoutPolicy::Refuse => CorePolicy::Refuse,
                        CheckoutPolicy::Autostash => CorePolicy::Autostash,
                    }),
                    create_branch: None,
                    detach: (*detach == Some(true)).then_some(true),
                }
            ),
            RepoOp::CreateBranch { name, at, checkout } => {
                let created = local!(
                    BranchCreate,
                    BranchCreateParams {
                        repo_id: repo(),
                        name: name.clone(),
                        start_point: Some(at.clone()),
                        force: None,
                        track: None,
                    }
                );
                if created.is_err() || !checkout {
                    return created;
                }
                local!(
                    BranchCheckout,
                    BranchCheckoutParams {
                        repo_id: repo(),
                        target: name.clone(),
                        policy: Some(CorePolicy::Refuse),
                        create_branch: None,
                        detach: None,
                    }
                )
            }
            RepoOp::DeleteBranch { name, force } => local!(
                BranchDelete,
                BranchDeleteParams {
                    repo_id: repo(),
                    names: vec![name.clone()],
                    force: Some(*force),
                    remote: None,
                }
            ),
            RepoOp::CreateTag { name, at } => local!(
                TagCreate,
                TagCreateParams {
                    repo_id: repo(),
                    name: name.clone(),
                    target: Some(at.clone()),
                    message: None,
                    sign: None,
                    force: None,
                }
            ),
            RepoOp::StashPush { message } => local!(
                StashPush,
                StashPushParams {
                    repo_id: repo(),
                    message: message.clone(),
                    paths: None,
                    include_untracked: Some(true),
                    keep_index: None,
                    staged: None,
                }
            ),
            RepoOp::StashPop { index } => local!(
                StashPop,
                StashPopParams {
                    repo_id: repo(),
                    index: stash_index(*index),
                    reinstate_index: None,
                }
            ),
            RepoOp::StashApply { index } => local!(
                StashApply,
                StashApplyParams {
                    repo_id: repo(),
                    index: stash_index(*index),
                    reinstate_index: None,
                }
            ),
            RepoOp::StashDrop { index } => local!(
                StashDrop,
                StashDropParams {
                    repo_id: repo(),
                    indices: vec![stash_index(*index)],
                }
            ),
            RepoOp::Fetch => local!(
                FetchRun,
                FetchRunParams {
                    repo_id: repo(),
                    remotes: Some(NamesOrAll::All),
                    prune: Some(true),
                    prune_tags: None,
                    tags: None,
                    depth: None,
                    unshallow: None,
                    record: None,
                }
            ),
            RepoOp::Pull { mode } => local!(
                PullRun,
                PullRunParams {
                    repo_id: repo(),
                    mode: Some(match mode {
                        PullStrategy::Auto => PullMode::Auto,
                        PullStrategy::FfOnly => PullMode::FfOnly,
                        PullStrategy::Rebase => PullMode::Rebase,
                    }),
                    autostash: Some(true),
                }
            ),
            RepoOp::Push {
                force,
                set_upstream,
            } => local!(
                PushRun,
                PushRunParams {
                    repo_id: repo(),
                    branch: None,
                    force: Some(if *force {
                        PushForce::Lease
                    } else {
                        PushForce::No
                    }),
                    expect: None,
                    set_upstream: set_upstream.as_ref().map(|u| {
                        SetUpstreamParam::To(UpstreamTarget {
                            remote: u.remote.clone(),
                            branch: u.branch.clone(),
                        })
                    }),
                    follow_tags: None,
                    no_verify: None,
                }
            ),
            RepoOp::CherryPick { oid } => local!(
                CherryPickRun,
                CherryPickRunParams::new(repo(), vec![oid.clone()])
            ),
            RepoOp::Revert { oid } => local!(
                HistoryRevert,
                HistoryRevertParams {
                    repo_id: repo(),
                    oids: vec![oid.clone()],
                    no_commit: None,
                    mainline: None,
                }
            ),
            RepoOp::Reset { oid, mode } => local!(
                HistoryReset,
                HistoryResetParams {
                    repo_id: repo(),
                    target: oid.clone(),
                    mode: Some(match mode {
                        ResetMode::Soft => LocalResetMode::Soft,
                        ResetMode::Mixed => LocalResetMode::Mixed,
                        ResetMode::Hard => LocalResetMode::Hard,
                    }),
                }
            ),
            RepoOp::Merge { source } => {
                local!(MergeRun, MergeRunParams::new(repo(), source.clone()))
            }
            RepoOp::Rebase { onto } => local!(
                RebaseRun,
                RebaseRunParams {
                    autostash: Some(true),
                    ..RebaseRunParams::of_range(
                        repo(),
                        RebaseRangeDto {
                            upstream: Some(onto.clone()),
                            ..RebaseRangeDto::default()
                        },
                    )
                }
            ),
            RepoOp::Continue => local!(OperationContinue, SequencerParams::new(repo())),
            RepoOp::Abort => local!(OperationAbort, SequencerParams::new(repo())),
            RepoOp::Skip => local!(OperationSkip, SequencerParams::new(repo())),
            RepoOp::Undo => local!(UndoUndo, RepoIdParams { repo_id: repo() }),
            RepoOp::Redo => local!(UndoRedo, RepoIdParams { repo_id: repo() }),
            RepoOp::WorktreeAdd { path, source } => {
                self.add_worktree(repo_id, path, source, opts).await
            }
            RepoOp::WorktreeRemove {
                path,
                force,
                delete_branch,
                force_delete_branch,
                agreed,
            } => {
                let params = WorktreeRemoveParams {
                    repo_id: repo(),
                    path: path.clone(),
                    force: Some(*force),
                    delete_branch: Some(*delete_branch),
                    force_delete_branch: Some(*force_delete_branch),
                    agreed: Some(agreed.clone()),
                };
                self.remove_worktree(params, opts).await
            }
            RepoOp::WorktreeLock { path, reason } => local!(
                WorktreeLock,
                WorktreeLockParams {
                    repo_id: repo(),
                    path: path.clone(),
                    reason: reason.clone(),
                }
            ),
            RepoOp::WorktreeUnlock { path } => local!(
                WorktreeUnlock,
                WorktreeUnlockParams {
                    repo_id: repo(),
                    path: path.clone(),
                }
            ),
            RepoOp::WorktreePrune { paths } => local!(
                WorktreePrune,
                WorktreePruneParams {
                    repo_id: repo(),
                    paths: paths.clone(),
                }
            ),
        }
    }

    /// Answers a credential prompt of the core's askpass bridge. The password travels as text
    /// to the core, whose handler wraps it in a kernel `Secret` (TS `respondCredential`).
    pub async fn respond_credential(
        &self,
        request_id: &str,
        answer: &CredentialAnswer,
        o: &CallOptions,
    ) {
        let s = self.scoped(None, o);
        let answer = match answer {
            CredentialAnswer::Credentials {
                username,
                password,
                remember,
            } => CredentialAnswerParam::Credentials {
                username: username.clone(),
                password: password.clone(),
                remember: remember.map(|r| match r {
                    Remember::Session => CredentialRemember::Session,
                    Remember::Never => CredentialRemember::Never,
                }),
            },
            CredentialAnswer::HostKey { accept } => {
                CredentialAnswerParam::HostKey { accept: *accept }
            }
            CredentialAnswer::Decline => CredentialAnswerParam::Decline,
        };
        let r = self
            .client
            .call::<CredentialRespond>(
                CredentialRespondParams {
                    request_id: request_id.to_owned(),
                    answer,
                },
                &s.opts,
            )
            .await;
        if let Err(e) = r {
            tracing::debug!(code = e.code.as_str(), "ui.repo.credentialAnswerFailed");
        }
    }
}

fn stash_index(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod folder_repos_tests;

#[cfg(test)]
mod architecture_tests;

#[cfg(test)]
mod architecture_flows_tests;
