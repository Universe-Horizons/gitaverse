//! Tabs and real repositories (TS store section "tabs and real repositories", plus `newTab`,
//! `closeTab`, `openTerminal` and `loadMore`).

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken};

use super::slice::{Slice, demo_slice, demo_tab, empty_slice, start_tab};
use super::worktrees::Counts;
use super::{
    AppStore, CHURN_BUDGET, CHURN_CHUNK, ChurnLoad, Inner, LOAD_STEP, Load, PendingChange,
    RepoRefresh, TOTAL_COMMITS, ready,
};
use crate::bridge::{
    BridgeResult, ChangedAreas, CredentialAnswer, DiffTarget, RepoGenerations, RepoOperation,
    RepoSnapshot, StatusSnapshot,
};
use crate::graph::fmt_thousands;
use crate::shared::{Extras, Shared};
use crate::state::{
    AppState, DiffState, FileArea, FileSource, IMAGINATION_TITLE_SUFFIX, Operation, RESTORE_REPO,
    RepoMeta, SelectedFile, Selection, Tab, TabKind, ToastOptions, folder_name, imagination_tab_id,
};
use crate::types::{Commit, StageState};

/// Clears the per-window overlays a tab switch closes (TS `ctx`, `drop`, `hoverNode`,
/// `hoverLane`).
fn clear_pointer_state(s: &mut AppState) {
    s.ctx = None;
    s.worktree_menu = None;
    s.branch_menu = None;
    s.drop = None;
    s.hover_node = None;
    s.hover_lane = None;
}

/// Forgets what the store kept for the closed tab `id`: a restored repository tab's pending
/// first loads, and an Imagination tab's view (reopening it starts in the gallery, also when it
/// was restored and closed without being shown).
fn forget_closed(inner: &mut Inner, id: &str) {
    inner.restored_unshown.remove(id);
    inner.tab_views.remove(id);
}

/// The tab of an opened repository.
pub(super) fn repo_tab(snap: &RepoSnapshot) -> Tab {
    Tab {
        id: format!("repo:{}", snap.repo_id),
        name: snap.name.clone(),
        kind: TabKind::Repo,
        path: Some(snap.path.clone()),
        repo_id: Some(snap.repo_id.clone()),
    }
}

/// Where a repository just opened gets its tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TabPlace {
    /// After the other tabs.
    End,
    /// In the place of the tab with this id (a folder tab just initialised).
    Replace(String),
    /// Beside the tab with this id (a worktree of its repository).
    After(String),
}

impl AppStore {
    /// Switches to tab `i`, saving the current tab's state and restoring the target's (TS
    /// `activateTab`). A real repository that changed on disk in the background is refreshed.
    pub fn activate_tab(&self, i: usize) {
        let mut shown = None;
        self.update_with_inner(|s, inner| {
            let Some(next) = s.tabs.get(i).cloned() else {
                return false;
            };
            if i == s.active {
                return false;
            }
            let restored = inner.slices.remove(&next.id);
            if let Some(cur) = s.tabs.get(s.active).map(|t| t.id.clone()) {
                // Moved, not cloned, when the target's slice replaces it.
                let saved = if restored.is_some() {
                    Slice::take(s)
                } else {
                    Slice::pick(s)
                };
                inner.slices.insert(cur, saved);
            }
            s.active = i;
            if let Some(restored) = restored {
                restored.put(s);
            }
            clear_pointer_state(s);
            shown = Some(next);
            true
        });
        let Some(next) = shown else { return };
        self.first_show(&next.id);
        if let Some(repo_id) = next.repo_id {
            self.refresh_pending(&repo_id);
            self.load_worktrees_once(&repo_id);
            self.look_for_removed(&repo_id);
        } else if next.kind == TabKind::Folder {
            // A folder that became a repository meanwhile (`git init` in a terminal) turns
            // into its repository's tab.
            self.spawn(self.refresh_folder_home());
        }
        self.close_removed_tabs();
    }

    /// Adds a tab (or replaces the active start tab) and shows it with `slice` (TS `showTab`).
    pub(super) fn show_tab(&self, tab: Tab, slice: Slice) {
        self.show_tab_beside(None, tab, slice);
    }

    /// [`show_tab`](Self::show_tab), with the new tab right after the tab `beside` when there
    /// is one.
    fn show_tab_beside(&self, beside: Option<&str>, tab: Tab, slice: Slice) {
        self.update_with_inner(|s, inner| {
            let replace = s.active_tab().is_some_and(|t| t.kind == TabKind::Start);
            if !replace && let Some(cur) = s.tabs.get(s.active).map(|t| t.id.clone()) {
                inner.slices.insert(cur, Slice::take(s));
            }
            if replace {
                if let Some(t) = s.tabs.get_mut(s.active) {
                    *t = tab;
                }
            } else {
                let at = beside
                    .and_then(|id| s.tabs.iter().position(|t| t.id == id))
                    .map_or(s.tabs.len(), |i| i + 1);
                s.tabs.insert(at, tab);
                s.active = at;
            }
            slice.put(s);
            clear_pointer_state(s);
            true
        });
        self.close_removed_tabs();
    }

    /// Puts `tab` with `slice` in the place of the tab with id `old` and shows it (a folder tab
    /// turning into its repository's tab); without such a tab it is added as by `show_tab`.
    pub(super) fn replace_tab(&self, old: &str, tab: Tab, slice: Slice) {
        let mut pending = Some((tab, slice));
        self.update_with_inner(|s, inner| {
            let Some(i) = s.tabs.iter().position(|t| t.id == old) else {
                return false;
            };
            let Some((tab, slice)) = pending.take() else {
                return false;
            };
            inner.slices.remove(old);
            if i != s.active
                && let Some(cur) = s.tabs.get(s.active).map(|t| t.id.clone())
            {
                inner.slices.insert(cur, Slice::take(s));
            }
            if let Some(t) = s.tabs.get_mut(i) {
                *t = tab;
            }
            s.active = i;
            slice.put(s);
            clear_pointer_state(s);
            true
        });
        if let Some((tab, slice)) = pending {
            self.show_tab(tab, slice);
        }
        self.close_removed_tabs();
    }

    /// Shows the demo repository: switches to its tab, or opens it (TS `openDemo`).
    pub fn open_demo(&self) {
        let demo = demo_tab();
        let existing = self.state().tabs.iter().position(|t| t.id == demo.id);
        match existing {
            Some(i) => self.activate_tab(i),
            None => self.show_tab(demo, demo_slice()),
        }
    }

