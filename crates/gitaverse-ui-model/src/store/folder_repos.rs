//! The repositories below a folder tab's folder (Rust addition, F-195): the scan, each
//! repository's summary, the list's filter, cursor and selection, and opening one or many.
//!
//! - **Scans.** Showing a folder tab scans its folder ([`AppStore::scan_folder_repos`]), except
//!   the home folder and a file-system root, which wait until asked ([`ScanStatus::Ask`]). A
//!   restored folder tab is scanned when it is first shown. Each folder keeps its own
//!   cancellation token, so one folder's scan never cancels another's; a new scan of the same
//!   folder, Stop and closing the tab cancel it. Rows appear as the bridge's
//!   [`BridgeEvent::FolderScanProgress`](crate::BridgeEvent::FolderScanProgress) events of the
//!   current scan arrive, each in its place in the order of the relative paths
//!   ([`sort_rows`]); the final list replaces them and keeps the summaries, selection and cursor
//!   of the paths still there.
//! - **Summaries.** After a scan the first [`SUMMARY_FIRST`] rows that are not bare are read in
//!   batches of [`SUMMARY_BATCH`], one batch at a time; the list asks for more as it scrolls
//!   ([`AppStore::note_folder_rows_shown`]), and the first [`SUMMARY_FIRST`] rows a filter
//!   shows are read too ([`AppStore::set_folder_repo_filter`]). Showing the tab again reloads them when they are
//!   older than [`SUMMARIES_STALE_MS`] and scans again when the scan is older than
//!   [`SCAN_STALE_MS`] or the folder's top-level folder count changed. A change of a repository
//!   open in a tab reloads its row.
//! - **Services.** After a batch of summaries arrives, the same repositories' services are asked
//!   for ([`GitBridge::architecture_summaries`], at most [`SUMMARY_BATCH`] at a time), and each
//!   row gets its one-line summary ([`services_line`]).
//! - **Opening many** reuses pieces of the session restore, never the restore itself: a
//!   placeholder tab per repository (as `begin_restore` makes them, after the existing tabs,
//!   the active tab untouched), then the folders open one at a time and fill their placeholders
//!   as `restored_repo` does. The bulk open keeps its own queue and failures, so a restore that
//!   is still running is left alone.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken};

use super::AppStore;
use super::slice::empty_slice;
use crate::architecture::ArchRootSummary;
use crate::bridge::{BridgeResult, GitBridge, RepoSnapshot};
use crate::folder_repos::{
    ALL_OPEN_ALREADY, BARE_NO_WORKING_FOLDER, CONFIRM_ABOVE, FolderRepo, FolderRepoRow,
    FolderRepoSummaries, FolderRepos, ListMove, OPEN_ALREADY, OPEN_MANY_BODY, SCAN_STALE_MS,
    SUMMARIES_STALE_MS, SUMMARY_BATCH, SUMMARY_FIRST, ScanStatus, ServicesState, SummaryState,
    bulk_open_notice, bulk_open_reason, moved_cursor, selectable, selected_paths, services_line,
    sort_rows, visible_rows,
};
use crate::session::SESSION_TABS_MAX;
use crate::state::{AppState, Confirm, RESTORE_REPO, Tab, TabKind, ToastOptions, folder_name};

/// The summary loads of one folder: the paths waiting and whether a batch is being read.
#[derive(Debug)]
pub(super) struct SummaryLoad {
    /// Cancelled by a new scan of the folder and by closing its tab.
    token: CancellationToken,
    /// The paths still to read, in order.
    queue: VecDeque<String>,
    /// A batch is being read.
    running: bool,
}

/// The bulk open running ("Open all", "Open selected").
#[derive(Debug, Default)]
pub(super) struct BulkOpen {
    /// The placeholders still to fill: placeholder tab id and folder.
    queue: VecDeque<(String, String)>,
    /// The folders left out: name and why.
    failures: Vec<(String, String)>,
    /// Repositories opened.
    opened: usize,
    /// Repositories left out for the tab limit.
    limited: usize,
    /// The folders a tab shows now: the ones opened, and the ones asked for that had a tab
    /// already. Their rows are unselected when the bulk open ends; the ones left out stay
    /// selected, to try again.
    shown: Vec<String>,
    /// The queue is being worked through.
    running: bool,
}

/// Whether a tab shows (or is about to show) the folder `path`: a tab that shows or opens a
/// repository (the rule of [`AppState::open_repo_paths`]), or a folder tab of that path.
fn has_tab(s: &AppState, path: &str) -> bool {
    s.tabs
        .iter()
        .any(|t| (t.shows_repo() || t.kind == TabKind::Folder) && t.path.as_deref() == Some(path))
}

