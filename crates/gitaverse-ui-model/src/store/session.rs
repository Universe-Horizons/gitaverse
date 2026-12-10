//! Reopening where you left off (Rust addition, F-020): the store captures the session (tabs,
//! active tab, per-tab views, layout, window), saves it half a second after a change and on quit
//! ([`AppStore::flush_session`]), and restores it in [`AppStore::start`].
//!
//! Restoring puts every saved tab in the strip at once: start tabs, the demo and the demo's
//! sketchbook directly; repository, folder and Imagination tabs as placeholders (loading tabs
//! with their final names). Their folders are then opened one at a time, the active tab's
//! first. A folder that is gone is skipped and one notice names every tab that was not
//! reopened. Nothing is saved while restoring; when it ends, what differs from the session read
//! (command-line folders, tabs that changed kind or were not reopened) is saved.

use std::collections::HashSet;
use std::time::Duration;

use gitaverse_kernel::{BoxFuture, CallOptions};

use super::slice::{Slice, demo_slice, demo_tab, empty_slice, reselect, start_tab};
use super::{AppStore, Inner, ready};
use crate::bridge::{BridgeResult, RepoSnapshot};
use crate::init::{
    FOLDER_TAB_PREFIX, FolderHome, FolderSummary, folder_tab_id, is_filesystem_root,
};
use crate::session::{
    ImaginationTabState, RepoTabState, SESSION_SAVE_DELAY_MS, SESSION_TABS_MAX, SessionLayout,
    SessionOptions, SessionState, SessionTab, SessionTabKind, WindowGeometry,
};
use crate::state::{
    AppState, FileSource, IMAGINATION_TITLE_SUFFIX, SelectedFile, Selection, Tab, TabKind,
    ToastOptions, folder_name,
};
use crate::types::FileStatus;

/// The id prefix of a restore placeholder of a repository or folder tab.
pub(super) const RESTORE_REPO: &str = "restore:repo:";
/// The id prefix of a restore placeholder of an Imagination tab.
const RESTORE_IMAGINATION: &str = "restore:imagination:";
/// The demo tab's id.
const DEMO_TAB: &str = "demo";

/// Where the session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SessionPhase {
    /// Not started yet.
    #[default]
    Idle,
    /// Neither restored nor saved (no bridge, or turned off).
    Disabled,
    /// The saved tabs are being reopened: nothing is saved.
    Restoring,
    /// Changes are saved.
    Ready,
}

/// Why a saved tab was not reopened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Missing {
    /// Its folder no longer exists.
    NotFound,
    /// Its folder could not be opened.
    Failed,
}

/// The restore running: the placeholders not resolved yet and the tabs not reopened.
#[derive(Debug, Default)]
pub(super) struct RestoreRun {
    placeholders: Vec<(String, SessionTab)>,
    missing: Vec<(String, Missing)>,
}

/// A folder of the saved tabs to open: `repo` when a repository or folder tab shows it (else
/// only an Imagination tab does).
#[derive(Debug, Clone)]
pub(super) struct PathJob {
    path: String,
    repo: bool,
}

/// The folders to open: the active tab's first, then the others in tab order.
#[derive(Debug, Default)]
pub(super) struct RestorePlan {
    pub(super) first: Option<PathJob>,
    pub(super) rest: Vec<PathJob>,
}