    /// Opens the active repository's (or folder's) Imagination tab, or switches to it when it is
    /// already open (Rust addition). The tab is `<repo> · Imagination`, keyed by the folder's
    /// path (the demo's by its tab), and carries no session: repository actions never target
    /// it. On an Imagination tab nothing happens; on a start or loading tab a toast says what to
    /// do. A folder tab's Imagination has no history until the folder is initialised
    /// ([`AppState::imagination_git`](crate::AppState::imagination_git)).
    pub fn open_imagination(&self) {
        let s = self.state();
        let Some(repo) = s.active_tab().cloned() else {
            return;
        };
        match repo.kind {
            TabKind::Imagination => return,
            TabKind::Start | TabKind::Loading => {
                self.toast(
                    "Open a repository to use Imagination",
                    ToastOptions::with_icon("edit"),
                );
                return;
            }
            TabKind::Repo | TabKind::Folder => {}
        }
        let id = imagination_tab_id(&repo);
        if let Some(i) = s.tabs.iter().position(|t| t.id == id) {
            self.activate_tab(i);
            return;
        }
        self.show_tab(
            Tab {
                id,
                name: format!("{}{IMAGINATION_TITLE_SUFFIX}", repo.name),
                kind: TabKind::Imagination,
                path: repo.path,
                repo_id: None,
            },
            empty_slice(),
        );
    }

    /// Opens the active repository's Imagination tab with the drawing whose `drawing.json` is
    /// `path` (repository-relative) open in its editor: "Open in Imagination" in the diff pane
    /// (Rust addition). The window takes the request from
    /// [`AppState::imagination_open`](crate::AppState::imagination_open).
    pub fn open_imagination_drawing(&self, path: &str) {
        if !crate::imagination::is_drawing_file(path) {
            return;
        }
        if self
            .state()
            .active_tab()
            .is_none_or(|t| t.kind != TabKind::Repo)
        {
            return;
        }
        self.open_imagination();
        let path = path.to_owned();
        self.update(|s| {
            s.imagination_open = Some(path);
            true
        });
    }

    /// Takes the drawing [`AppStore::open_imagination_drawing`] asked to open, if any.
    pub fn take_imagination_open(&self) -> Option<String> {
        let mut taken = None;
        self.update(|s| {
            taken = s.imagination_open.take();
            taken.is_some()
        });
        taken
    }

