//! Tabs and real repositories (TS store section "tabs and real repositories", plus `newTab`,
//! `closeTab`, `openTerminal` and `loadMore`).

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken};

use super::slice::{Slice, demo_slice, demo_tab, empty_slice, start_tab};
use super::{
    AppStore, CHURN_BUDGET, CHURN_CHUNK, ChurnLoad, LOAD_STEP, Load, REFRESH_DEBOUNCE_MS,
    TOTAL_COMMITS, ready,
};
use crate::bridge::{CredentialAnswer, DiffTarget, RepoSnapshot};
use crate::graph::{fmt_thousands, next_col};
use crate::shared::{Extras, Shared};
use crate::state::{
    AppState, DiffState, FileArea, FileSource, Operation, SelectedFile, Selection, Tab, TabKind,
    ToastOptions, folder_name,
};
use crate::types::{Commit, StageState};

/// Clears the per-window overlays a tab switch closes (TS `ctx`, `drop`, `hoverNode`,
/// `hoverLane`).
fn clear_pointer_state(s: &mut AppState) {
    s.ctx = None;
    s.drop = None;
    s.hover_node = None;
    s.hover_lane = None;
}

impl AppStore {
    /// Switches to tab `i`, saving the current tab's state and restoring the target's (TS
    /// `activateTab`). A real repository that changed on disk in the background is refreshed.
    pub fn activate_tab(&self, i: usize) {
        let mut refresh = false;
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
            if let Some(repo_id) = &next.repo_id {
                refresh = inner.stale.remove(repo_id);
            }
            true
        });
        if refresh {
            self.spawn(self.refresh(None));
        }
    }

    /// Adds a tab (or replaces the active start tab) and shows it with `slice` (TS `showTab`).
    fn show_tab(&self, tab: Tab, slice: Slice) {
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
                s.tabs.push(tab);
                s.active = s.tabs.len() - 1;
            }
            slice.put(s);
            clear_pointer_state(s);
            true
        });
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

    /// Opens a repository folder in a tab, or switches to its tab if it is already open (TS
    /// `openRepository`). Resolves to whether a repository tab is now shown; failures are
    /// toasted. While it runs, `opening` names the folder (the start screen shows it); one open
    /// runs at a time, so another one asked for meanwhile (a second click, drop or pick) is
    /// refused with a toast.
    pub fn open_repository(&self, path: impl Into<String>) -> BoxFuture<'static, bool> {
        let path = path.into();
        let Some(bridge) = self.deps.bridge.clone() else {
            self.toast(
                "Opening folders needs the desktop app.",
                ToastOptions::with_icon("desktop_windows"),
            );
            return ready(false);
        };
        let existing = self
            .state()
            .tabs
            .iter()
            .position(|t| t.path.as_deref() == Some(path.as_str()));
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
                Err(e) => {
                    tracing::debug!(code = %e.code, "ui.store.openFailed");
                    store.error(
                        format!("Could not open {path}"),
                        ToastOptions::default().and_fix(e.message),
                    );
                    false
                }
                Ok(snap) => {
                    store.show_snapshot(snap);
                    true
                }
            }
        })
    }

    /// Shows a freshly opened repository (the end of TS `openRepository`).
    fn show_snapshot(&self, snap: RepoSnapshot) {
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
        slice.apply_snapshot(&snap);
        "not yet".clone_into(&mut slice.last_fetch);
        self.show_tab(
            Tab {
                id: format!("repo:{}", snap.repo_id),
                name: snap.name.clone(),
                kind: TabKind::Repo,
                path: Some(snap.path.clone()),
                repo_id: Some(snap.repo_id.clone()),
            },
            slice,
        );
        let remote = snap
            .remotes
            .first()
            .map_or_else(|| "origin".to_owned(), |r| r.remote.clone());
        self.set(|s| s.push_remote = remote);
        self.spawn(self.load_recents());
        self.spawn(self.load_diff());
        self.spawn(self.load_churn(snap.repo_id));
        let s = self.state();
        self.scroll_to(next_col(&s.commits), s.head);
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

    /// Startup with a bridge: the recent repositories, then the repositories named on the
    /// command line (TS `start`).
    pub fn start(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        let recents = self.load_recents();
        let me = self.me.clone();
        Box::pin(async move {
            recents.await;
            for path in bridge.launch_paths().await {
                let Some(open) = me.upgrade().map(|store| store.open_repository(path)) else {
                    return;
                };
                open.await;
            }
        })
    }

    /// Applies a fresh snapshot to the tab of `repo_id`, active or not (TS `applySnapshot`).
    pub(super) fn apply_snapshot(&self, repo_id: &str, snap: &RepoSnapshot) {
        let mut found = false;
        let mut active = false;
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
                slice.apply_snapshot(snap);
                slice.put(s);
                active = true;
            } else if let Some(saved) = s.tabs.get(i).and_then(|t| inner.slices.get_mut(&t.id)) {
                saved.apply_snapshot(snap);
            }
            true
        });
        if !found {
            return;
        }
        if active {
            self.spawn(self.load_diff());
        }
        self.spawn(self.load_churn(repo_id.to_owned()));
    }

    /// Reloads the active real repository, with up to `limit` commits (TS `refresh`; after
    /// changes on disk, or "Load older").
    pub fn refresh(&self, limit: Option<usize>) -> BoxFuture<'static, ()> {
        let Some((real, bridge)) = self.real_bridge() else {
            return ready(());
        };
        let pending = bridge.refresh(real.repo_id.clone(), limit, self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            match result {
                Ok(snap) => store.apply_snapshot(&real.repo_id, &snap),
                Err(e) => store.error(
                    "Could not refresh the repository",
                    ToastOptions::default().and_fix(e.message),
                ),
            }
        })
    }

    /// The repository changed on disk (TS `repoChanged`): a background tab is marked stale;
    /// the active one refreshes once per burst of watcher events, unless an operation runs.
    pub(super) fn repo_changed(&self, repo_id: &str) {
        let active = self
            .active_tab()
            .and_then(|t| t.repo_id)
            .is_some_and(|r| r == repo_id);
        {
            let mut inner = self.inner();
            if !active {
                inner.stale.insert(repo_id.to_owned());
                return;
            }
            // Watchers report bursts (an editor save touches several files): refresh once.
            if inner.refresh_scheduled {
                return;
            }
            inner.refresh_scheduled = true;
        }
        self.after(REFRESH_DEBOUNCE_MS, |store| {
            store.inner().refresh_scheduled = false;
            if store.state().op.is_none() {
                store.spawn(store.refresh(None));
            }
        });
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
            for (k, chunk) in chunks.into_iter().enumerate() {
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
    /// asked sizes for (the backend cancels the session's other calls).
    fn close_session(&self, bridge: &Arc<dyn crate::bridge::GitBridge>, repo_id: String) {
        let load = {
            let mut inner = self.inner();
            inner.churn_asked.remove(&repo_id);
            inner.churn_loads.remove(&repo_id)
        };
        if let Some(load) = load {
            load.token.cancel();
        }
        self.spawn(bridge.close(repo_id, self.call_options()));
    }

    /// Records what was loaded for the commits of a real repository's tab, active or not (TS
    /// `mergeIntoCommits`). It goes into the tab's [`Extras`], not its commit list: the list,
    /// shared with every published state and the graph's index, is neither copied nor
    /// re-indexed.
    fn merge_into_extras(&self, repo_id: &str, f: impl FnOnce(&mut Extras)) {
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
        let Some(f) = s.sel_file.clone() else {
            self.cancel_load(Load::Diff);
            self.set(|s| s.diff = None);
            return ready(());
        };
        let target = match (f.src, &s.sel) {
            (FileSource::Commit, Selection::Commit(oid)) => DiffTarget::Commit { oid: oid.clone() },
            (FileSource::Commit, Selection::Wip) => {
                self.cancel_load(Load::Diff);
                self.set(|s| s.diff = None);
                return ready(());
            }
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
        let key = format!("{}\u{1f}{target:?}\u{1f}{}\u{1f}{st}", real.repo_id, f.p);
        let full = s.diff.as_ref().is_some_and(|d| d.full && d.key == key);
        let loading = key.clone();
        self.set(|s| {
            s.diff = Some(DiffState {
                key: loading,
                loading: true,
                full,
                data: None,
                error: None,
            });
        });
        let opts = self.superseding(Load::Diff);
        let token = opts.cancel.clone();
        let pending = bridge.diff(real.repo_id, target, f.p, full, opts);
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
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
                    },
                    Err(e) => DiffState {
                        key,
                        loading: false,
                        full,
                        data: None,
                        error: Some(e.message),
                    },
                });
                true
            });
        })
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
                    e.body.clone_from(&d.body);
                    e.co.clone_from(&d.co_authors);
                    e.churn = Some(d.churn);
                    e.signed = Some(d.signed);
                });
            });
            let first = d.files.first().cloned();
            let changed = store.update(|s| {
                if !s.sel.is_commit(&id)
                    || s.sel_file
                        .as_ref()
                        .is_some_and(|f| f.src == FileSource::Commit)
                {
                    return false;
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
        let s = self.state();
        let Some(tab) = s.tabs.get(i).cloned() else {
            return;
        };
        if s.tabs.len() == 1 {
            let Some(bridge) = self.deps.bridge.clone() else {
                return;
            };
            if let Some(repo_id) = tab.repo_id {
                self.close_session(&bridge, repo_id);
            }
            let id = format!("start:{}", self.next_seq());
            self.set(|s| {
                s.tabs = vec![start_tab(id)];
                s.active = 0;
                empty_slice().put(s);
            });
            self.prune_authors();
            return;
        }
        if let (Some(repo_id), Some(bridge)) = (tab.repo_id.clone(), self.deps.bridge.clone()) {
            self.close_session(&bridge, repo_id);
        }
        self.update_with_inner(|s, inner| {
            inner.slices.remove(&tab.id);
            if i >= s.tabs.len() {
                return false;
            }
            if i == s.active {
                let next = if i + 1 < s.tabs.len() { i + 1 } else { i - 1 };
                let restored = s.tabs.get(next).and_then(|t| inner.slices.remove(&t.id));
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
        self.prune_authors();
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
        let Some((real, bridge)) = self.real_bridge() else {
            self.toast(
                "Opened ~/code/gitaverse-demo in your terminal",
                ToastOptions::with_icon("terminal"),
            );
            return;
        };
        let pending = bridge.open_terminal(real.path.clone());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            match result {
                Ok(()) => store.toast(
                    format!("Opened {} in your terminal", real.path),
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