impl AppStore {
    // ------------------------------------------------------------------ the folder's entry

    /// Creates the entry of the folder `path` unless it has one: [`ScanStatus::Ask`] when `ask`
    /// (the home folder or a disk root), else [`ScanStatus::Idle`].
    pub(super) fn ensure_folder_repos(&self, path: &str, ask: bool) {
        self.update(|s| {
            if s.folder_repos.contains_key(path) {
                return false;
            }
            s.folder_repos
                .insert(path.to_owned(), FolderRepos::new(ask));
            true
        });
    }

    /// Scans the folder `path` when its entry has never been scanned (the automatic starts:
    /// never an entry in [`ScanStatus::Ask`] or one whose scan runs).
    pub(super) fn scan_folder_repos_if_idle(&self, path: &str) {
        let idle = self
            .state()
            .folder_repos
            .get(path)
            .is_some_and(|r| r.status == ScanStatus::Idle);
        if idle {
            self.scan_folder_repos(path);
        }
    }

    /// Forgets the repositories of the folder `path` (its tab closed, or it became a
    /// repository): its scan and summary loads are cancelled.
    pub(super) fn forget_folder_repos(&self, path: &str) {
        let tokens = {
            let mut inner = self.inner();
            let scan = inner.folder_scans.remove(path);
            let summaries = inner.folder_summaries.remove(path).map(|l| l.token);
            [scan, summaries]
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        for token in tokens.into_iter().flatten() {
            token.cancel();
        }
        self.update(|s| s.folder_repos.remove(path).is_some());
    }

    /// The tokens of every folder scan and summary load (cancelled by `dispose`).
    pub(super) fn take_folder_tokens(inner: &mut super::Inner) -> Vec<CancellationToken> {
        let mut tokens: Vec<CancellationToken> =
            inner.folder_scans.drain().map(|(_, t)| t).collect();
        tokens.extend(inner.folder_summaries.drain().map(|(_, l)| l.token));
        tokens
    }

    // ------------------------------------------------------------------ scanning

    /// Looks for the repositories below the folder `path` (a folder tab's): a fresh scan that
    /// cancels a running scan of that folder only, and its pending summary loads. Rows appear as
    /// the scan reports them; when it ends the final list replaces them and the summaries load.
    pub fn scan_folder_repos(&self, path: &str) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let Some(deeper) = self.state().folder_repos.get(path).map(|r| r.deeper) else {
            return;
        };
        let scan_id = self.next_seq();
        let now = self.now_ms();
        let token = CancellationToken::new();
        let (previous, disposed) = {
            let mut inner = self.inner();
            if inner.disposed {
                (Vec::new(), true)
            } else {
                let scan = inner.folder_scans.insert(path.to_owned(), token.clone());
                let summaries = inner.folder_summaries.remove(path).map(|l| l.token);
                ([scan, summaries].into_iter().flatten().collect(), false)
            }
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        for t in previous {
            t.cancel();
        }
        if disposed {
            token.cancel();
        }
        self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(path) else {
                return false;
            };
            r.status = ScanStatus::Scanning { directories: 0 };
            r.scan_id = scan_id;
            r.scanned_at_ms = Some(now);
            // The batches being read were cancelled: read again later.
            for row in &mut r.rows {
                if row.summary == SummaryState::Loading {
                    row.summary = SummaryState::Pending;
                }
            }
            true
        });
        let pending = bridge.scan_folder_repos(
            path.to_owned(),
            scan_id.to_string(),
            deeper,
            CallOptions::with_cancel(token.clone()),
        );
        let me = self.me.clone();
        let path = path.to_owned();
        self.spawn(async move {
            let result = pending.await;
            if let Some(store) = me.upgrade() {
                store.end_folder_scan(&path, scan_id, &token, result);
            }
        });
    }

    /// The scan `scan_id` of the folder `path` answered.
    fn end_folder_scan(
        &self,
        path: &str,
        scan_id: u64,
        token: &CancellationToken,
        result: BridgeResult<crate::folder_repos::FolderScan>,
    ) {
        {
            let mut inner = self.inner();
            if inner
                .folder_scans
                .get(path)
                .is_some_and(|t| t.same_as(token))
            {
                inner.folder_scans.remove(path);
            }
        }
        // Stopped, superseded by a newer scan, or its tab closed.
        if token.is_cancelled() {
            return;
        }
        let scan = match result {
            Ok(scan) => scan,
            Err(e) if e.code == "Cancelled" => {
                // Cancelled by the backend, not by this store (its token is not cancelled): the
                // scan ends as if stopped, with the rows found so far, instead of running forever.
                let stopped = self.update(|s| {
                    let Some(r) = s
                        .folder_repos
                        .get_mut(path)
                        .filter(|r| r.scan_id == scan_id && r.scanning())
                    else {
                        return false;
                    };
                    r.status = ScanStatus::Stopped;
                    true
                });
                if stopped {
                    self.load_first_folder_summaries(path);
                }
                return;
            }
            Err(e) => {
                tracing::debug!(code = %e.code, "ui.store.folderScanFailed");
                self.update(|s| {
                    let Some(r) = s
                        .folder_repos
                        .get_mut(path)
                        .filter(|r| r.scan_id == scan_id && r.scanning())
                    else {
                        return false;
                    };
                    r.status = ScanStatus::Failed(e.message);
                    true
                });
                return;
            }
        };
        let applied = self.update(|s| {
            let Some(r) = s
                .folder_repos
                .get_mut(path)
                .filter(|r| r.scan_id == scan_id && r.scanning())
            else {
                return false;
            };
            let mut kept: HashMap<String, (SummaryState, ServicesState)> =
                std::mem::take(&mut r.rows)
                    .into_iter()
                    .map(|row| (row.repo.path, (row.summary, row.services)))
                    .collect();
            r.rows = scan
                .repos
                .into_iter()
                .map(|repo| {
                    let (summary, services) = kept.remove(&repo.path).unwrap_or_default();
                    FolderRepoRow {
                        repo,
                        summary,
                        services,
                    }
                })
                .collect();
            sort_rows(&mut r.rows);
            let rows = &r.rows;
            r.selected
                .retain(|p| rows.iter().any(|row| &row.repo.path == p));
            if r.cursor
                .as_ref()
                .is_some_and(|c| !rows.iter().any(|row| &row.repo.path == c))
            {
                r.cursor = None;
            }
            r.cut = scan.cut;
            r.depth_limited = scan.depth_limited;
            r.unreadable = scan.unreadable;
            r.status = ScanStatus::Done;
            true
        });
        if applied {
            self.load_first_folder_summaries(path);
        }
    }

    /// The bridge's progress of the scan `scan_id`: the folders read and the repositories found
    /// since its last event. Events of a scan that is not running any more are dropped.
    pub(super) fn folder_scan_progress(
        &self,
        scan_id: &str,
        directories: u32,
        found: &[FolderRepo],
    ) {
        let Ok(id) = scan_id.parse::<u64>() else {
            return;
        };
        self.update(|s| {
            let Some(r) = s
                .folder_repos
                .values_mut()
                .find(|r| r.scan_id == id && r.scanning())
            else {
                return false;
            };
            r.status = ScanStatus::Scanning { directories };
            let before = r.rows.len();
            for repo in found {
                if !r.rows.iter().any(|row| row.repo.path == repo.path) {
                    r.rows.push(FolderRepoRow::new(repo.clone()));
                }
            }
            if r.rows.len() > before {
                sort_rows(&mut r.rows);
            }
            true
        });
    }

    /// "Scan again" (and "Try again", and "Scan for repositories…" on the home folder or a disk
    /// root): scans the active folder tab's folder.
    pub fn rescan_folder_repos(&self) {
        let Some(path) = self.state().active_folder().map(str::to_owned) else {
            return;
        };
        self.scan_folder_repos(&path);
    }

    /// "Scan deeper": scans the active folder tab's folder again, three levels deeper and with
    /// five times the folder budget.
    pub fn scan_folder_deeper(&self) {
        let Some(path) = self.state().active_folder().map(str::to_owned) else {
            return;
        };
        self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(&path) else {
                return false;
            };
            r.deeper = r.deeper.saturating_add(1);
            true
        });
        self.scan_folder_repos(&path);
    }

    /// "Stop": stops the active folder tab's scan; the rows found so far stay (and are read).
    pub fn stop_folder_scan(&self) {
        let Some(path) = self.state().active_folder().map(str::to_owned) else {
            return;
        };
        let stopped = self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(&path).filter(|r| r.scanning()) else {
                return false;
            };
            r.status = ScanStatus::Stopped;
            true
        });
        if !stopped {
            return;
        }
        let token = self.inner().folder_scans.remove(&path);
        if let Some(token) = token {
            token.cancel();
        }
        self.load_first_folder_summaries(&path);
    }

    // ------------------------------------------------------------------ summaries

    /// Reads (again) the summaries of the folder `path`'s first [`SUMMARY_FIRST`] rows that are
    /// not bare, of the rows further down that were read already, and of the first
    /// [`SUMMARY_FIRST`] rows the filter shows that are not bare (a filter typed while the scan
    /// ran is honoured when it ends). No path is asked twice.
    fn load_first_folder_summaries(&self, path: &str) {
        let now = self.now_ms();
        let mut paths = Vec::new();
        self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(path) else {
                return false;
            };
            paths = r
                .rows
                .iter()
                .filter(|row| !row.is_bare())
                .enumerate()
                .filter(|(k, row)| *k < SUMMARY_FIRST || row.summary != SummaryState::Pending)
                .map(|(_, row)| row.repo.path.clone())
                .collect();
            let shown: Vec<String> = visible_rows(r)
                .into_iter()
                .filter_map(|i| r.rows.get(i))
                .filter(|row| !row.is_bare())
                .take(SUMMARY_FIRST)
                .map(|row| row.repo.path.clone())
                .collect();
            for p in shown {
                if !paths.contains(&p) {
                    paths.push(p);
                }
            }
            r.summaries_at_ms = Some(now);
            true
        });
        self.request_folder_summaries(path, paths);
    }

    /// Queues `paths` for reading in the folder `path`'s home and starts reading if nothing is
    /// being read.
    fn request_folder_summaries(&self, path: &str, paths: Vec<String>) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let start = {
            let mut inner = self.inner();
            if inner.disposed {
                return;
            }
            let load = inner
                .folder_summaries
                .entry(path.to_owned())
                .or_insert_with(|| SummaryLoad {
                    token: CancellationToken::new(),
                    queue: VecDeque::new(),
                    running: false,
                });
            for p in paths {
                if !load.queue.contains(&p) {
                    load.queue.push_back(p);
                }
            }
            let start = !load.running;
            load.running = true;
            start.then(|| load.token.clone())
        };
        if let Some(token) = start {
            self.spawn(self.read_folder_summaries(bridge, path.to_owned(), token));
        }
    }

    /// Reads the queued summaries of the folder `path`, one batch at a time, until the queue is
    /// empty or `token` is cancelled.
    fn read_folder_summaries(
        &self,
        bridge: Arc<dyn GitBridge>,
        path: String,
        token: CancellationToken,
    ) -> BoxFuture<'static, ()> {
        let me = self.me.clone();
        Box::pin(async move {
            loop {
                let Some(store) = me.upgrade() else { return };
                let batch: Vec<String> = {
                    let mut inner = store.inner();
                    let Some(load) = inner
                        .folder_summaries
                        .get_mut(&path)
                        .filter(|l| l.token.same_as(&token))
                    else {
                        return;
                    };
                    let n = load.queue.len().min(SUMMARY_BATCH);
                    if n == 0 {
                        load.running = false;
                        return;
                    }
                    load.queue.drain(..n).collect()
                };
                // Only rows still listed, never a bare one; they show "reading…" now.
                let mut asked = Vec::new();
                store.update(|s| {
                    let Some(r) = s.folder_repos.get_mut(&path) else {
                        return false;
                    };
                    for row in &mut r.rows {
                        if row.is_bare() || !batch.contains(&row.repo.path) {
                            continue;
                        }
                        asked.push(row.repo.path.clone());
                        if row.summary == SummaryState::Pending {
                            row.summary = SummaryState::Loading;
                        }
                    }
                    !asked.is_empty()
                });
                if asked.is_empty() {
                    continue;
                }
                let pending = bridge
                    .folder_repo_summaries(asked.clone(), CallOptions::with_cancel(token.clone()));
                drop(store);
                let result = pending.await;
                if token.is_cancelled() {
                    return;
                }
                let Some(store) = me.upgrade() else { return };
                let read = result.is_ok();
                store.apply_folder_summaries(&path, &asked, result);
                if read {
                    store.request_folder_services(&bridge, &path, &asked, &token);
                }
            }
        })
    }

    /// Asks for the services of the repositories `roots` of the folder `path` (one batch, after
    /// their summaries arrived): rows that have no line yet show it is being read.
    fn request_folder_services(
        &self,
        bridge: &Arc<dyn GitBridge>,
        path: &str,
        roots: &[String],
        token: &CancellationToken,
    ) {
        let mut asked = Vec::new();
        self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(path) else {
                return false;
            };
            let mut changed = false;
            for row in &mut r.rows {
                if row.is_bare()
                    || !roots.contains(&row.repo.path)
                    || !matches!(row.summary, SummaryState::Ready(_))
                {
                    continue;
                }
                asked.push(row.repo.path.clone());
                if row.services == ServicesState::Unknown {
                    row.services = ServicesState::Loading;
                    changed = true;
                }
            }
            changed
        });
        if asked.is_empty() {
            return;
        }
        let pending =
            bridge.architecture_summaries(asked.clone(), CallOptions::with_cancel(token.clone()));
        let me = self.me.clone();
        let path = path.to_owned();
        let token = token.clone();
        self.spawn(async move {
            let result = pending.await;
            if token.is_cancelled() {
                return;
            }
            if let Some(store) = me.upgrade() {
                store.apply_folder_services(&path, &asked, result);
            }
        });
    }

    /// Puts the services of the repositories `asked` of the folder `path` into their rows: a
    /// line, or nothing found. A root the answer left out, and every root of a failed call,
    /// goes back to unknown (a failure is logged).
    fn apply_folder_services(
        &self,
        path: &str,
        asked: &[String],
        result: BridgeResult<Vec<ArchRootSummary>>,
    ) {
        let answers = match result {
            Ok(a) => a,
            Err(e) => {
                tracing::debug!(code = %e.code, "ui.store.folderServicesUnread");
                Vec::new()
            }
        };
        self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(path) else {
                return false;
            };
            let mut changed = false;
            for row in &mut r.rows {
                if !asked.contains(&row.repo.path) {
                    continue;
                }
                let next = answers
                    .iter()
                    .find(|a| a.root == row.repo.path)
                    .map_or(ServicesState::Unknown, |a| {
                        services_line(a).map_or(ServicesState::Nothing, ServicesState::Ready)
                    });
                let next = match (&row.services, next) {
                    // A line read before stays when a reload fails.
                    (ServicesState::Ready(_), ServicesState::Unknown) => continue,
                    (_, n) => n,
                };
                if row.services != next {
                    row.services = next;
                    changed = true;
                }
            }
            changed
        });
    }

    /// Puts the answer of a summary batch `asked` into the folder `path`'s rows: each one read
    /// or failed. A failed batch marks its rows failed with the reason.
    fn apply_folder_summaries(
        &self,
        path: &str,
        asked: &[String],
        result: BridgeResult<FolderRepoSummaries>,
    ) {
        self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(path) else {
                return false;
            };
            match result {
                Ok(answer) => {
                    for summary in answer.repos {
                        if let Some(row) = r.rows.iter_mut().find(|x| x.repo.path == summary.path) {
                            row.summary = SummaryState::Ready(summary);
                        }
                    }
                    for (p, why) in answer.failures {
                        if let Some(row) = r.rows.iter_mut().find(|x| x.repo.path == p) {
                            row.summary = SummaryState::Failed(why);
                        }
                    }
                    // A path the answer left out is asked again later.
                    for row in &mut r.rows {
                        if row.summary == SummaryState::Loading && asked.contains(&row.repo.path) {
                            row.summary = SummaryState::Pending;
                        }
                    }
                }
                Err(e) => {
                    let cancelled = e.code == "Cancelled";
                    for row in &mut r.rows {
                        if !asked.contains(&row.repo.path) {
                            continue;
                        }
                        if cancelled {
                            if row.summary == SummaryState::Loading {
                                row.summary = SummaryState::Pending;
                            }
                        } else {
                            row.summary = SummaryState::Failed(e.message.clone());
                        }
                    }
                }
            }
            true
        });
    }

    /// The list of the active folder tab shows its visible rows up to `last_index` (an index
    /// into [`visible_rows`]): the rows among them not read yet are read. Ignored while a scan
    /// runs (the summaries load when it ends).
    pub fn note_folder_rows_shown(&self, last_index: usize) {
        let s = self.state();
        let Some(path) = s.active_folder() else {
            return;
        };
        let Some(r) = s.folder_repos.get(path).filter(|r| !r.scanning()) else {
            return;
        };
        let paths: Vec<String> = visible_rows(r)
            .into_iter()
            .take(last_index.saturating_add(1))
            .filter_map(|i| r.rows.get(i))
            .filter(|row| !row.is_bare() && row.summary == SummaryState::Pending)
            .map(|row| row.repo.path.clone())
            .collect();
        self.request_folder_summaries(path, paths);
    }

    /// The folder home of `path` was shown again with a fresh summary (`refresh_folder_home`):
    /// a folder never scanned is scanned; otherwise it is scanned again when its scan is older
    /// than [`SCAN_STALE_MS`] or `folders_changed` (its top-level folder count changed), and
    /// its summaries reload when they are older than [`SUMMARIES_STALE_MS`]. A folder waiting
    /// to be asked, one being scanned and one the user stopped are not scanned.
    pub(super) fn refresh_folder_repos(&self, path: &str, folders_changed: bool) {
        let Some(r) = self.state().folder_repos.get(path).cloned() else {
            return;
        };
        let now = self.now_ms();
        let older = |at: Option<i64>, ms: i64| at.is_some_and(|t| now.saturating_sub(t) > ms);
        let rescan = match r.status {
            ScanStatus::Idle => true,
            ScanStatus::Done | ScanStatus::Failed(_) => {
                folders_changed || older(r.scanned_at_ms, SCAN_STALE_MS)
            }
            ScanStatus::Ask | ScanStatus::Scanning { .. } | ScanStatus::Stopped => false,
        };
        if rescan {
            self.scan_folder_repos(path);
            return;
        }
        let reload = matches!(r.status, ScanStatus::Done | ScanStatus::Stopped)
            && older(r.summaries_at_ms, SUMMARIES_STALE_MS);
        if reload {
            self.load_first_folder_summaries(path);
        }
    }

    /// The repository `repo_id` changed: its row is read again in every folder home that lists
    /// it (when a tab shows it).
    pub(super) fn folder_repo_changed(&self, repo_id: &str) {
        let s = self.state();
        let Some(path) = s
            .tabs
            .iter()
            .find(|t| t.repo_id.as_deref() == Some(repo_id))
            .and_then(|t| t.path.clone())
        else {
            return;
        };
        let folders: Vec<String> = s
            .folder_repos
            .iter()
            .filter(|(_, r)| r.row(&path).is_some_and(|row| !row.is_bare()))
            .map(|(folder, _)| folder.clone())
            .collect();
        for folder in folders {
            self.request_folder_summaries(&folder, vec![path.clone()]);
        }
    }

    // ------------------------------------------------------------------ filter, cursor, selection

    /// Edits the active folder tab's repositories with `f`.
    fn edit_folder_repos(&self, f: impl FnOnce(&mut FolderRepos)) {
        let Some(path) = self.state().active_folder().map(str::to_owned) else {
            return;
        };
        self.update(|s| {
            let Some(r) = s.folder_repos.get_mut(&path) else {
                return false;
            };
            let before = r.clone();
            f(r);
            *r != before
        });
    }

    /// The filter typed: it matches the relative path and the branch, ignoring case. When no
    /// scan of the folder runs, the first [`SUMMARY_FIRST`] rows it shows that are not bare and
    /// not read yet are read (rows beyond the first [`SUMMARY_FIRST`] may show in a short list
    /// that never scrolls).
    pub fn set_folder_repo_filter(&self, text: impl Into<String>) {
        let text = text.into();
        self.edit_folder_repos(|r| r.filter = text);
        self.note_folder_rows_shown(SUMMARY_FIRST - 1);
    }

    /// Up, Down, Home, End, Page Up or Page Down in the list, `page` rows to a page.
    pub fn move_folder_repo_cursor(&self, mv: ListMove, page: usize) {
        self.edit_folder_repos(|r| r.cursor = moved_cursor(r, mv, page));
    }

    /// Space or the check box: selects or unselects the row of `path`. A row that cannot be
    /// ticked ([`selectable`]: bare, or a tab shows it) is never selected.
    pub fn toggle_folder_repo(&self, path: &str) {
        let open = self.state().open_repo_paths().contains(path);
        self.edit_folder_repos(|r| {
            let Some(row) = r.row(path) else {
                return;
            };
            let can = selectable(row, open);
            if !r.selected.remove(path) && can {
                r.selected.insert(path.to_owned());
            }
        });
    }

    /// Ctrl+A: selects the visible rows that can be ticked (not bare, no tab shows them).
    pub fn select_all_folder_repos(&self) {
        let open = self.state().open_repo_paths();
        self.edit_folder_repos(|r| {
            r.selected = visible_rows(r)
                .into_iter()
                .filter_map(|i| r.rows.get(i))
                .filter(|row| selectable(row, open.contains(&row.repo.path)))
                .map(|row| row.repo.path.clone())
                .collect();
        });
    }

    /// Escape: selects nothing.
    pub fn clear_folder_repo_selection(&self) {
        self.edit_folder_repos(|r| r.selected.clear());
    }

    // ------------------------------------------------------------------ opening

    /// Enter or a click on a row: opens the repository at `path` in a new tab (or shows its
    /// tab). A bare repository has nothing to show: a toast says so.
    pub fn open_folder_repo(&self, path: &str) {
        let bare = self
            .state()
            .folder_repos
            .values()
            .filter_map(|r| r.row(path))
            .any(FolderRepoRow::is_bare);
        if bare {
            self.toast(BARE_NO_WORKING_FOLDER, ToastOptions::with_icon("info"));
            return;
        }
        self.spawn(self.open_repository(path));
    }

    /// The row menu's **Architecture**: opens the repository at `path` as
    /// [`open_folder_repo`](Self::open_folder_repo) does and, once its tab shows, shows its
    /// Architecture.
    pub fn open_folder_repo_architecture(&self, path: &str) {
        let bare = self
            .state()
            .folder_repos
            .values()
            .filter_map(|r| r.row(path))
            .any(FolderRepoRow::is_bare);
        if bare {
            self.toast(BARE_NO_WORKING_FOLDER, ToastOptions::with_icon("info"));
            return;
        }
        let opening = self.open_repository(path);
        let me = self.me.clone();
        let path = path.to_owned();
        self.spawn(async move {
            opening.await;
            let Some(store) = me.upgrade() else { return };
            let shown = store
                .state()
                .active_tab()
                .is_some_and(|t| t.kind == TabKind::Repo && t.path.as_deref() == Some(&path));
            if shown {
                store.show_architecture();
            }
        });
    }

    /// "Open selected" or "Open all" in the header: the selected rows that can be ticked
    /// ([`selected_paths`], what the button counts), or every visible row when none is
    /// ([`open_all_folder_repos`](Self::open_all_folder_repos) for the rules). When it ends, the
    /// rows a tab shows are unselected and the ones left out stay selected.
    pub fn open_folder_repos(&self) {
        let s = self.state();
        let Some(r) = s.active_folder_repos() else {
            return;
        };
        let selected = selected_paths(r, &s.open_repo_paths());
        let paths: Vec<String> = if selected.is_empty() {
            visible_rows(r)
                .into_iter()
                .filter_map(|i| r.rows.get(i))
                .filter(|row| !row.is_bare())
                .map(|row| row.repo.path.clone())
                .collect()
        } else {
            selected
        };
        self.open_many(paths);
    }

    /// "Open all repositories in this folder" (the palette): every row of the active folder
    /// tab, whatever the filter and the selection. Bare repositories and repositories that
    /// have a tab already are left out; above [`CONFIRM_ABOVE`] it asks first. A placeholder
    /// tab per repository appears at once after the other tabs (never more than
    /// [`SESSION_TABS_MAX`] tabs in all) and the folder tab stays active; the folders open one
    /// at a time, in order, and one toast says how many opened and which were left out.
    pub fn open_all_folder_repos(&self) {
        let s = self.state();
        let Some(r) = s.active_folder_repos() else {
            return;
        };
        let paths = r
            .rows
            .iter()
            .filter(|row| !row.is_bare())
            .map(|row| row.repo.path.clone())
            .collect();
        self.open_many(paths);
    }

    /// Opens the repositories at `paths` in background tabs, after asking when there are many.
    fn open_many(&self, paths: Vec<String>) {
        let s = self.state();
        let to_open = paths.iter().filter(|p| !has_tab(&s, p)).count();
        if to_open == 0 {
            if !paths.is_empty() {
                // Every one has a tab: nothing is left to open, so none stays selected.
                self.unselect_folder_repos(&paths);
                self.toast(ALL_OPEN_ALREADY, ToastOptions::with_icon("info"));
            }
            return;
        }
        if to_open > CONFIRM_ABOVE {
            let n = to_open;
            let run = self.callback(move |store| store.start_bulk_open(paths.clone()));
            self.confirm(Confirm {
                title: format!("Open {n} repositories in tabs?"),
                body: OPEN_MANY_BODY.to_owned(),
                lost: Vec::new(),
                label: "Open".to_owned(),
                danger: false,
                undoable: false,
                run,
                alternative: None,
            });
            return;
        }
        self.start_bulk_open(paths);
    }

    /// Adds a placeholder tab per folder of `paths` (as the session restore does, without
    /// changing the active tab) and queues them; starts opening unless a bulk open runs.
    fn start_bulk_open(&self, paths: Vec<String>) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let s = self.state();
        let mut wanted: Vec<String> = Vec::new();
        let mut shown: Vec<String> = Vec::new();
        for p in paths {
            if has_tab(&s, &p) {
                shown.push(p);
            } else if !wanted.contains(&p) {
                wanted.push(p);
            }
        }
        let room = SESSION_TABS_MAX.saturating_sub(s.tabs.len());
        let limited = wanted.len().saturating_sub(room);
        let jobs: Vec<(String, String)> = wanted
            .into_iter()
            .take(room)
            .map(|p| (format!("{RESTORE_REPO}{}", self.next_seq()), p))
            .collect();
        let tabs: Vec<Tab> = jobs
            .iter()
            .map(|(id, path)| Tab {
                id: id.clone(),
                name: folder_name(path).to_owned(),
                kind: TabKind::Loading,
                path: Some(path.clone()),
                repo_id: None,
            })
            .collect();
        if !tabs.is_empty() {
            self.update_with_inner(|s, inner| {
                for tab in tabs {
                    inner.slices.insert(tab.id.clone(), empty_slice());
                    s.tabs.push(tab);
                }
                true
            });
        }
        let start = {
            let mut inner = self.inner();
            let bulk = &mut inner.bulk_open;
            bulk.queue.extend(jobs);
            bulk.limited += limited;
            bulk.shown.extend(shown);
            let start = !bulk.running;
            bulk.running = true;
            start
        };
        if start {
            self.spawn(self.run_bulk_open(bridge));
        }
    }

    /// Opens the queued folders one at a time, in order, then says what happened.
    fn run_bulk_open(&self, bridge: Arc<dyn GitBridge>) -> BoxFuture<'static, ()> {
        let me = self.me.clone();
        Box::pin(async move {
            loop {
                let Some(store) = me.upgrade() else { return };
                // Taken under one lock: a bulk open asked for meanwhile either joins this queue
                // or finds it ended and starts its own.
                let next = {
                    let mut inner = store.inner();
                    match inner.bulk_open.queue.pop_front() {
                        Some(job) => Ok(job),
                        None => Err(std::mem::take(&mut inner.bulk_open)),
                    }
                };
                let (id, path) = match next {
                    Ok(job) => job,
                    Err(done) => {
                        store.finish_bulk_open(&done);
                        return;
                    }
                };
                // Closed before its turn: not opened.
                if !store.state().tabs.iter().any(|t| t.id == id) {
                    continue;
                }
                let asked = store.next_seq();
                let pending = bridge.open(path.clone(), store.call_options());
                drop(store);
                let result = pending.await;
                let Some(store) = me.upgrade() else { return };
                store.bulk_opened(&id, &path, asked, result);
            }
        })
    }

    /// The folder `path` of the placeholder `id` opened (or failed).
    fn bulk_opened(&self, id: &str, path: &str, asked: u64, result: BridgeResult<RepoSnapshot>) {
        let failed = |store: &AppStore, why: String| {
            store.remove_restored_tab(id);
            store
                .inner()
                .bulk_open
                .failures
                .push((folder_name(path).to_owned(), why));
        };
        let snap = match result {
            Ok(snap) => snap,
            Err(e) => {
                tracing::debug!(code = %e.code, "ui.store.openFailed");
                failed(self, bulk_open_reason(&e.code, &e.message));
                return;
            }
        };
        let tab_id = format!("repo:{}", snap.repo_id);
        let already = self
            .state()
            .tabs
            .iter()
            .any(|t| t.repo_id.as_deref() == Some(snap.repo_id.as_str()) || t.id == tab_id);
        if already {
            failed(self, OPEN_ALREADY.to_owned());
            return;
        }
        if self.fill_repo_placeholder(id, None, &snap, asked) {
            let mut inner = self.inner();
            inner.bulk_open.opened += 1;
            inner.bulk_open.shown.push(path.to_owned());
        }
    }

    /// Unselects the rows of `paths` in every folder home (a tab shows them now).
    fn unselect_folder_repos(&self, paths: &[String]) {
        self.update(|s| {
            let mut changed = false;
            for r in s.folder_repos.values_mut() {
                for p in paths {
                    changed |= r.selected.remove(p);
                }
            }
            changed
        });
    }

    /// The end of a bulk open: the rows it opened are unselected (the open button reads
    /// "Open all" again once all of them were), one toast, and the recent list reloaded once.
    fn finish_bulk_open(&self, done: &BulkOpen) {
        self.unselect_folder_repos(&done.shown);
        let (msg, fix) =
            bulk_open_notice(done.opened, &done.failures, done.limited, SESSION_TABS_MAX);
        let mut options = ToastOptions::with_icon(if fix.is_some() {
            "warning"
        } else {
            "check_circle"
        });
        options.fix = fix;
        self.toast(msg, options);
        self.spawn(self.load_recents());
    }

    /// "Open in terminal" in a row's menu.
    pub fn open_folder_repo_terminal(&self, path: &str) {
        if let Some(bridge) = self.deps.bridge.clone() {
            self.open_terminal_at(path.to_owned(), &bridge);
        }
    }

    /// "Copy path" in a row's menu.
    pub fn copy_folder_repo_path(&self, path: &str) {
        self.copy_text(path, path);
    }
}