    /// Opens a repository folder in a tab, or switches to its tab if it is already open (TS
    /// `openRepository`). Resolves to whether a repository (or folder) tab is now shown;
    /// failures are toasted. A folder that is not a repository opens in a folder tab
    /// ([`TabKind::Folder`]); the home folder or a file system root asks first (then this
    /// resolves to `false`). While it runs, `opening` names the folder (the start screen shows it); one open
    /// runs at a time, so another one asked for meanwhile (a second click, drop or pick) is
    /// refused with a toast.
    pub fn open_repository(&self, path: impl Into<String>) -> BoxFuture<'static, bool> {
        self.open_repository_at(path.into(), TabPlace::End)
    }

    /// [`open_repository`](Self::open_repository) with its tab at `place`.
    pub(super) fn open_repository_at(
        &self,
        path: String,
        place: TabPlace,
    ) -> BoxFuture<'static, bool> {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.toast(
                "Opening folders needs the desktop app.",
                ToastOptions::with_icon("desktop_windows"),
            );
            return ready(false);
        };
        // A tab being restored for that folder counts as open.
        let existing = self.state().tabs.iter().position(|t| {
            let restoring = t.kind == TabKind::Loading && t.id.starts_with(RESTORE_REPO);
            (matches!(t.kind, TabKind::Repo | TabKind::Folder) || restoring)
                && t.path.as_deref() == Some(&path)
        });
        if let Some(i) = existing {
            self.activate_tab(i);
            return ready(true);
        }
        let busy = self.state().opening.clone();
        if let Some(current) = busy {
            self.toast(
                format!("Still opening {}", folder_name(&current)),
                ToastOptions::with_icon("hourglass_top"),
            );
            return ready(false);
        }
        let label = format!("Opening {path}");
        let opening = path.clone();
        self.set(|s| {
            s.op = Some(Operation { label, pct: -1 });
            s.opening = Some(opening);
        });
        // Changes of the repository reported while it opens are newer than this.
        let asked = self.next_seq();
        let pending = bridge.open(path.clone(), self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return false;
            };
            store.set(|s| {
                s.op = None;
                s.opening = None;
            });
            match result {
                Err(e) if e.code == "NotARepository" => store.open_folder(path, e).await,
                Err(e) => {
                    tracing::debug!(code = %e.code, "ui.store.openFailed");
                    store.error(
                        format!("Could not open {path}"),
                        ToastOptions::default().and_fix(e.message),
                    );
                    false
                }
                Ok(snap) => {
                    store.show_snapshot(&snap, asked, &place);
                    true
                }
            }
        })
    }

    /// Shows a freshly opened repository (the end of TS `openRepository`), read from a request
    /// made at sequence `asked`; changes reported meanwhile that it does not show are loaded
    /// next. Its tab goes to `place` and is shown.
    pub(super) fn show_snapshot(&self, snap: &RepoSnapshot, asked: u64, place: &TabPlace) {
        let again = self
            .state()
            .tabs
            .iter()
            .position(|t| t.repo_id.as_deref() == Some(snap.repo_id.as_str()));
        if let Some(i) = again {
            self.activate_tab(i);
            return;
        }
        let authors = snap.authors.clone();
        self.set(|s| s.authors.extend(authors));
        let mut slice = empty_slice();
        slice.apply_snapshot(snap);
        "not yet".clone_into(&mut slice.last_fetch);
        let tab = repo_tab(snap);
        match place {
            TabPlace::Replace(id) => self.replace_tab(id, tab, slice),
            TabPlace::After(id) => self.show_tab_beside(Some(id), tab, slice),
            TabPlace::End => self.show_tab(tab, slice),
        }
        let remote = snap
            .remotes
            .first()
            .map_or_else(|| "origin".to_owned(), |r| r.remote.clone());
        self.set(|s| s.push_remote = remote);
        self.after_repo_shown(&snap.repo_id, asked, snap.generations, true, true);
    }

    /// The bookkeeping after a repository's tab is filled from a snapshot read from a request
    /// made at sequence `asked`: changes it does not show are loaded next, and its layers and
    /// commit sizes load. The active tab also loads its diff and line counts and scrolls to
    /// HEAD; `recents` reloads the recent list.
    pub(super) fn after_repo_shown(
        &self,
        repo_id: &str,
        asked: u64,
        generations: Option<RepoGenerations>,
        active: bool,
        recents: bool,
    ) {
        {
            let mut inner = self.inner();
            let entry = inner.refreshes.entry(repo_id.to_owned()).or_default();
            entry.mark_applied(asked, asked, generations, ChangedAreas::ALL);
        }
        self.refresh_pending(repo_id);
        if recents {
            self.spawn(self.load_recents());
        }
        if active {
            self.spawn(self.load_diff());
            self.spawn(self.load_wip_stats());
        }
        self.spawn(self.load_layers(repo_id.to_owned()));
        self.spawn(self.load_churn(repo_id.to_owned()));
        // A tab in the background needs the list too: it says whether the tab is a worktree's.
        self.load_worktrees(repo_id, if active { Counts::All } else { Counts::None });
        if active {
            self.scroll_to(&Selection::Wip);
        }
    }

    /// Asks for a folder and opens it (TS `pickRepository`).
    pub fn pick_repository(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.toast(
                "Opening folders needs the desktop app — this is the demo repository.",
                ToastOptions::with_icon("desktop_windows"),
            );
            return ready(());
        };
        let pending = bridge.pick_folder();
        let me = self.me.clone();
        Box::pin(async move {
            let Some(path) = pending.await else {
                return;
            };
            let Some(open) = me.upgrade().map(|store| store.open_repository(path)) else {
                return;
            };
            open.await;
        })
    }

    /// Opens folders dropped on the window, one after the other (TS `openDropped`; GPUI
    /// delivers the dropped paths, so TS `pathForFile` has no counterpart).
    pub fn open_dropped(&self, paths: Vec<String>) -> BoxFuture<'static, ()> {
        if self.deps.bridge.is_none() {
            return ready(());
        }
        let me = self.me.clone();
        Box::pin(async move {
            for path in paths {
                if path.is_empty() {
                    continue;
                }
                let Some(open) = me.upgrade().map(|store| store.open_repository(path)) else {
                    return;
                };
                open.await;
            }
        })
    }

    /// Loads the recent and favourite repositories of the start screen (TS `loadRecents`).
    pub fn load_recents(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        let pending = bridge.recents(self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            if let (Ok(list), Some(store)) = (pending.await, me.upgrade()) {
                store.set(|s| s.recents = Some(list));
            }
        })
    }

    /// Startup with a bridge: the recent repositories, the "Show merged work" setting, the
    /// active profile and the saved session (Rust addition, F-020), then the repositories named
    /// on the command line (TS `start`).
    ///
    /// The saved tabs all appear at once (placeholders for the folders still to open); the
    /// active tab's folder opens first, then the command-line folders (in addition, the last
    /// one becoming active), then the other saved tabs one at a time. Saving starts when the
    /// restore ends. Then "What's new" (Rust addition, F-148) compares the built-in release
    /// notes with what was last seen (read in parallel with the other loads).
    pub fn start(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.set_session_options(crate::session::SessionOptions {
                restore: false,
                save: false,
            });
            return ready(());
        };
        let recents = self.load_recents();
        let merged = self.load_merged_setting();
        let nested = self.load_tests_nested();
        let profile = self.load_profile();
        let session = self.begin_session(&bridge);
        let seen = self.begin_whats_new(&bridge);
        let me = self.me.clone();
        Box::pin(async move {
            recents.await;
            merged.await;
            nested.await;
            profile.await;
            let loaded = match session {
                Some(load) => Some(load.await),
                None => None,
            };
            // Recent repositories or saved tabs: Gitaverse was used before (What's new).
            let had_use = matches!(&loaded, Some(Ok(Some(saved))) if !saved.tabs.is_empty())
                || me.upgrade().is_some_and(|store| {
                    store
                        .state()
                        .recents
                        .as_ref()
                        .is_some_and(|r| !r.is_empty())
                });
            let Some(plan) = me.upgrade().map(|store| store.begin_restore(loaded)) else {
                return;
            };
            if let Some(job) = plan.first {
                let Some(resolve) = me.upgrade().map(|store| store.resolve_restored(job)) else {
                    return;
                };
                resolve.await;
            }
            for path in bridge.launch_paths().await {
                let Some(open) = me.upgrade().map(|store| store.open_repository(path)) else {
                    return;
                };
                open.await;
            }
            for job in plan.rest {
                let Some(resolve) = me.upgrade().map(|store| store.resolve_restored(job)) else {
                    return;
                };
                resolve.await;
            }
            if let Some(store) = me.upgrade() {
                store.finish_restore();
            }
            if let Some(seen) = seen {
                let seen = seen.await;
                if let Some(store) = me.upgrade() {
                    store.check_whats_new(seen, had_use);
                }
            }
        })
    }

    /// Applies a fresh snapshot to the tab of `repo_id`, active or not (TS `applySnapshot`),
    /// after a change of `changed`. The diff shown is reloaded only when the change touches it,
    /// and commit sizes only load when the history changed (TS reloaded both every time).
    pub(super) fn apply_snapshot(&self, repo_id: &str, snap: &RepoSnapshot, changed: ChangedAreas) {
        let mut found = false;
        let mut active = false;
        let mut history = false;
        self.update_with_inner(|s, inner| {
            s.authors
                .extend(snap.authors.iter().map(|(k, v)| (k.clone(), v.clone())));
            let Some(i) = s
                .tabs
                .iter()
                .position(|t| t.repo_id.as_deref() == Some(repo_id))
            else {
                return true;
            };
            found = true;
            if i == s.active {
                let mut slice = Slice::take(s);
                history = slice.apply_snapshot(snap);
                slice.put(s);
                active = true;
            } else if let Some(saved) = s.tabs.get(i).and_then(|t| inner.slices.get_mut(&t.id)) {
                history = saved.apply_snapshot(snap);
            }
            true
        });
        if !found {
            return;
        }
        if active {
            self.spawn(self.refresh_diff(changed));
            self.spawn(self.refresh_wip_stats(changed));
        }
        if history {
            self.spawn(self.load_churn(repo_id.to_owned()));
        }
    }

    /// Applies a fresh working-copy status to the tab of `repo_id`, active or not, after a
    /// change of `changed`: the history, lanes and refs stay as they are.
    pub(super) fn apply_status(&self, repo_id: &str, st: &StatusSnapshot, changed: ChangedAreas) {
        let mut active = false;
        self.update_with_inner(|s, inner| {
            let Some(i) = s
                .tabs
                .iter()
                .position(|t| t.repo_id.as_deref() == Some(repo_id))
            else {
                return false;
            };
            if i == s.active {
                let mut slice = Slice::take(s);
                slice.apply_status(st);
                slice.put(s);
                active = true;
                return true;
            }
            if let Some(saved) = s.tabs.get(i).and_then(|t| inner.slices.get_mut(&t.id)) {
                saved.apply_status(st);
            }
            false
        });
        if active {
            self.spawn(self.refresh_diff(changed));
            self.spawn(self.refresh_wip_stats(changed));
        }
    }

    /// Reloads the active real repository, with up to `limit` commits (TS `refresh`; "Load
    /// older"). It runs even while another load of the repository runs; a failure is toasted.
    pub fn refresh(&self, limit: Option<usize>) -> BoxFuture<'static, ()> {
        let Some(real) = self.real() else {
            return ready(());
        };
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        if self.is_removed(&real.repo_id) {
            self.look_for_removed(&real.repo_id);
            return ready(());
        }
        let asked = self.begin_load(&real.repo_id);
        let pending = bridge.refresh(real.repo_id.clone(), limit, self.call_options());
        self.load_worktrees(&real.repo_id, Counts::New);
        self.end_refresh(real.repo_id, asked, full(pending), ChangedAreas::ALL, false)
    }

    /// A background load of `repo_id`, already counted as running. It asks the core when it is
    /// first polled, so changes reported until then (a burst in one turn of the executor) are
    /// covered by it. Changes of the working copy alone load only its status.
    fn background_load(&self, repo_id: String) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        let me = self.me.clone();
        Box::pin(async move {
            let Some(end) = me.upgrade().map(|store| {
                let asked = store.next_seq();
                let changed = store
                    .inner()
                    .refreshes
                    .get(&repo_id)
                    .and_then(|e| e.pending)
                    .map_or(ChangedAreas::ALL, |p| p.areas);
                let opts = store.call_options();
                let pending = if changed.within(ChangedAreas::STATUS) {
                    let status = bridge.refresh_status(repo_id.clone(), opts);
                    Box::pin(async move { status.await.map(Fresh::Status) })
                } else {
                    full(bridge.refresh(repo_id.clone(), None, opts))
                };
                store.end_refresh(repo_id, asked, pending, changed, true)
            }) else {
                return;
            };
            end.await;
        })
    }

    /// Waits for the snapshot of `repo_id` asked for at `asked` and ends the load. A background
    /// load's first failure is retried silently (a `Stale` read while git rewrites files); a
    /// second one, or any failure of a load the user asked for, is toasted.
    fn end_refresh(
        &self,
        repo_id: String,
        asked: u64,
        pending: BoxFuture<'static, BridgeResult<Fresh>>,
        changed: ChangedAreas,
        background: bool,
    ) -> BoxFuture<'static, ()> {
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            match result {
                Ok(fresh) => {
                    store.end_load(&repo_id, asked, asked, Some(fresh.loaded()), changed);
                }
                Err(e) => {
                    let cancelled = e.code == "Cancelled";
                    let removed = if cancelled {
                        ready(false)
                    } else {
                        store.notice_removed(&repo_id)
                    };
                    drop(store);
                    let removed = removed.await;
                    let Some(store) = me.upgrade() else {
                        return;
                    };
                    if removed {
                        store.end_load(&repo_id, asked, asked, None, changed);
                        return;
                    }
                    let retry = background && !cancelled && store.note_failure(&repo_id, changed);
                    store.end_load(&repo_id, asked, asked, None, changed);
                    if retry || cancelled {
                        tracing::debug!(code = %e.code, "ui.store.refreshFailed");
                        return;
                    }
                    store.error(
                        "Could not refresh the repository",
                        ToastOptions::default().and_fix(e.message),
                    );
                }
            }
        })
    }

    /// Counts a failed background refresh of `repo_id` after a change of `changed`. The first
    /// failure in a row marks those areas changed again (so they are loaded once more) and
    /// returns true; the next one gives up until the next change: it resets the count and
    /// returns false.
    fn note_failure(&self, repo_id: &str, changed: ChangedAreas) -> bool {
        let mut inner = self.inner();
        let Some(entry) = inner.refreshes.get_mut(repo_id) else {
            return false;
        };
        entry.failures += 1;
        if entry.failures > 1 {
            entry.failures = 0;
            entry.pending = None;
            return false;
        }
        let areas = entry.pending.map_or(changed, |p| p.areas.union(changed));
        entry.pending = Some(PendingChange {
            seq: 0,
            generations: None,
            areas,
        });
        true
    }

    /// Starts counting a snapshot load of `repo_id` (a refresh or an operation); returns its
    /// sequence number.
    pub(super) fn begin_load(&self, repo_id: &str) -> u64 {
        let mut inner = self.inner();
        let asked = self.next_seq();
        inner
            .refreshes
            .entry(repo_id.to_owned())
            .or_default()
            .running += 1;
        asked
    }

    /// Ends a snapshot load of `repo_id` asked for at `asked` after a change of `changed`. Its
    /// snapshot, if any, is applied when its `order` is newer than the snapshot applied last
    /// (an older result is dropped). Then a change it does not show is loaded, once no other
    /// load runs.
    pub(super) fn end_load(
        &self,
        repo_id: &str,
        asked: u64,
        order: u64,
        loaded: Option<Loaded<'_>>,
        changed: ChangedAreas,
    ) {
        let apply = {
            let mut inner = self.inner();
            // A closed repository's late result is dropped.
            let Some(entry) = inner.refreshes.get_mut(repo_id) else {
                return;
            };
            entry.running = entry.running.saturating_sub(1);
            match loaded {
                Some(l) if order > entry.applied => {
                    entry.failures = 0;
                    entry.mark_applied(asked, order, l.generations(), l.areas());
                    true
                }
                _ => false,
            }
        };
        match loaded.filter(|_| apply) {
            Some(Loaded::Full(snap)) => self.apply_snapshot(repo_id, snap, changed),
            Some(Loaded::Status(st)) => self.apply_status(repo_id, st, changed),
            None => {}
        }
        self.refresh_pending(repo_id);
    }

    /// Loads the snapshot of `repo_id` if a change is pending, its tab is active and no other
    /// load of it runs. A background tab stays stale until it is shown again.
    pub(super) fn refresh_pending(&self, repo_id: &str) {
        let active = self
            .active_tab()
            .and_then(|t| t.repo_id)
            .is_some_and(|r| r == repo_id);
        if !active || self.is_removed(repo_id) {
            return;
        }
        {
            let mut inner = self.inner();
            let Some(entry) = inner.refreshes.get_mut(repo_id) else {
                return;
            };
            if entry.pending.is_none() || entry.running > 0 {
                return;
            }
            entry.running += 1;
        }
        self.spawn(self.background_load(repo_id.to_owned()));
    }

    /// The repository changed on disk or through an operation (TS `repoChanged`). An echo a
    /// snapshot already shows is skipped; otherwise the change is pending and the active tab
    /// loads it at once, or after the load or operation running (the core already debounced
    /// the watcher's bursts). A background tab is marked stale. Changes of a repository with no
    /// tab are ignored, unless a repository is opening (it may be that one).
    pub(super) fn repo_changed(
        &self,
        repo_id: &str,
        generations: Option<RepoGenerations>,
        areas: ChangedAreas,
    ) {
        {
            let s = self.state();
            let known = s.tabs.iter().any(|t| t.repo_id.as_deref() == Some(repo_id));
            if !known && s.opening.is_none() {
                return;
            }
            let mut inner = self.inner();
            let seq = self.next_seq();
            let entry = inner.refreshes.entry(repo_id.to_owned()).or_default();
            if let (Some(g), Some(covered)) = (generations, entry.covered)
                && covered.covers(&g)
            {
                return;
            }
            let merged = match (entry.pending, generations) {
                (None, g) => g,
                (Some(p), Some(g)) => p.generations.map(|p| p.max(&g)),
                (Some(_), None) => None,
            };
            entry.pending = Some(PendingChange {
                seq,
                generations: merged,
                areas: entry.pending.map_or(areas, |p| p.areas.union(areas)),
            });
        }
        self.refresh_pending(repo_id);
    }

    /// The commits of the tab of `repo_id`, active or saved, and what was loaded for them.
    fn commits_of(&self, repo_id: &str) -> (Shared<Commit>, Extras) {
        let s = self.state();
        let Some(i) = s
            .tabs
            .iter()
            .position(|t| t.repo_id.as_deref() == Some(repo_id))
        else {
            return Default::default();
        };
        if i == s.active {
            return (s.commits.clone(), s.extras.clone());
        }
        let id = s.tabs.get(i).map(|t| t.id.clone()).unwrap_or_default();
        self.inner()
            .slices
            .get(&id)
            .map(|slice| (slice.commits.clone(), slice.extras.clone()))
            .unwrap_or_default()
    }

    /// What the repository of the tab of `repo_id`, active or saved, is stopped on: the
    /// operation in progress and the files with conflicts.
    pub(super) fn stopped_on(&self, repo_id: &str) -> Option<(RepoOperation, Vec<String>)> {
        let s = self.state();
        let of = |repo: &RepoMeta| (repo.operation.clone(), repo.conflicted.clone());
        let (i, tab) = s
            .tabs
            .iter()
            .enumerate()
            .find(|(_, t)| t.repo_id.as_deref() == Some(repo_id))?;
        if i == s.active {
            return s.repo.as_ref().map(of);
        }
        self.inner().slices.get(&tab.id)?.repo.as_ref().map(of)
    }

    /// Loads commit sizes (lines changed) in the background, newest first, in chunks of
    /// [`CHURN_CHUNK`] and at most [`CHURN_BUDGET`] commits per repository (TS `loadChurn`).
    ///
    /// A new load of the same repository (after each refresh) supersedes the running one: its
    /// token is cancelled and the commits of its chunk in flight are asked for again
    /// (rust-coding-standards.md §15.4; TS let both loads run).
    fn load_churn(&self, repo_id: String) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        let (commits, extras) = self.commits_of(&repo_id);
        let token = CancellationToken::new();
        let (chunks, previous) = {
            let mut guard = self.inner();
            if guard.disposed {
                return ready(());
            }
            let inner = &mut *guard;
            let previous = inner.churn_loads.remove(&repo_id);
            let near = inner.sizes_asked.get(&repo_id);
            let asked = inner.churn_asked.entry(repo_id.clone()).or_default();
            if let Some(p) = &previous {
                for id in &p.in_flight {
                    asked.remove(id);
                }
            }
            let budget = CHURN_BUDGET.saturating_sub(asked.len());
            let todo: Vec<String> = commits
                .iter()
                .rev()
                .filter(|c| {
                    c.churn.is_none()
                        && extras.get(&c.id).is_none_or(|e| e.churn.is_none())
                        && !asked.contains(&c.id)
                        && near.is_none_or(|near| !near.contains(&c.id))
                })
                .take(budget)
                .map(|c| c.id.clone())
                .collect();
            let chunks: Vec<Vec<String>> =
                todo.chunks(CHURN_CHUNK).map(<[String]>::to_vec).collect();
            // TS marks the first chunk before its first `await`.
            if let Some(first) = chunks.first() {
                asked.extend(first.iter().cloned());
                inner.churn_loads.insert(
                    repo_id.clone(),
                    ChurnLoad {
                        token: token.clone(),
                        in_flight: first.clone(),
                    },
                );
            }
            (chunks, previous)
        };
        // Outside the lock: cancellation runs the token's callbacks synchronously.
        if let Some(previous) = previous {
            previous.token.cancel();
        }
        let me = self.me.clone();
        Box::pin(async move {
            for (k, mut chunk) in chunks.into_iter().enumerate() {
                if token.is_cancelled() {
                    return;
                }
                if k > 0 {
                    let Some(store) = me.upgrade() else {
                        return;
                    };
                    let mut guard = store.inner();
                    let inner = &mut *guard;
                    let Some(load) = inner
                        .churn_loads
                        .get_mut(&repo_id)
                        .filter(|l| l.token.same_as(&token))
                    else {
                        return;
                    };
                    // The view may have asked for some of them meanwhile.
                    if let Some(near) = inner.sizes_asked.get(&repo_id) {
                        chunk.retain(|id| !near.contains(id));
                    }
                    if chunk.is_empty() {
                        continue;
                    }
                    load.in_flight.clone_from(&chunk);
                    let asked = inner.churn_asked.entry(repo_id.clone()).or_default();
                    asked.extend(chunk.iter().cloned());
                }
                let opts = CallOptions::with_cancel(token.clone());
                let result = bridge.churn(repo_id.clone(), chunk, opts).await;
                let Some(store) = me.upgrade() else {
                    return;
                };
                let Ok(sizes) = result else {
                    store.end_churn_load(&repo_id, &token);
                    return;
                };
                if token.is_cancelled() {
                    return;
                }
                store.merge_into_extras(&repo_id, |extras| {
                    for (id, ch) in &sizes {
                        extras.edit(id, |e| e.churn = Some(*ch));
                    }
                });
                if let Some(load) = store
                    .inner()
                    .churn_loads
                    .get_mut(&repo_id)
                    .filter(|l| l.token.same_as(&token))
                {
                    load.in_flight.clear();
                }
            }
            if let Some(store) = me.upgrade() {
                store.end_churn_load(&repo_id, &token);
            }
        })
    }

    /// Forgets the churn load of `repo_id` when `token` is still its token.
    fn end_churn_load(&self, repo_id: &str, token: &CancellationToken) {
        let mut inner = self.inner();
        if inner
            .churn_loads
            .get(repo_id)
            .is_some_and(|l| l.token.same_as(token))
        {
            inner.churn_loads.remove(repo_id);
        }
    }

    /// Closes the session of `repo_id`, cancels its churn load and forgets which commits it
    /// asked sizes for (the backend cancels the session's other calls). Resolves when the
    /// backend closed it.
    fn close_session(
        &self,
        bridge: &Arc<dyn crate::bridge::GitBridge>,
        repo_id: String,
    ) -> BoxFuture<'static, ()> {
        let tokens = {
            let mut inner = self.inner();
            inner.churn_asked.remove(&repo_id);
            inner.refreshes.remove(&repo_id);
            let near = inner.forget_sizes(&repo_id);
            [inner.churn_loads.remove(&repo_id).map(|l| l.token), near]
        };
        for token in tokens.into_iter().flatten() {
            token.cancel();
        }
        self.forget_degraded(&repo_id);
        self.forget_worktrees(&repo_id);
        bridge.close(repo_id, self.call_options())
    }

    /// Records what was loaded for the commits of a real repository's tab, active or not (TS
    /// `mergeIntoCommits`). It goes into the tab's [`Extras`], not its commit list: the list,
    /// shared with every published state and the graph's index, is neither copied nor
    /// re-indexed.
    pub(super) fn merge_into_extras(&self, repo_id: &str, f: impl FnOnce(&mut Extras)) {
        self.update_with_inner(|s, inner| {
            let Some(i) = s
                .tabs
                .iter()
                .position(|t| t.repo_id.as_deref() == Some(repo_id))
            else {
                return false;
            };
            if i == s.active {
                f(&mut s.extras);
                return true;
            }
            if let Some(saved) = s.tabs.get(i).and_then(|t| inner.slices.get_mut(&t.id)) {
                f(&mut saved.extras);
            }
            false
        });
    }

    /// Loads the diff of the selected file of a real repository (TS `loadDiff`). A result
    /// that arrives after the selection moved on is dropped, and the previous load is
    /// cancelled.
    pub fn load_diff(&self) -> BoxFuture<'static, ()> {
        let Some((real, bridge)) = self.real_bridge() else {
            return ready(());
        };
        let s = self.state();
        let Some((target, f, key)) = diff_request(&s, &real.repo_id) else {
            self.cancel_load(Load::Diff);
            self.set(|s| s.diff = None);
            return ready(());
        };
        let full = s.diff.as_ref().is_some_and(|d| d.full && d.key == key);
        // The same file, side and commit: its diff stays on screen until the new one arrives
        // (a live update would otherwise blank the pane for a moment). Another target clears.
        let same = s
            .diff
            .as_ref()
            .filter(|d| diff_target(&d.key) == diff_target(&key));
        let shown = same.and_then(|d| d.data.clone());
        let shown_versions = same.and_then(|d| d.versions.clone());
        let loading = key.clone();
        self.set(|s| {
            s.diff = Some(DiffState {
                key: loading,
                loading: true,
                full,
                data: shown,
                error: None,
                versions: shown_versions,
            });
        });
        let opts = self.superseding(Load::Diff);
        let token = opts.cancel.clone();
        // A drawing or an image: both sides as bytes too, for the pane's pictures (Rust
        // addition).
        let pictured =
            crate::imagination::is_drawing_file(&f.p) || crate::imagination::is_png_file(&f.p);
        let versions = pictured.then(|| {
            bridge.file_versions(
                real.repo_id.clone(),
                target.clone(),
                f.p.clone(),
                opts.clone(),
            )
        });
        let pending = bridge.diff(real.repo_id, target, f.p, full, opts);
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let versions = match versions {
                Some(v) => v.await.ok().map(Arc::new),
                None => None,
            };
            let Some(store) = me.upgrade() else {
                return;
            };
            // Superseded by a newer load (or the store was disposed).
            if token.is_cancelled() {
                return;
            }
            store.update(|s| {
                if s.diff.as_ref().map(|d| d.key.as_str()) != Some(key.as_str()) {
                    return false;
                }
                s.diff = Some(match result {
                    Ok(data) => DiffState {
                        key,
                        loading: false,
                        full,
                        data: Some(Arc::new(data)),
                        error: None,
                        versions,
                    },
                    Err(e) => DiffState {
                        key,
                        loading: false,
                        full,
                        data: None,
                        error: Some(e.message),
                        versions,
                    },
                });
                true
            });
        })
    }

    /// Reloads the diff shown after a change of `changed` that may touch it: the selected
    /// file or side moved on, the diff failed, or the change reaches what it compares. A commit's
    /// diff, or a working-copy diff after a change of the refs alone, stays as it is (TS reloaded
    /// it on every refresh, blanking the pane).
    fn refresh_diff(&self, changed: ChangedAreas) -> BoxFuture<'static, ()> {
        let Some(real) = self.real() else {
            return ready(());
        };
        let s = self.state();
        let kept = diff_request(&s, &real.repo_id).is_some_and(|(target, _, key)| {
            !diff_touched(&target, changed)
                && s.diff.as_ref().is_some_and(|d| {
                    d.key == key && d.error.is_none() && (d.loading || d.data.is_some())
                })
        });
        if kept {
            return ready(());
        }
        self.load_diff()
    }

    /// Reloads the selected file's diff without the size cap ("Show full diff" under a cut
    /// diff); later reloads of the same file and side stay whole.
    pub fn show_full_diff(&self) {
        let asked = self.update(|s| match s.diff.as_mut() {
            Some(d) if !d.full => {
                d.full = true;
                true
            }
            _ => false,
        });
        if asked {
            self.spawn(self.load_diff());
        }
    }

    /// Loads the files, message body and signature of a real commit when it is selected (TS
    /// `loadDetails`).
    pub(super) fn load_details(&self, id: String) -> BoxFuture<'static, ()> {
        let Some((real, bridge)) = self.real_bridge() else {
            return ready(());
        };
        let opts = self.superseding(Load::Details);
        let token = opts.cancel.clone();
        let pending = bridge.details(real.repo_id.clone(), id.clone(), opts);
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            // Superseded by the selection of another commit (or the store was disposed).
            if token.is_cancelled() {
                return;
            }
            let d = match result {
                Ok(d) => d,
                Err(e) => {
                    store.error(
                        "Could not load the commit",
                        ToastOptions::default().and_fix(e.message),
                    );
                    return;
                }
            };
            let authors = d.authors.clone();
            store.set(|s| s.authors.extend(authors));
            store.merge_into_extras(&real.repo_id, |extras| {
                extras.edit(&id, |e| {
                    e.files = Some(d.files.clone());
                    e.stats = Some(Arc::clone(&d.stats));
                    e.body.clone_from(&d.body);
                    e.co.clone_from(&d.co_authors);
                    e.churn = Some(d.churn);
                    e.signed = Some(d.signed);
                });
            });
            let first = d.files.first().cloned();
            let files = d.files.clone();
            let changed = store.update(|s| {
                if !s.sel.is_commit(&id) {
                    return false;
                }
                // A commit file already selected (a reopened tab's) keeps its place with the
                // status the details give; one the commit does not have gives way to the first.
                if let Some(f) = s.sel_file.as_mut().filter(|f| f.src == FileSource::Commit) {
                    return match files.iter().find(|c| c.p == f.p) {
                        Some(c) if c.s == f.s => false,
                        Some(c) => {
                            f.s = c.s;
                            true
                        }
                        None if files.is_empty() => false,
                        None => {
                            s.sel_file = first.map(|f| SelectedFile {
                                p: f.p,
                                s: f.s,
                                src: FileSource::Commit,
                                area: None,
                            });
                            true
                        }
                    };
                }
                s.sel_file = first.map(|f| SelectedFile {
                    p: f.p,
                    s: f.s,
                    src: FileSource::Commit,
                    area: None,
                });
                true
            });
            if changed {
                store.spawn(store.load_diff());
            }
        })
    }

    /// Answers the open credential prompt and closes its dialog (TS `respondCredential`).
    pub fn respond_credential(&self, answer: CredentialAnswer) -> BoxFuture<'static, ()> {
        let mut prompt = None;
        self.set(|s| {
            prompt = s.credential.take();
            s.modal = None;
        });
        match (prompt, self.deps.bridge.clone()) {
            (Some(prompt), Some(bridge)) => {
                bridge.respond_credential(prompt.request_id, answer, self.call_options())
            }
            _ => ready(()),
        }
    }

    /// Opens a start tab (TS `newTab`).
    pub fn new_tab(&self) {
        let id = format!("start:{}", self.next_seq());
        self.update_with_inner(|s, inner| {
            if let Some(cur) = s.tabs.get(s.active).map(|t| t.id.clone()) {
                inner.slices.insert(cur, Slice::take(s));
            }
            s.active = s.tabs.len();
            s.tabs.push(start_tab(id));
            empty_slice().put(s);
            true
        });
        self.spawn(self.load_recents());
    }

    /// Closes tab `i` (TS `closeTab`); a real repository's session is closed. The last tab
    /// becomes a start tab with a bridge and stays without one (the demo).
    pub fn close_tab(&self, i: usize) {
        self.spawn(self.take_tab(i));
    }

    /// [`close_tab`](Self::close_tab), resolving when the backend closed the session.
    pub(super) fn take_tab(&self, i: usize) -> BoxFuture<'static, ()> {
        let s = self.state();
        let Some(tab) = s.tabs.get(i).cloned() else {
            return ready(());
        };
        // A folder tab's repositories go with it (their scan and loads are cancelled).
        let folder = tab.path.clone().filter(|_| tab.kind == TabKind::Folder);
        // So does its Architecture (its discovery, export and excerpts are cancelled).
        let arch = match tab.kind {
            TabKind::Repo => Some(
                tab.path
                    .clone()
                    .unwrap_or_else(|| crate::architecture::DEMO_KEY.to_owned()),
            ),
            TabKind::Folder => tab.path.clone(),
            TabKind::Loading | TabKind::Start | TabKind::Imagination => None,
        };
        if s.tabs.len() == 1 {
            let Some(bridge) = self.deps.bridge.clone() else {
                return ready(());
            };
            let closed = tab.repo_id.map(|id| self.close_session(&bridge, id));
            let id = format!("start:{}", self.next_seq());
            self.update_with_inner(|s, inner| {
                forget_closed(inner, &tab.id);
                s.tabs = vec![start_tab(id)];
                s.active = 0;
                empty_slice().put(s);
                true
            });
            if let Some(folder) = &folder {
                self.forget_folder_repos(folder);
            }
            if let Some(key) = &arch {
                self.forget_architecture(key);
            }
            self.prune_authors();
            return closed.unwrap_or_else(|| ready(()));
        }
        let closed = match (tab.repo_id.clone(), &self.deps.bridge) {
            (Some(repo_id), Some(bridge)) => self.close_session(bridge, repo_id),
            _ => ready(()),
        };
        let mut shown = None;
        self.update_with_inner(|s, inner| {
            inner.slices.remove(&tab.id);
            forget_closed(inner, &tab.id);
            if i >= s.tabs.len() {
                return false;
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
        if let Some(folder) = &folder {
            self.forget_folder_repos(folder);
        }
        if let Some(key) = &arch {
            self.forget_architecture(key);
        }
        // A restored repository tab that becomes active loads its diff and line counts.
        if let Some(shown) = shown {
            self.first_show(&shown);
        }
        self.prune_authors();
        closed
    }

    /// Drops the authors no commit of an open tab names any more (a closed repository's).
    fn prune_authors(&self) {
        self.update_with_inner(|s, inner| {
            let mut used: HashSet<&str> = HashSet::new();
            let saved = inner.slices.values().flat_map(|slice| slice.commits.iter());
            for c in s.commits.iter().chain(saved) {
                used.insert(c.author.as_str());
                used.extend(c.co.iter().map(String::as_str));
            }
            let saved = inner.slices.values().flat_map(|slice| slice.extras.iter());
            for (_, e) in s.extras.iter().chain(saved) {
                used.extend(e.co.iter().map(String::as_str));
            }
            let before = s.authors.len();
            s.authors.retain(|key, _| used.contains(key.as_str()));
            s.authors.len() != before
        });
    }

    /// Opens the platform terminal in the repository folder (TS `openTerminal`; the demo only
    /// says it did).
    pub fn open_terminal(&self) {
        // A folder tab (a folder without git) opens its folder.
        let folder = self.state().active_folder().map(str::to_owned);
        if let (Some(path), Some(bridge)) = (folder, self.deps.bridge.clone()) {
            self.open_terminal_at(path, &bridge);
            return;
        }
        let Some((real, bridge)) = self.real_bridge() else {
            self.toast(
                "Opened ~/code/gitaverse-demo in your terminal",
                ToastOptions::with_icon("terminal"),
            );
            return;
        };
        self.open_terminal_at(real.path, &bridge);
    }

    /// Opens a terminal in `path` and says so.
    pub(super) fn open_terminal_at(
        &self,
        path: String,
        bridge: &Arc<dyn crate::bridge::GitBridge>,
    ) {
        let pending = bridge.open_terminal(path.clone());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            match result {
                Ok(()) => store.toast(
                    format!("Opened {path} in your terminal"),
                    ToastOptions::with_icon("terminal"),
                ),
                Err(e) => store.error(e.message, ToastOptions::default()),
            }
        });
    }

    /// Loads older commits (TS `loadMore`): [`LOAD_STEP`] more from the core, or 2,000 more of
    /// the demo's simulated history up to [`TOTAL_COMMITS`].
    pub fn load_more(&self) {
        if self.real().is_some() {
            let s = self.state();
            if s.repo.as_ref().is_some_and(|r| r.complete) {
                self.info("The whole history is already loaded");
                return;
            }
            let refresh = self.refresh(Some(s.loaded + LOAD_STEP));
            let me = self.me.clone();
            self.spawn(async move {
                refresh.await;
                if let Some(store) = me.upgrade() {
                    let loaded = store.state().loaded;
                    store.info(format!(
                        "Loaded {} commits",
                        fmt_thousands(u64::try_from(loaded).unwrap_or(u64::MAX))
                    ));
                }
            });
            return;
        }
        self.set(|s| s.loaded = TOTAL_COMMITS.min(s.loaded + 2000));
        self.info("Loaded 2,000 older commits");
    }
}