fn is_gone(code: &str) -> bool {
    code == "NotFound" || code == "NotADirectory"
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

/// The notice of the tabs that were not reopened.
fn missing_notice(missing: &[(String, Missing)]) -> String {
    let n = missing.len();
    let head = if n == 1 {
        "1 tab was not reopened".to_owned()
    } else {
        format!("{n} tabs were not reopened")
    };
    let all = |reason: Missing| missing.iter().all(|(_, r)| *r == reason);
    if all(Missing::NotFound) || all(Missing::Failed) {
        let names: Vec<String> = missing.iter().map(|(name, _)| name.clone()).collect();
        let why = match (all(Missing::NotFound), n == 1) {
            (true, true) => "Its folder no longer exists.",
            (true, false) => "Their folders no longer exist.",
            (false, true) => "It could not be opened.",
            (false, false) => "They could not be opened.",
        };
        return format!("{head}: {}. {why}", join_names(&names));
    }
    let names: Vec<String> = missing
        .iter()
        .map(|(name, reason)| match reason {
            Missing::NotFound => format!("{name} (folder not found)"),
            Missing::Failed => format!("{name} (could not be opened)"),
        })
        .collect();
    format!("{head}: {}.", join_names(&names))
}

/// The view of the repository tab at index `i` of `s`: the active tab's from `s`, the others'
/// from their saved slices.
fn repo_state(s: &AppState, inner: &Inner, i: usize, tab: &Tab) -> Option<RepoTabState> {
    if i == s.active {
        return Some(RepoTabState {
            selection: s.sel.commit_id().map(str::to_owned),
            file: s.sel_file.clone(),
            board: s.analysis.board,
            summary: s.summary.clone(),
            description: s.desc.clone(),
            amend: s.amend,
            search: s.search.clone(),
        });
    }
    let slice = inner.slices.get(&tab.id)?;
    Some(RepoTabState {
        selection: slice.sel.commit_id().map(str::to_owned),
        file: slice.sel_file.clone(),
        board: slice.analysis.board,
        summary: slice.summary.clone(),
        description: slice.desc.clone(),
        amend: slice.amend,
        search: slice.search.clone(),
    })
}

/// The session of `s` and the store's private state.
fn capture_of(s: &AppState, inner: &Inner) -> SessionState {
    let mut tabs: Vec<SessionTab> = Vec::new();
    let mut active = None;
    let mut seen = HashSet::new();
    for (i, t) in s.tabs.iter().enumerate() {
        let kind = match t.kind {
            TabKind::Repo if t.id == DEMO_TAB => SessionTabKind::Demo,
            TabKind::Repo if t.path.is_some() => SessionTabKind::Repo,
            TabKind::Folder if t.path.is_some() => SessionTabKind::Folder,
            TabKind::Imagination => SessionTabKind::Imagination,
            TabKind::Start => SessionTabKind::Start,
            // Loading tabs (and restore placeholders) are not saved.
            TabKind::Repo | TabKind::Folder | TabKind::Loading => continue,
        };
        let path = match kind {
            SessionTabKind::Start | SessionTabKind::Demo => None,
            _ => t.path.clone(),
        };
        if kind != SessionTabKind::Start && !seen.insert((kind, path.clone())) {
            continue;
        }
        if i <= s.active {
            active = Some(tabs.len());
        }
        let repo = if kind == SessionTabKind::Repo {
            repo_state(s, inner, i, t)
        } else {
            None
        };
        let imagination = if kind == SessionTabKind::Imagination {
            inner.tab_views.get(&t.id).cloned()
        } else {
            None
        };
        tabs.push(SessionTab {
            kind,
            path,
            alias: None,
            repo,
            imagination,
        });
    }
    if active.is_none() && !tabs.is_empty() {
        active = Some(0);
    }
    if tabs.len() > SESSION_TABS_MAX {
        let a = active.unwrap_or(0);
        if a < SESSION_TABS_MAX {
            tabs.truncate(SESSION_TABS_MAX);
        } else {
            let kept = tabs.get(a).cloned();
            tabs.truncate(SESSION_TABS_MAX - 1);
            tabs.extend(kept);
            active = Some(tabs.len() - 1);
        }
    }
    SessionState {
        tabs,
        active,
        layout: SessionLayout::of(s),
        window: inner.window_geometry.clone(),
    }
}

/// Puts a repository tab's saved view into `slice`, already holding the repository's
/// snapshot: a commit that is gone selects the working changes, and a file that is gone is
/// replaced as a refresh would (the first working-copy file, or the commit's first file once
/// its details load).
fn apply_repo_view(slice: &mut Slice, v: &RepoTabState) {
    let known = |id: &str| {
        slice.commits.iter().any(|c| c.id == id)
            || slice
                .folds
                .iter()
                .any(|f| f.commits.iter().any(|c| c.id == id))
    };
    slice.sel = match &v.selection {
        Some(id) if known(id) => Selection::Commit(id.clone()),
        _ => Selection::Wip,
    };
    let saved = v.file.clone().map(|f| match f.src {
        FileSource::Wip => {
            let s = slice.wip.iter().find(|w| w.p == f.p).map_or(f.s, |w| w.s);
            SelectedFile { s, ..f }
        }
        // Its status is read again when the commit's details load.
        FileSource::Commit => SelectedFile {
            s: FileStatus::Modified,
            area: None,
            ..f
        },
    });
    slice.sel_file = match (saved, &slice.sel) {
        (Some(f), Selection::Commit(_)) if f.src == FileSource::Commit => Some(f),
        (saved, sel) => reselect(saved, sel, &slice.wip),
    };
    slice.analysis.board = v.board;
    slice.summary.clone_from(&v.summary);
    slice.desc.clone_from(&v.description);
    slice.amend = v.amend;
    slice.search.clone_from(&v.search);
}

impl AppStore {
    // ------------------------------------------------------------------ options and inputs

    /// Turns restoring and saving the session on or off (the desktop calls it before
    /// [`start`](Self::start); both are on by default). Both off: the session is neither read
    /// nor written.
    pub fn set_session_options(&self, o: SessionOptions) {
        let mut inner = self.inner();
        inner.session_options = o;
        if !o.restore && !o.save {
            inner.session = SessionPhase::Disabled;
        }
    }

    /// Applies a saved layout before the window opens (its first frame then has the saved theme
    /// and panels); the layout the session loads later is not applied over it.
    pub fn preload_layout(&self, layout: &SessionLayout) {
        self.inner().layout_preloaded = true;
        self.update(|s| {
            let before = SessionLayout::of(s);
            layout.apply(s);
            SessionLayout::of(s) != before
        });
    }

    /// The window's bounds changed: kept for the next save (no re-render).
    pub fn set_window_geometry(&self, g: WindowGeometry) {
        let changed = {
            let mut inner = self.inner();
            if inner.window_geometry.as_ref() == Some(&g) {
                false
            } else {
                inner.window_geometry = Some(g);
                true
            }
        };
        if changed {
            self.session_touched();
        }
    }

    /// The window's bounds as last reported (or restored).
    pub fn window_geometry(&self) -> Option<WindowGeometry> {
        self.inner().window_geometry.clone()
    }

    /// The Imagination tab `tab_id` shows `view` now: kept for the next save (no re-render;
    /// zoom and pan change often).
    pub fn note_tab_view(&self, tab_id: &str, view: ImaginationTabState) {
        let changed = {
            let mut inner = self.inner();
            if inner.tab_views.get(tab_id) == Some(&view) {
                false
            } else {
                inner.tab_views.insert(tab_id.to_owned(), view);
                true
            }
        };
        if changed {
            self.session_touched();
        }
    }

    /// Forgets what the Imagination tab `tab_id` showed (its tab closed: reopening it starts in
    /// the gallery).
    pub fn forget_tab_view(&self, tab_id: &str) {
        let forgot = self.inner().tab_views.remove(tab_id).is_some();
        if forgot {
            self.session_touched();
        }
    }

    /// What the Imagination tab `tab_id` showed (restored or last reported): the window opens
    /// a restored tab's drawing, page and view with it.
    pub fn tab_view(&self, tab_id: &str) -> Option<ImaginationTabState> {
        self.inner().tab_views.get(tab_id).cloned()
    }

    // ------------------------------------------------------------------ saving

    /// The session as it is now.
    pub fn capture_session(&self) -> SessionState {
        let s = self.state();
        let inner = self.inner();
        capture_of(&s, &inner)
    }

    /// Something that may be saved changed: arms the save timer unless one is armed (a
    /// throttle: changes until it fires are saved with it).
    pub(super) fn session_touched(&self) {
        {
            let mut inner = self.inner();
            if inner.session != SessionPhase::Ready
                || !inner.session_options.save
                || inner.disposed
                || self.deps.bridge.is_none()
            {
                return;
            }
            if inner.saving {
                inner.save_again = true;
                return;
            }
            if inner.save_armed {
                return;
            }
            inner.save_armed = true;
        }
        let me = self.me.clone();
        let release = self.deps.clock.set_timeout(
            Duration::from_millis(SESSION_SAVE_DELAY_MS),
            Box::new(move || {
                if let Some(store) = me.upgrade() {
                    store.save_session_now();
                }
            }),
        );
        let stale = {
            let mut inner = self.inner();
            if inner.save_armed && !inner.disposed {
                inner.save_timer.replace(release)
            } else {
                // It fired already, or the store was disposed.
                Some(release)
            }
        };
        drop(stale);
    }

    /// The save timer fired.
    fn save_session_now(&self) {
        let timer = {
            let mut inner = self.inner();
            inner.save_armed = false;
            inner.save_timer.take()
        };
        drop(timer);
        if let Some(save) = self.save_if_changed(false) {
            self.spawn(save);
        }
    }

    /// Saves the session when it differs from the one saved last; `None` when there is nothing
    /// to save (or a save runs and `flush` is false: it saves again when done).
    fn save_if_changed(&self, flush: bool) -> Option<BoxFuture<'static, ()>> {
        let bridge = self.deps.bridge.clone()?;
        let captured = self.capture_session();
        let previous = {
            let mut inner = self.inner();
            if inner.session != SessionPhase::Ready || !inner.session_options.save {
                return None;
            }
            if inner.saving && !flush {
                inner.save_again = true;
                return None;
            }
            if inner.last_saved.as_ref() == Some(&captured) {
                return None;
            }
            inner.saving = true;
            inner.last_saved.clone()
        };
        // Not the root token: quitting cancels it, and the session is saved on quit.
        let pending = bridge.save_session(captured.clone(), previous, CallOptions::default());
        let me = self.me.clone();
        Some(Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            let again = {
                let mut inner = store.inner();
                inner.saving = false;
                match result {
                    Ok(()) => inner.last_saved = Some(captured),
                    // The next change tries again.
                    Err(e) => tracing::debug!(code = %e.code, "ui.store.sessionSaveFailed"),
                }
                std::mem::take(&mut inner.save_again)
            };
            if again {
                store.session_touched();
            }
        }))
    }

    /// Saves the session now if it changed since it was saved last (on quit). Resolves when it
    /// is written, at once when there is nothing to save, the session is off or it is still
    /// being restored (a half-restored session never replaces the saved one).
    pub fn flush_session(&self) -> BoxFuture<'static, ()> {
        let timer = {
            let mut inner = self.inner();
            inner.save_armed = false;
            inner.save_timer.take()
        };
        drop(timer);
        self.save_if_changed(true).unwrap_or_else(|| ready(()))
    }

    // ------------------------------------------------------------------ restoring

    /// Starts loading the saved session when restoring is on (the start of
    /// [`start`](Self::start)).
    pub(super) fn begin_session(
        &self,
        bridge: &std::sync::Arc<dyn crate::bridge::GitBridge>,
    ) -> Option<BoxFuture<'static, BridgeResult<Option<SessionState>>>> {
        {
            let mut inner = self.inner();
            if inner.session == SessionPhase::Disabled || !inner.session_options.restore {
                return None;
            }
            inner.session = SessionPhase::Restoring;
        }
        Some(bridge.load_session(self.call_options()))
    }

    /// Puts the saved tabs in the strip (placeholders for the folders still to open) and
    /// returns the folders to open.
    pub(super) fn begin_restore(
        &self,
        loaded: Option<BridgeResult<Option<SessionState>>>,
    ) -> RestorePlan {
        // What was read is what is saved: once the restore ends, a session that differs from
        // it (a command-line folder, a tab that changed kind, a tab not reopened, the window's
        // bounds) is written; one that does not writes nothing.
        self.inner().last_saved = match &loaded {
            Some(Ok(Some(session))) => Some(session.clone()),
            _ => None,
        };
        let session = match loaded {
            Some(Ok(Some(session))) => session,
            Some(Err(e)) => {
                tracing::debug!(code = %e.code, "ui.store.sessionLoadFailed");
                return RestorePlan::default();
            }
            Some(Ok(None)) | None => return RestorePlan::default(),
        };
        let preloaded = {
            let mut inner = self.inner();
            if inner.window_geometry.is_none() {
                inner.window_geometry.clone_from(&session.window);
            }
            inner.layout_preloaded
        };
        if !preloaded {
            self.update(|s| {
                session.layout.apply(s);
                true
            });
        }

        let mut tabs: Vec<(Tab, Slice)> = Vec::new();
        let mut placeholders: Vec<(String, SessionTab)> = Vec::new();
        let mut views: Vec<(String, ImaginationTabState)> = Vec::new();
        let mut seen = HashSet::new();
        // The saved index of each tab put in the strip, to find the active one.
        let mut saved_index = Vec::new();
        for (k, st) in session.tabs.iter().take(SESSION_TABS_MAX).enumerate() {
            let path = st.path.clone().filter(|p| !p.is_empty());
            if st.kind != SessionTabKind::Start && !seen.insert((st.kind, path.clone())) {
                continue;
            }
            let entry = match (st.kind, path) {
                (SessionTabKind::Start, _) => (
                    start_tab(format!("start:{}", self.next_seq())),
                    empty_slice(),
                ),
                (SessionTabKind::Demo, _) => (demo_tab(), demo_slice()),
                (SessionTabKind::Imagination, None) => {
                    let demo = demo_tab();
                    let id = crate::state::imagination_tab_id(&demo);
                    if let Some(v) = &st.imagination {
                        views.push((id.clone(), v.clone()));
                    }
                    let tab = Tab {
                        id,
                        name: format!("{}{IMAGINATION_TITLE_SUFFIX}", demo.name),
                        kind: TabKind::Imagination,
                        path: None,
                        repo_id: None,
                    };
                    (tab, empty_slice())
                }
                (SessionTabKind::Repo | SessionTabKind::Folder, None) => continue,
                (SessionTabKind::Repo | SessionTabKind::Folder, Some(path)) => {
                    let id = format!("{RESTORE_REPO}{}", self.next_seq());
                    placeholders.push((id.clone(), st.clone()));
                    let tab = Tab {
                        id,
                        name: folder_name(&path).to_owned(),
                        kind: TabKind::Loading,
                        path: Some(path),
                        repo_id: None,
                    };
                    (tab, empty_slice())
                }
                (SessionTabKind::Imagination, Some(path)) => {
                    let id = format!("{RESTORE_IMAGINATION}{}", self.next_seq());
                    placeholders.push((id.clone(), st.clone()));
                    if let Some(v) = &st.imagination {
                        views.push((format!("imagination:{path}"), v.clone()));
                    }
                    let tab = Tab {
                        id,
                        name: format!("{}{IMAGINATION_TITLE_SUFFIX}", folder_name(&path)),
                        kind: TabKind::Loading,
                        path: Some(path),
                        repo_id: None,
                    };
                    (tab, empty_slice())
                }
            };
            tabs.push(entry);
            saved_index.push(k);
        }
        if tabs.is_empty() {
            return RestorePlan::default();
        }
        let wanted = session.active.unwrap_or(0);
        // The tab at the saved active index, or the nearest one before it.
        let active = saved_index
            .iter()
            .rposition(|k| *k <= wanted)
            .unwrap_or(0)
            .min(tabs.len() - 1);
        let active_id = tabs.get(active).map(|(t, _)| t.id.clone());

        let mut pending = Some(tabs);
        self.update_with_inner(|s, inner| {
            let Some(tabs) = pending.take() else {
                return false;
            };
            let replace =
                s.tabs.len() == 1 && s.tabs.first().is_some_and(|t| t.kind == TabKind::Start);
            if replace {
                inner.slices.clear();
                s.tabs.clear();
                for (i, (tab, slice)) in tabs.into_iter().enumerate() {
                    if i == active {
                        slice.put(s);
                    } else {
                        inner.slices.insert(tab.id.clone(), slice);
                    }
                    s.tabs.push(tab);
                }
                s.active = active;
            } else {
                for (tab, slice) in tabs {
                    inner.slices.insert(tab.id.clone(), slice);
                    s.tabs.push(tab);
                }
            }
            inner.tab_views.extend(views.drain(..));
            true
        });

        // The folders to open, the active tab's first.
        let mut order: Vec<PathJob> = Vec::new();
        let first_path = placeholders
            .iter()
            .find(|(id, _)| Some(id) == active_id.as_ref())
            .and_then(|(_, st)| st.path.clone());
        for (_, st) in &placeholders {
            let Some(path) = st.path.clone() else {
                continue;
            };
            let repo = matches!(st.kind, SessionTabKind::Repo | SessionTabKind::Folder);
            match order.iter_mut().find(|j| j.path == path) {
                Some(job) => job.repo |= repo,
                None => order.push(PathJob { path, repo }),
            }
        }
        let first = first_path
            .and_then(|p| order.iter().position(|j| j.path == p))
            .map(|i| order.remove(i));
        self.inner().restore = Some(RestoreRun {
            placeholders,
            missing: Vec::new(),
        });
        RestorePlan { first, rest: order }
    }

    /// Opens one folder of the saved tabs and fills its placeholders.
    pub(super) fn resolve_restored(&self, job: PathJob) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        let me = self.me.clone();
        let opts = self.call_options();
        let asked = self.next_seq();
        Box::pin(async move {
            let path = job.path;
            if !job.repo {
                let summary = bridge.folder_summary(path.clone(), opts).await;
                let Some(store) = me.upgrade() else { return };
                match summary {
                    Ok(summary) => store.fill_imaginations(&path, None, Some(summary.has_git)),
                    Err(e) if is_gone(&e.code) => store.restored_missing(&path, Missing::NotFound),
                    // Whether it has git is unknown: its history says so if it cannot load.
                    Err(_) => store.fill_imaginations(&path, None, None),
                }
                return;
            }
            let opened = bridge.open(path.clone(), opts.clone()).await;
            let not_repo = match opened {
                Ok(snap) => {
                    if let Some(store) = me.upgrade() {
                        store.restored_repo(&path, &snap, asked);
                    }
                    return;
                }
                Err(e) => e.code == "NotARepository",
            };
            let summary = bridge.folder_summary(path.clone(), opts).await;
            let Some(store) = me.upgrade() else { return };
            match summary {
                Err(e) if is_gone(&e.code) => store.restored_missing(&path, Missing::NotFound),
                Ok(summary) if not_repo => store.restored_folder(&path, Some(summary)),
                Err(_) if not_repo => store.restored_folder(&path, None),
                _ => store.restored_missing(&path, Missing::Failed),
            }
        })
    }

    /// Takes the placeholders of `path` whose kinds `want` accepts.
    fn take_placeholders(
        &self,
        path: &str,
        want: impl Fn(SessionTabKind) -> bool,
    ) -> Vec<(String, SessionTab)> {
        let mut inner = self.inner();
        let Some(run) = inner.restore.as_mut() else {
            return Vec::new();
        };
        let (taken, kept) = std::mem::take(&mut run.placeholders)
            .into_iter()
            .partition(|(_, st)| st.path.as_deref() == Some(path) && want(st.kind));
        run.placeholders = kept;
        taken
    }

    fn repo_kind(kind: SessionTabKind) -> bool {
        matches!(kind, SessionTabKind::Repo | SessionTabKind::Folder)
    }

    /// The repository at `path` opened (also a saved folder that became a repository).
    fn restored_repo(&self, path: &str, snap: &RepoSnapshot, asked: u64) {
        let placeholders = self.take_placeholders(path, Self::repo_kind);
        let repo_id = snap.repo_id.clone();
        let id = format!("repo:{repo_id}");
        self.set(|s| {
            s.no_git.remove(path);
            s.folder_homes.remove(path);
        });
        self.forget_folder_repos(path);
        let already = self
            .state()
            .tabs
            .iter()
            .any(|t| t.repo_id.as_deref() == Some(repo_id.as_str()) || t.id == id);
        // Two saved spellings of one repository, or opened meanwhile: the extra placeholders go
        // (the session is the open tab's).
        let mut placeholders = placeholders.into_iter();
        let first = if already { None } else { placeholders.next() };
        for (extra, _) in placeholders {
            self.remove_restored_tab(&extra);
        }
        if let Some((placeholder, saved)) = first {
            self.fill_repo_placeholder(&placeholder, saved.repo.as_ref(), snap, asked);
        }
        self.fill_imaginations(path, Some(&snap.name), Some(true));
    }

    /// Puts the repository of `snap`, read from a request made at sequence `asked`, in the
    /// place of the placeholder tab `placeholder` with the saved view `view`, without changing
    /// which tab is active. A background tab loads its diff and line counts when first shown.
    /// Returns false when the placeholder is gone (closed meanwhile): the repository's session
    /// is closed. Also used by the bulk open of a folder home's repositories.
    pub(super) fn fill_repo_placeholder(
        &self,
        placeholder: &str,
        view: Option<&RepoTabState>,
        snap: &RepoSnapshot,
        asked: u64,
    ) -> bool {
        let repo_id = snap.repo_id.clone();
        let id = format!("repo:{repo_id}");
        let authors = snap.authors.clone();
        self.set(|s| s.authors.extend(authors));
        let mut slice = empty_slice();
        slice.apply_snapshot(snap);
        "not yet".clone_into(&mut slice.last_fetch);
        if let Some(view) = view {
            apply_repo_view(&mut slice, view);
        }
        let tab = Tab {
            id: id.clone(),
            name: snap.name.clone(),
            kind: TabKind::Repo,
            path: Some(snap.path.clone()),
            repo_id: Some(repo_id.clone()),
        };
        let Some(active) = self.fill_restored_tab(placeholder, tab, slice) else {
            // Closed while it opened: its late result is dropped.
            if let Some(bridge) = self.deps.bridge.clone() {
                self.spawn(bridge.close(repo_id, self.call_options()));
            }
            return false;
        };
        if active {
            let remote = snap
                .remotes
                .first()
                .map_or_else(|| "origin".to_owned(), |r| r.remote.clone());
            self.set(|s| s.push_remote = remote);
        } else {
            self.inner().restored_unshown.insert(id);
        }
        self.after_repo_shown(&repo_id, asked, snap.generations, active, false);
        if active {
            self.restored_view_loads();
        }
        true
    }

    /// The folder at `path` has no git (a saved folder, or a repository that lost its `.git`):
    /// its folder tab, without the home-folder question (asked when it was first opened).
    fn restored_folder(&self, path: &str, summary: Option<FolderSummary>) {
        let placeholders = self.take_placeholders(path, Self::repo_kind);
        let id = folder_tab_id(path);
        let ask = summary.as_ref().is_some_and(|s| s.home) || is_filesystem_root(path);
        let error = summary
            .is_none()
            .then(|| "Could not read this folder.".to_owned());
        self.set(|s| {
            s.no_git.insert(path.to_owned());
            s.folder_homes
                .insert(path.to_owned(), FolderHome { summary, error });
        });
        let already = self.state().tabs.iter().any(|t| t.id == id);
        let mut placeholders = placeholders.into_iter();
        let first = if already { None } else { placeholders.next() };
        for (extra, _) in placeholders {
            self.remove_restored_tab(&extra);
        }
        if already || first.is_some() {
            self.ensure_folder_repos(path, ask);
        }
        if let Some((placeholder, _)) = first {
            let tab = Tab {
                id,
                name: folder_name(path).to_owned(),
                kind: TabKind::Folder,
                path: Some(path.to_owned()),
                repo_id: None,
            };
            // The active tab is scanned now; a background one when it is first shown.
            if self.fill_restored_tab(&placeholder, tab, empty_slice()) == Some(true) {
                self.scan_folder_repos_if_idle(path);
            }
        }
        self.fill_imaginations(path, None, Some(false));
    }

    /// Turns the Imagination placeholders of `path` into Imagination tabs, named after `name`
    /// (the repository's) or the folder. `has_git` false marks the folder as having no history.
    fn fill_imaginations(&self, path: &str, name: Option<&str>, has_git: Option<bool>) {
        if has_git == Some(false) {
            self.set(|s| {
                s.no_git.insert(path.to_owned());
            });
        }
        let id = format!("imagination:{path}");
        let base = name.unwrap_or_else(|| folder_name(path)).to_owned();
        for (placeholder, _) in self.take_placeholders(path, |k| k == SessionTabKind::Imagination) {
            if self.state().tabs.iter().any(|t| t.id == id) {
                self.remove_restored_tab(&placeholder);
                continue;
            }
            let tab = Tab {
                id: id.clone(),
                name: format!("{base}{IMAGINATION_TITLE_SUFFIX}"),
                kind: TabKind::Imagination,
                path: Some(path.to_owned()),
                repo_id: None,
            };
            self.fill_restored_tab(&placeholder, tab, empty_slice());
        }
    }

    /// The folder at `path` could not be reopened: its tabs are noted for the notice and
    /// removed.
    fn restored_missing(&self, path: &str, reason: Missing) {
        let placeholders = self.take_placeholders(path, |_| true);
        let s = self.state();
        let names: Vec<String> = placeholders
            .iter()
            .filter_map(|(id, _)| s.tabs.iter().find(|t| &t.id == id))
            .map(|t| t.name.clone())
            .collect();
        if let Some(run) = self.inner().restore.as_mut() {
            run.missing
                .extend(names.into_iter().map(|name| (name, reason)));
        }
        for (id, _) in placeholders {
            self.remove_restored_tab(&id);
        }
    }

    /// Puts `tab` with `slice` in the place of the placeholder `old` without changing which tab
    /// is active. Returns whether it is the active tab; `None` when the placeholder is gone (the
    /// user closed it meanwhile).
    pub(super) fn fill_restored_tab(&self, old: &str, tab: Tab, slice: Slice) -> Option<bool> {
        let mut pending = Some((tab, slice));
        let mut result = None;
        self.update_with_inner(|s, inner| {
            let Some(i) = s.tabs.iter().position(|t| t.id == old) else {
                return false;
            };
            let Some((tab, slice)) = pending.take() else {
                return false;
            };
            inner.slices.remove(old);
            let active = i == s.active;
            let id = tab.id.clone();
            if let Some(t) = s.tabs.get_mut(i) {
                *t = tab;
            }
            if active {
                slice.put(s);
            } else {
                inner.slices.insert(id, slice);
            }
            result = Some(active);
            true
        });
        result
    }

    /// Removes the placeholder `id` (its folder could not be reopened, or its tab is open
    /// already). The active tab moves on as when closing a tab; no session is closed. An empty
    /// strip gets a start tab.
    pub(super) fn remove_restored_tab(&self, id: &str) {
        let start = format!("start:{}", self.next_seq());
        let mut shown = None;
        self.update_with_inner(|s, inner| {
            let Some(i) = s.tabs.iter().position(|t| t.id == id) else {
                return false;
            };
            inner.slices.remove(id);
            if s.tabs.len() == 1 {
                s.tabs = vec![start_tab(start)];
                s.active = 0;
                empty_slice().put(s);
                return true;
            }
            if i == s.active {
                let next = if i + 1 < s.tabs.len() { i + 1 } else { i - 1 };
                let restored = s.tabs.get(next).and_then(|t| inner.slices.remove(&t.id));
                shown = s.tabs.get(next).map(|t| t.id.clone());
                s.tabs.remove(i);
                s.active = if next > i { i } else { next };
                if let Some(restored) = restored {
                    restored.put(s);
                }
                return true;
            }
            s.tabs.remove(i);
            if s.active > i {
                s.active -= 1;
            }
            true
        });
        if let Some(shown) = shown {
            self.first_show(&shown);
        }
    }

    /// A restored repository tab shown for the first time loads its diff, line counts and
    /// commit details; a folder tab whose folder was never scanned (a restored one) is scanned.
    pub(super) fn first_show(&self, tab_id: &str) {
        if self.inner().restored_unshown.remove(tab_id) {
            self.restored_view_loads();
        }
        if let Some(path) = tab_id.strip_prefix(FOLDER_TAB_PREFIX) {
            self.scan_folder_repos_if_idle(path);
        }
    }

    /// The loads of a restored repository tab that just became visible: the selected commit's
    /// details, the diff, the working copy's line counts, the boards' target, the scroll.
    fn restored_view_loads(&self) {
        let s = self.state();
        if let Selection::Commit(id) = &s.sel {
            self.spawn(self.load_details(id.clone()));
        }
        self.spawn(self.load_diff());
        self.spawn(self.load_wip_stats());
        self.analysis_selection_changed();
        let target = s
            .sel
            .commit_id()
            .and_then(|id| s.commit(id))
            .map(|c| (c.col, c.lane));
        let (col, lane) = target.unwrap_or_else(|| (crate::graph::next_col(&s.commits), s.head));
        self.scroll_to(col, lane);
    }

    /// The end of a restore: the notice of the tabs not reopened, then saving starts. The
    /// session read is the one counted as saved, so a restore that changes nothing writes
    /// nothing and one that changes something writes it half a second later.
    pub(super) fn finish_restore(&self) {
        let run = self.inner().restore.take();
        let restored_any = run.is_some();
        if let Some(run) = run {
            for (id, _) in &run.placeholders {
                self.remove_restored_tab(id);
            }
            if !run.missing.is_empty() {
                self.toast(
                    missing_notice(&run.missing),
                    ToastOptions::with_icon("warning"),
                );
            }
        }
        if restored_any {
            // Opening touched the recent list.
            self.spawn(self.load_recents());
        }
        let save = {
            let mut inner = self.inner();
            if inner.session == SessionPhase::Disabled || inner.disposed {
                return;
            }
            if !inner.session_options.save {
                inner.session = SessionPhase::Disabled;
                return;
            }
            inner.session = SessionPhase::Ready;
            true
        };
        if save {
            let me = self.me.clone();
            let listener = self.subscribe(move || {
                if let Some(store) = me.upgrade() {
                    store.session_touched();
                }
            });
            let old = self.inner().session_listener.replace(listener);
            drop(old);
            // What changed while restoring is saved half a second later (nothing is written
            // when the session is still the one read).
            self.session_touched();
        }
    }

    /// True while the saved tabs are being reopened.
    pub fn session_restoring(&self) -> bool {
        self.inner().session == SessionPhase::Restoring
    }
}