/// The diff the selection of `s` shows in repository `repo_id`: its target, the file and the
/// key of its [`DiffState`]; `None` when no diff shows.
/// The part of a [`diff_request`] key naming the repository, side, commit and file (without
/// the file's staging state, which a live update may change).
fn diff_target(key: &str) -> &str {
    key.rsplit_once('\u{1f}').map_or(key, |(target, _)| target)
}

fn diff_request(s: &AppState, repo_id: &str) -> Option<(DiffTarget, SelectedFile, String)> {
    let f = s.sel_file.clone()?;
    let target = match (f.src, &s.sel) {
        (FileSource::Commit, Selection::Commit(oid)) => DiffTarget::Commit { oid: oid.clone() },
        (FileSource::Commit, Selection::Wip) => return None,
        (FileSource::Wip, _) if f.area == Some(FileArea::Staged) => DiffTarget::Staged,
        (FileSource::Wip, _) => DiffTarget::Unstaged,
    };
    let st = s
        .wip
        .iter()
        .find(|w| w.p == f.p)
        .map_or("", |w| match w.st {
            StageState::Unstaged => "u",
            StageState::Staged => "s",
            StageState::Partial => "partial",
        });
    let key = format!("{repo_id}\u{1f}{target:?}\u{1f}{}\u{1f}{st}", f.p);
    Some((target, f, key))
}

/// A snapshot a load brought: the whole repository, or its working copy alone.
#[derive(Debug, Clone, Copy)]
pub(super) enum Loaded<'a> {
    Full(&'a RepoSnapshot),
    Status(&'a StatusSnapshot),
}

impl Loaded<'_> {
    /// The areas it shows.
    fn areas(self) -> ChangedAreas {
        match self {
            Self::Full(_) => ChangedAreas::ALL,
            Self::Status(_) => ChangedAreas::STATUS,
        }
    }

    /// The core's counters it started reading at.
    fn generations(self) -> Option<RepoGenerations> {
        match self {
            Self::Full(snap) => snap.generations,
            Self::Status(st) => st.generations,
        }
    }
}

/// What a refresh brought (owned [`Loaded`]).
enum Fresh {
    Full(Box<RepoSnapshot>),
    Status(StatusSnapshot),
}

impl Fresh {
    fn loaded(&self) -> Loaded<'_> {
        match self {
            Self::Full(snap) => Loaded::Full(snap),
            Self::Status(st) => Loaded::Status(st),
        }
    }
}

/// A whole-snapshot load as a [`Fresh`] one.
fn full(
    pending: BoxFuture<'static, BridgeResult<RepoSnapshot>>,
) -> BoxFuture<'static, BridgeResult<Fresh>> {
    Box::pin(async move { pending.await.map(|snap| Fresh::Full(Box::new(snap))) })
}