#[cfg(test)]
mod tests {
    use super::{Missing, join_names, missing_notice};

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn names_are_joined_in_plain_english() {
        assert_eq!(join_names(&names(&["a"])), "a");
        assert_eq!(join_names(&names(&["a", "b"])), "a and b");
        assert_eq!(join_names(&names(&["a", "b", "c"])), "a, b and c");
        assert_eq!(
            join_names(&names(&["a", "b", "c", "d", "e"])),
            "a, b, c and 2 more"
        );
    }

    #[test]
    fn the_notice_says_why() {
        let gone = |n: &str| (n.to_owned(), Missing::NotFound);
        let failed = |n: &str| (n.to_owned(), Missing::Failed);
        assert_eq!(
            missing_notice(&[gone("shop"), gone("notes")]),
            "2 tabs were not reopened: shop and notes. Their folders no longer exist."
        );
        assert_eq!(
            missing_notice(&[gone("shop")]),
            "1 tab was not reopened: shop. Its folder no longer exists."
        );
        assert_eq!(
            missing_notice(&[failed("shop")]),
            "1 tab was not reopened: shop. It could not be opened."
        );
        assert_eq!(
            missing_notice(&[gone("shop"), failed("notes")]),
            "2 tabs were not reopened: shop (folder not found) and notes (could not be opened)."
        );
    }
}