/// Whether a change of `changed` can alter the diff of `target`: a commit's never does, the
/// unstaged side follows the files and the index, the staged side the index and HEAD.
fn diff_touched(target: &DiffTarget, changed: ChangedAreas) -> bool {
    match target {
        DiffTarget::Commit { .. } => false,
        DiffTarget::Unstaged => {
            changed.intersects(ChangedAreas::WORKTREE.union(ChangedAreas::INDEX))
        }
        DiffTarget::Staged => changed.intersects(
            ChangedAreas::INDEX
                .union(ChangedAreas::HEAD)
                .union(ChangedAreas::REFS),
        ),
    }
}

impl RepoRefresh {
    /// Records that a snapshot showing `areas`, asked for at `asked`, in order `order`, starting
    /// at counters `generations`, is shown, and drops the pending change it shows: one within
    /// those areas reported before it was asked for, or whose counters it covers. Only the
    /// counters of `areas` count as covered: a status load does not show a change of the refs
    /// it read the counter of.
    fn mark_applied(
        &mut self,
        asked: u64,
        order: u64,
        generations: Option<RepoGenerations>,
        areas: ChangedAreas,
    ) {
        self.applied = self.applied.max(order);
        if let Some(g) = generations {
            self.covered = Some(self.covered.unwrap_or_default().max_in(&g, areas));
        }
        let shown = self.pending.is_some_and(|p| {
            p.areas.within(areas)
                && (p.seq < asked
                    || p.generations
                        .zip(generations)
                        .is_some_and(|(p, g)| g.covers(&p)))
        });
        if shown {
            self.pending = None;
        }
    }
}
