//! The worktrees of the open repositories (Rust addition, F-066): their list and the changes in
//! each, opening, adding, removing, locking and cleaning up.
//!
//! The list is read apart from the snapshot, so it can neither delay nor break the repository;
//! when it can't be read there is none. The changes of the other worktrees are counted after
//! it, two at a time: when the list is first shown, after an operation on worktrees, when the
//! window gets the focus back and when a tab is shown again after its repository or one of its
//! worktrees changed, not at every change of a file. A list that is read again meanwhile (an
//! agent that commits all the time) adds to the count and never starts it over.
//!
//! Removing one deletes its folder, so the question names what is lost
//! ([`RemoveWorktree`](crate::RemoveWorktree)), what is there is read again right before the
//! removal, and anything the question did not name asks again.

use std::collections::VecDeque;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken};

use super::repos::{TabPlace, repo_tab};
use super::slice::{Slice, empty_slice};
use super::{AppStore, RunOptions, ready};
use crate::bridge::{BridgeError, BridgeResult, ChangedAreas, RepoOp};
use crate::state::{
    Alternative, AppState, BranchMenu, Confirm, ContextMenu, Modal, Tab, TabKind, ToastAction,
    ToastOptions, folder_name,
};
use crate::worktrees::{
    NewWorktree, RemoveStage, RemoveWorktree, WORKTREES_SECTION, Worktree, WorktreeAction,
    WorktreeField, WorktreeLoss, WorktreeMenu, Worktrees, checked_out, chosen_after_filter,
    clean_up_loses, clean_up_lost, clean_up_text, clean_up_title, folder_in, kept_branch_name,
    matching_branches, step_branch, suggested_folder, with_loose_commits,
};

/// Worktrees whose changes are counted at once.
const COUNTED_AT_ONCE: usize = 2;
/// The toast of the worktree actions without a real repository (the demo).
const IN_DEMO: &str = "Worktrees need a real repository — this is the demo repository.";
/// What is wrong with a folder that is taken.
const FOLDER_TAKEN: &str = "There is already something in this place. Choose another folder.";

/// Which worktrees have their changes counted after the list is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Counts {
    /// None: a tab in the background, which counts them when it is shown.
    None,
    /// Those that were never counted.
    New,
    /// All of them.
    All,
}

/// The running read of a repository's worktrees.
pub(super) struct WorktreeLoad {
    /// Cancelled by a newer read and when the tab closes.
    pub(super) token: CancellationToken,
    counts: Counts,
}

/// The running count of the changes in a repository's worktrees.
pub(super) struct WorktreeCount {
    /// Cancelled when the tab closes.
    pub(super) token: CancellationToken,
    /// The folders still to count, and whether one that has a number is counted again.
    owed: VecDeque<(String, bool)>,
    /// The folders being counted.
    running: Vec<String>,
}

/// A tab closed because its folder was about to be deleted.
struct ClosedTab {
    at: usize,
    tab: Tab,
    slice: Slice,
}

/// The paths that tabs of the folder `path` may carry: a repository keeps the spelling it was
/// opened with (`/tmp/x`), while git lists the real path (`/private/tmp/x`). The tab's own list
/// of worktrees says which real folder it shows.
fn spellings_of(s: &AppState, path: &str) -> Vec<String> {
    let opened = s.tabs.iter().filter_map(|t| {
        let own = s.worktrees.get(t.repo_id.as_ref()?)?.own_path()?;
        t.path.clone().filter(|_| own == path)
    });
    std::iter::once(path.to_owned()).chain(opened).collect()
}

/// Whether the tab of the folder `path` holds a commit message that was not used yet.
fn has_message(slice: &Slice) -> bool {
    !slice.summary.trim().is_empty() || !slice.desc.trim().is_empty()
}

/// The open "New worktree" form, unless it is being made.
fn open_form(s: &mut AppState) -> Option<&mut NewWorktree> {
    s.new_worktree.as_mut().filter(|f| !f.running)
}

impl AppStore {
    // ------------------------------------------------------------------ the list

    /// Reads the worktrees of the open repository `repo_id`, then the changes `counts` asks
    /// for. A newer read replaces a running one.
    pub(super) fn load_worktrees(&self, repo_id: &str, counts: Counts) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let open = self
            .state()
            .tabs
            .iter()
            .any(|t| t.repo_id.as_deref() == Some(repo_id));
        if !open || self.is_removed(repo_id) {
            return;
        }
        let token = CancellationToken::new();
        let (previous, counts) = {
            let mut inner = self.inner();
            if inner.disposed {
                return;
            }
            // What the replaced read still had to count is counted by this one.
            let counts = match inner.worktree_loads.get(repo_id) {
                Some(l) => counts.max(l.counts),
                None => counts,
            };
            if counts == Counts::None {
                inner.worktrees_stale.insert(repo_id.to_owned());
            }
            let load = WorktreeLoad {
                token: token.clone(),
                counts,
            };
            (
                inner.worktree_loads.insert(repo_id.to_owned(), load),
                counts,
            )
        };
        // Outside the lock: cancellation runs the token's callbacks synchronously.
        if let Some(previous) = previous {
            previous.token.cancel();
        }
        let repo_id = repo_id.to_owned();
        let pending = bridge.worktrees(repo_id.clone(), CallOptions::with_cancel(token.clone()));
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            store.inner().worktree_loads.remove(&repo_id);
            match result {
                Ok(list) => {
                    let todo = store.show_worktrees(&repo_id, list, counts);
                    store.count_worktrees(&repo_id, todo, counts == Counts::All);
                }
                Err(e) => {
                    let removed = store.notice_removed(&repo_id);
                    drop(store);
                    if removed.await {
                        return;
                    }
                    let Some(store) = me.upgrade() else { return };
                    tracing::warn!(code = %e.code, "ui.store.worktreesUnreadable");
                    store.update(|s| s.worktrees.remove(&repo_id).is_some());
                }
            }
        });
    }

    /// Counts the changes in the folders `todo` of the repository, after those that it still
    /// owes; `again` counts one that has a number already too.
    fn count_worktrees(&self, repo_id: &str, todo: Vec<String>, again: bool) {
        let Some(bridge) = self.deps.bridge.clone().filter(|_| !todo.is_empty()) else {
            return;
        };
        let token = CancellationToken::new();
        {
            let mut inner = self.inner();
            if inner.disposed {
                return;
            }
            let running = inner.worktree_counts.contains_key(repo_id);
            let count = inner
                .worktree_counts
                .entry(repo_id.to_owned())
                .or_insert_with(|| WorktreeCount {
                    token: token.clone(),
                    owed: VecDeque::new(),
                    running: Vec::new(),
                });
            for path in todo {
                if let Some(owed) = count.owed.iter_mut().find(|(p, _)| *p == path) {
                    owed.1 |= again;
                } else if again || !count.running.contains(&path) {
                    count.owed.push_back((path, again));
                }
            }
            if running {
                return;
            }
        }
        let repo_id = repo_id.to_owned();
        let opts = CallOptions::with_cancel(token.clone());
        let me = self.me.clone();
        self.spawn(async move {
            loop {
                let paths = {
                    let Some(store) = me.upgrade() else { return };
                    if token.is_cancelled() {
                        return;
                    }
                    store.next_to_count(&repo_id)
                };
                if paths.is_empty() {
                    return;
                }
                let read = bridge
                    .worktree_changes(repo_id.clone(), paths.clone(), opts.clone())
                    .await;
                let Some(store) = me.upgrade() else { return };
                if token.is_cancelled() {
                    return;
                }
                store.show_worktree_changes(&repo_id, &paths, &read);
            }
        });
    }

    /// The next folders to count; with none left the count ends.
    fn next_to_count(&self, repo_id: &str) -> Vec<String> {
        let shown = self.state().worktrees.get(repo_id).cloned();
        let row = |path: &str| shown.as_ref().and_then(|l| l.at(path));
        let mut inner = self.inner();
        let Some(count) = inner.worktree_counts.get_mut(repo_id) else {
            return Vec::new();
        };
        count.running.clear();
        while count.running.len() < COUNTED_AT_ONCE
            && let Some((path, again)) = count.owed.pop_front()
        {
            // One that is gone, or was counted since it was asked for, needs no number.
            if row(&path).is_some_and(|w| again || w.changes.is_none()) {
                count.running.push(path);
            }
        }
        let next = count.running.clone();
        if next.is_empty() {
            inner.worktree_counts.remove(repo_id);
        }
        next
    }

    /// The repository changed in `areas`. A worktree that is added, removed, locked or on
    /// another branch reads as a change of the refs or HEAD: the list is read again, now or
    /// when its tab is shown. This follows the event itself: a snapshot that already shows the
    /// change says nothing about the worktrees.
    pub(super) fn worktrees_changed(&self, repo_id: &str, areas: ChangedAreas) {
        self.sisters_stale(repo_id);
        if !areas.intersects(ChangedAreas::REFS.union(ChangedAreas::HEAD)) {
            return;
        }
        let s = self.state();
        if s.active_tab().and_then(|t| t.repo_id.as_deref()) == Some(repo_id) {
            self.load_worktrees(repo_id, Counts::New);
        } else if s.tabs.iter().any(|t| t.repo_id.as_deref() == Some(repo_id)) {
            self.inner().worktrees_stale.insert(repo_id.to_owned());
        }
    }

    /// The other tabs of the repository show how many files are changed in the folder of
    /// `repo_id`: they count again when they are shown.
    fn sisters_stale(&self, repo_id: &str) {
        let s = self.state();
        let Some(own) = s.worktrees.get(repo_id).and_then(|list| list.own_path()) else {
            return;
        };
        let front = s.active_tab().and_then(|t| t.repo_id.as_deref());
        let sisters = s.worktrees.iter().filter(|(id, list)| {
            *id != repo_id && Some(id.as_str()) != front && list.at(own).is_some()
        });
        let sisters: Vec<String> = sisters.map(|(id, _)| id.clone()).collect();
        self.inner().worktrees_stale.extend(sisters);
    }

    /// Reads the worktrees of `repo_id` when its tab shows, unless they are known and did not
    /// change since. The changes in all of them are counted then: while the tab was behind
    /// another one, a commit there may have made every number old.
    pub(super) fn load_worktrees_once(&self, repo_id: &str) {
        let known = self.state().worktrees.contains_key(repo_id);
        let (loading, stale) = {
            let mut inner = self.inner();
            (
                inner.worktree_loads.contains_key(repo_id),
                inner.worktrees_stale.remove(repo_id),
            )
        };
        if stale || !(known || loading) {
            self.load_worktrees(repo_id, Counts::All);
        }
    }

    /// Forgets the worktrees of a closed repository and stops reading them.
    pub(super) fn forget_worktrees(&self, repo_id: &str) {
        self.stop_worktrees(repo_id);
        self.update(|s| s.worktrees.remove(repo_id).is_some());
    }

    fn stop_worktrees(&self, repo_id: &str) {
        let tokens = {
            let mut inner = self.inner();
            inner.worktrees_stale.remove(repo_id);
            let load = inner.worktree_loads.remove(repo_id).map(|l| l.token);
            let count = inner.worktree_counts.remove(repo_id).map(|c| c.token);
            [load, count]
        };
        for token in tokens.into_iter().flatten() {
            token.cancel();
        }
    }

    /// Shows a list just read and closes the tabs of the worktrees that are gone; returns the
    /// folders whose changes are to be counted.
    fn show_worktrees(&self, repo_id: &str, list: Vec<Worktree>, counts: Counts) -> Vec<String> {
        let mut list = Worktrees::new(list);
        let before = self.state().worktrees.get(repo_id).cloned();
        if let Some(before) = &before {
            list.keep_counts(before);
        }
        let todo = list
            .list
            .iter()
            .filter(|w| !w.is_current && !w.is_bare && w.missing.is_none())
            .filter(|w| match counts {
                Counts::None => false,
                Counts::New => w.changes.is_none(),
                Counts::All => true,
            })
            .map(|w| w.path.clone())
            .collect();
        let gone = before.as_ref().map(|b| list.gone_since(b));
        self.update(|s| {
            if before.as_deref() == Some(&list) {
                return false;
            }
            s.worktrees.insert(repo_id.to_owned(), Arc::new(list));
            true
        });
        for w in gone.iter().flatten() {
            self.close_removed(repo_id, w);
        }
        todo
    }

    fn show_worktree_changes(&self, repo_id: &str, paths: &[String], read: &[Option<u32>]) {
        self.update(|s| {
            let Some(shown) = s.worktrees.get_mut(repo_id) else {
                return false;
            };
            let mut next = Worktrees::clone(shown);
            for (path, changes) in paths.iter().zip(read) {
                if let Some(w) = next.list.iter_mut().find(|w| &w.path == path) {
                    w.changes = *changes;
                }
            }
            if **shown == next {
                return false;
            }
            *shown = Arc::new(next);
            true
        });
    }

    /// Closes the tabs of a worktree that was removed elsewhere (a terminal, an Undo) or moved,
    /// and says so; `repo_id` is a repository that lists the others. A tab with an unused commit
    /// message stays, so that its text can still be copied.
    fn close_removed(&self, repo_id: &str, w: &Worktree) {
        if self.has_unsaved_message(&w.path) || self.is_shown(&w.path) {
            return;
        }
        let (closed, wait) = self.close_folder_tabs(&w.path);
        self.spawn(wait);
        if closed.iter().any(|c| c.tab.kind == TabKind::Repo) {
            let said = format!("{}, so its tab is closed", w.removed_words());
            let mut options = ToastOptions::with_icon("info");
            if let Some(to) = w.moved_to.clone() {
                let repo_id = repo_id.to_owned();
                let open = self.callback(move |store| store.open_worktree_of(&repo_id, &to));
                options = options.and_ms(9000).and_actions(vec![ToastAction {
                    label: "Open it".to_owned(),
                    run: open,
                }]);
            }
            self.toast(said, options);
        }
    }

    // ------------------------------------------------------------------ the tab's own is gone

    /// The folder of the worktree that `repo_id` shows was removed by another program.
    pub(super) fn is_removed(&self, repo_id: &str) -> bool {
        let s = self.state();
        s.worktrees
            .get(repo_id)
            .is_some_and(|l| l.removed.is_some())
    }

    /// Something of `repo_id` can't be read: whether that is because another program removed the
    /// worktree it shows. Its tab says so then, and nothing in it is read again until the folder
    /// is back; behind another tab it closes.
    pub(super) fn notice_removed(&self, repo_id: &str) -> BoxFuture<'static, bool> {
        let known = self.state().worktrees.get(repo_id).cloned();
        let (Some(list), Some(bridge)) = (known, self.deps.bridge.clone()) else {
            return ready(false);
        };
        if list.removed.is_some() {
            return ready(true);
        }
        let Some(own) = list.list.iter().find(|w| w.is_current && !w.is_main) else {
            return ready(false);
        };
        let gone = bridge.worktree_gone(own.path.clone(), self.call_options());
        // The repository can't be asked from here any more, so the main folder's files are.
        let main = list.list.iter().find(|w| w.is_main);
        let main = main.map_or_else(String::new, |w| w.path.clone());
        let moved = bridge.worktree_moved(own.clone(), main, self.call_options());
        let repo_id = repo_id.to_owned();
        let me = self.me.clone();
        Box::pin(async move {
            if !gone.await {
                return false;
            }
            let moved_to = moved.await;
            if let Some(store) = me.upgrade() {
                store.show_removed(&repo_id, moved_to);
            }
            true
        })
    }

    fn show_removed(&self, repo_id: &str, moved_to: Option<String>) {
        let shown = self.state().worktrees.get(repo_id).cloned();
        let Some(next) = shown.and_then(|l| l.without_own(moved_to)) else {
            return;
        };
        self.stop_worktrees(repo_id);
        self.forget_degraded(repo_id);
        self.update(|s| {
            s.worktrees.insert(repo_id.to_owned(), Arc::new(next));
            true
        });
        self.close_removed_tabs();
    }

    /// Closes the tabs behind the one in front whose own worktree was removed.
    pub(super) fn close_removed_tabs(&self) {
        let lists = self.state().worktrees.clone();
        for (repo_id, list) in &lists {
            if let Some(removed) = &list.removed {
                self.close_removed(repo_id, removed);
            }
        }
    }

    /// Looks whether the removed folder that `repo_id` showed is there again (a branch that was
    /// put back, a disk that is connected) and reads the repository again then.
    pub(super) fn look_for_removed(&self, repo_id: &str) {
        let shown = self.state().worktrees.get(repo_id).cloned();
        let removed = shown.and_then(|l| l.removed.clone());
        let (Some(row), Some(bridge)) = (removed, self.deps.bridge.clone()) else {
            return;
        };
        let gone = bridge.worktree_gone(row.path.clone(), self.call_options());
        let repo_id = repo_id.to_owned();
        let me = self.me.clone();
        self.spawn(async move {
            if gone.await {
                return;
            }
            let Some(store) = me.upgrade() else { return };
            let back = store.update(|s| {
                let Some(shown) = s.worktrees.get_mut(&repo_id) else {
                    return false;
                };
                let mut next = Worktrees::clone(shown);
                let Some(mut row) = next.removed.take() else {
                    return false;
                };
                if let Some(to) = row.moved_to.take() {
                    next.list.retain(|w| w.path != to);
                }
                next.list.push(row);
                *shown = Arc::new(Worktrees::new(next.list));
                true
            });
            if back {
                store.repo_changed(&repo_id, None, ChangedAreas::ALL);
                store.load_worktrees(&repo_id, Counts::All);
            }
        });
    }

    // ------------------------------------------------------------------ the tabs of a folder

    /// The tab in front shows the folder `path`.
    fn is_shown(&self, path: &str) -> bool {
        let s = self.state();
        let spellings = spellings_of(&s, path);
        s.active_tab()
            .and_then(|t| t.path.as_ref())
            .is_some_and(|p| spellings.contains(p))
    }

    /// A tab of the folder `path` holds a commit message that was not used yet.
    fn has_unsaved_message(&self, path: &str) -> bool {
        let s = self.state();
        let spellings = spellings_of(&s, path);
        let inner = self.inner();
        s.tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.path.as_ref().is_some_and(|p| spellings.contains(p)))
            .any(|(i, t)| {
                if i == s.active {
                    !s.summary.trim().is_empty() || !s.desc.trim().is_empty()
                } else {
                    inner.slices.get(&t.id).is_some_and(has_message)
                }
            })
    }

    /// Closes the tabs of the folder `path` (its repository and its Imagination). The future
    /// resolves when nothing reads the folder any more.
    fn close_folder_tabs(&self, path: &str) -> (Vec<ClosedTab>, BoxFuture<'static, ()>) {
        let spellings = spellings_of(&self.state(), path);
        let mut closed = Vec::new();
        let mut waits = Vec::new();
        loop {
            let s = self.state();
            let Some((at, tab)) = s.tabs.iter().enumerate().find(|(i, t)| {
                *i != s.active && t.path.as_ref().is_some_and(|p| spellings.contains(p))
            }) else {
                break;
            };
            let slice = self
                .inner()
                .slices
                .get(&tab.id)
                .cloned()
                .unwrap_or_else(empty_slice);
            closed.push(ClosedTab {
                at,
                tab: tab.clone(),
                slice,
            });
            waits.push(self.take_tab(at));
        }
        let wait = Box::pin(async move {
            for w in waits {
                w.await;
            }
        });
        (closed, wait)
    }

    /// Brings back the tabs closed for a removal that failed, in their places and with their
    /// commit message, behind the tab in front.
    fn reopen_tabs(&self, closed: Vec<ClosedTab>) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        let me = self.me.clone();
        let opts = self.call_options();
        Box::pin(async move {
            // The last one closed first, so each place is what it was.
            for ClosedTab {
                at,
                mut tab,
                mut slice,
            } in closed.into_iter().rev()
            {
                let mut opened = None;
                if tab.kind == TabKind::Repo {
                    let Some(asked) = me.upgrade().map(|store| store.next_seq()) else {
                        return;
                    };
                    let path = tab.path.clone().unwrap_or_default();
                    match bridge.open(path, opts.clone()).await {
                        Ok(snap) => {
                            slice.apply_snapshot(&snap);
                            tab = repo_tab(&snap);
                            opened = Some((snap, asked));
                        }
                        Err(e) => {
                            tracing::debug!(code = %e.code, "ui.store.reopenFailed");
                            continue;
                        }
                    }
                }
                let Some(store) = me.upgrade() else { return };
                store.update_with_inner(|s, inner| {
                    let at = at.min(s.tabs.len());
                    if let Some((snap, _)) = &opened {
                        s.authors
                            .extend(snap.authors.iter().map(|(k, v)| (k.clone(), v.clone())));
                    }
                    inner.slices.insert(tab.id.clone(), slice);
                    if s.active >= at {
                        s.active += 1;
                    }
                    s.tabs.insert(at, tab);
                    true
                });
                if let Some((snap, asked)) = opened {
                    store.after_repo_shown(&snap.repo_id, asked, snap.generations, false, false);
                }
            }
        })
    }

    // ------------------------------------------------------------------ opening one

    /// Says that worktrees need a real repository when the demo's tab is in front.
    fn only_in_real(&self) -> bool {
        let demo = self.state().in_demo();
        if demo {
            self.toast(IN_DEMO, ToastOptions::default());
        }
        demo
    }

    /// Opens the menu of the worktree in the folder `path` at a place in the window.
    pub fn open_worktree_menu(&self, path: &str, x: f64, y: f64) {
        self.close_menus();
        self.set(|s| {
            s.worktree_menu = Some(WorktreeMenu {
                x,
                y,
                path: path.to_owned(),
            });
        });
    }

    /// Opens the menu of a branch in the left panel, or of one that has no line of its own in the
    /// graph, at a place in the window: `name` without its `remote`.
    pub fn open_branch_menu(&self, name: &str, remote: Option<&str>, x: f64, y: f64) {
        self.close_menus();
        self.set(|s| {
            s.branch_menu = Some(BranchMenu {
                x,
                y,
                name: name.to_owned(),
                remote: remote.map(str::to_owned),
            });
        });
    }

    /// Opens the menu of the branch lane `li` of the demo, the one that its label in the graph
    /// has.
    pub fn open_lane_menu(&self, li: usize, x: f64, y: f64) {
        self.close_menus();
        self.set(|s| {
            s.ctx = Some(ContextMenu {
                x,
                y,
                id: None,
                lane: Some(li),
            });
        });
    }

    /// Runs an entry of the menu of the worktree in the folder `path`.
    /// [`Reveal`](WorktreeAction::Reveal) is the window's part: the demo has no folder to show,
    /// so it is told here whether to go on.
    pub fn run_worktree_action(&self, action: WorktreeAction, path: &str) -> bool {
        match action {
            WorktreeAction::Open => self.open_worktree(path),
            WorktreeAction::Terminal => self.open_worktree_terminal(path),
            WorktreeAction::Reveal => return !self.only_in_real(),
            WorktreeAction::CopyPath => self.copy_worktree_path(path),
            WorktreeAction::Lock => self.lock_worktree(path, None),
            WorktreeAction::Unlock => self.unlock_worktree(path),
            WorktreeAction::Remove => self.ask_remove_worktree(path),
            WorktreeAction::CleanUp => self.ask_clean_up_worktrees(),
        }
        true
    }

    /// The active repository and its worktree in the folder `path`.
    fn worktree_row(&self, path: &str) -> Option<(String, Worktree)> {
        let s = self.state();
        let repo_id = s.active_tab()?.repo_id.clone()?;
        let row = s.active_worktrees()?.at(path)?.clone();
        Some((repo_id, row))
    }

    /// Opens the worktree in the folder `path` of the active repository: its tab when it has
    /// one, else a new tab beside this repository's.
    pub fn open_worktree(&self, path: &str) {
        if self.only_in_real() {
            return;
        }
        if let Some((repo_id, _)) = self.worktree_row(path) {
            self.open_worktree_of(&repo_id, path);
        }
    }

    /// Opens the worktree in the folder `path` of the repository `repo_id`, whatever tab is in
    /// front: beside the repository's own tab while it is open.
    fn open_worktree_of(&self, repo_id: &str, path: &str) {
        let s = self.state();
        let row = s.worktrees.get(repo_id).and_then(|list| list.at(path));
        if let Some((row, why)) = row.and_then(|row| Some((row, row.why_not_open()?))) {
            self.toast(
                format!("{} can't be opened", row.name()),
                ToastOptions::with_icon("info").and_fix(format!("{why}: {path}")),
            );
            return;
        }
        self.spawn(self.open_beside(repo_id, path.to_owned()));
    }

    fn open_beside(&self, repo_id: &str, path: String) -> BoxFuture<'static, bool> {
        let s = self.state();
        let own = s
            .tabs
            .iter()
            .find(|t| t.repo_id.as_deref() == Some(repo_id));
        let place = own.map_or(TabPlace::End, |t| TabPlace::After(t.id.clone()));
        self.open_repository_at(path, place)
    }

    /// "Copy path" of a worktree.
    pub fn copy_worktree_path(&self, path: &str) {
        self.copy_text(path, path);
    }

    /// Opens a terminal in the folder of a worktree.
    pub fn open_worktree_terminal(&self, path: &str) {
        if self.only_in_real() {
            return;
        }
        if let Some(bridge) = self.deps.bridge.clone() {
            self.open_terminal_at(path.to_owned(), &bridge);
        }
    }

    /// Whether another worktree of the active repository uses `branch`, so that git would refuse
    /// to check it out or delete it here; then a toast says which one and offers to open it.
    /// The offer is about this repository, also when another tab is in front by then. The demo has
    /// the same words, and its button says that there is no folder to open.
    pub(super) fn held_by_worktree(&self, branch: &str) -> bool {
        let s = self.state();
        let Some(w) = s.worktree_of_branch(branch) else {
            return false;
        };
        let repo_id = s.active_tab().and_then(|t| t.repo_id.clone());
        let held = w.in_use(branch);
        let actions = |label: &str, run| {
            vec![ToastAction {
                label: label.to_owned(),
                run,
            }]
        };
        let options = ToastOptions::with_icon("info").and_ms(9000);
        if let (Some(why), Some(repo_id)) = (w.missing, repo_id.clone()) {
            let clean_up = actions(
                "Clean up",
                self.callback(move |store| store.ask_clean_up_of(&repo_id)),
            );
            let offered = w.is_forgettable() && !w.locked;
            self.toast(
                format!("{held}, but it can't be used"),
                options
                    .and_fix(format!("{}: {}", why.why(), w.path))
                    .and_actions(if offered { clean_up } else { Vec::new() }),
            );
            return true;
        }
        let path = w.path.clone();
        let open = self.callback(move |store| match &repo_id {
            Some(repo_id) => store.open_worktree_of(repo_id, &path),
            None => store.open_worktree(&path),
        });
        self.toast(held, options.and_actions(actions("Open it", open)));
        true
    }

    // ------------------------------------------------------------------ "New worktree"

    /// Opens "New worktree" for a new branch that starts at the checked-out branch or commit.
    pub fn open_new_worktree(&self) {
        let start = self
            .state()
            .worktree_repo()
            .map_or_else(String::new, |r| checked_out(&r));
        self.open_new_worktree_at(&start);
    }

    /// Opens "New worktree" for a new branch that starts at `start`: a branch, a tag or a
    /// commit.
    pub fn open_new_worktree_at(&self, start: &str) {
        self.show_new_worktree(|f| {
            start.clone_into(&mut f.start);
            start.clone_into(&mut f.asked);
        });
    }

    /// Opens "New worktree" for the existing branch `branch` (`origin/x` for a remote one).
    pub fn open_new_worktree_for(&self, branch: &str) {
        let here = self.state().worktree_repo().map(|r| checked_out(&r));
        self.show_new_worktree(|f| {
            f.new_branch = false;
            branch.clone_into(&mut f.branch);
            // "New branch" is one click away and starts where the tab stands.
            f.start = here.unwrap_or_default();
        });
    }

    fn show_new_worktree(&self, fill: impl FnOnce(&mut NewWorktree)) {
        let repo_id = match self.real() {
            Some(real) => real.repo_id,
            // The demo shows the dialog; only "Create worktree" needs a real repository.
            None if self.state().in_demo() => String::new(),
            None => return,
        };
        let mut form = NewWorktree::at(repo_id, "");
        fill(&mut form);
        self.set(|s| {
            s.new_worktree = Some(form);
            s.modal = Some(Modal::NewWorktree);
        });
        self.suggest_worktree_folder();
    }

    /// Changes the form and forgets what was wrong with `field`; ignored while the worktree is
    /// being made.
    fn edit_new_worktree(&self, field: WorktreeField, f: impl FnOnce(&mut NewWorktree)) {
        self.update(|s| {
            let Some(form) = open_form(s) else {
                return false;
            };
            f(form);
            form.errors.remove(&field);
            form.error = None;
            true
        });
    }

    /// "New branch" or "Existing branch" chosen.
    pub fn set_worktree_new_branch(&self, on: bool) {
        self.edit_new_worktree(WorktreeField::Name, |f| {
            f.new_branch = on;
            f.errors.clear();
        });
        self.suggest_worktree_folder();
    }

    /// The new branch's name typed.
    pub fn set_worktree_name(&self, name: impl Into<String>) {
        let name = name.into();
        self.edit_new_worktree(WorktreeField::Name, |f| f.name = name);
        self.suggest_worktree_folder();
    }

    /// Where the new branch starts chosen or typed.
    pub fn set_worktree_start(&self, start: impl Into<String>) {
        let start = start.into();
        self.edit_new_worktree(WorktreeField::Start, |f| f.start = start);
    }

    /// The existing branch chosen.
    pub fn set_worktree_branch(&self, branch: impl Into<String>) {
        let branch = branch.into();
        self.edit_new_worktree(WorktreeField::Branch, |f| f.branch = branch);
        self.suggest_worktree_folder();
    }

    /// The filter of the existing branches typed. When it hides the chosen branch, the first one
    /// shown that can be chosen takes its place, so that Enter does what the list says.
    pub fn set_worktree_filter(&self, filter: impl Into<String>) {
        let filter = filter.into();
        let choices = self.state().worktree_branch_choices();
        self.edit_new_worktree(WorktreeField::Branch, |f| {
            f.branch = chosen_after_filter(&matching_branches(&choices, &filter), &f.branch);
            f.filter = filter;
        });
        self.suggest_worktree_folder();
    }

    /// Up or Down in the filter: the next existing branch shown that can be chosen.
    pub fn step_worktree_branch(&self, down: bool) {
        let s = self.state();
        let Some(form) = &s.new_worktree else { return };
        let choices = s.worktree_branch_choices();
        let shown = matching_branches(&choices, &form.filter);
        if let Some(next) = step_branch(&shown, &form.branch, down) {
            self.set_worktree_branch(next);
        }
    }

    /// The folder typed; the branch no longer changes it. Emptied, it is suggested again.
    pub fn set_worktree_folder(&self, folder: impl Into<String>) {
        let folder = folder.into();
        self.edit_new_worktree(WorktreeField::Folder, |f| {
            f.folder_set = !folder.is_empty();
            f.folder = folder;
        });
    }

    /// "Choose…" beside the folder: the new worktree goes into a folder of its own inside the
    /// one picked.
    pub fn pick_worktree_folder(&self) {
        if self.only_in_real() {
            return;
        }
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let pending = bridge.pick_folder();
        let me = self.me.clone();
        self.spawn(async move {
            let Some(dir) = pending.await else { return };
            let Some(store) = me.upgrade() else { return };
            store.put_worktree_folder(true, |list, repo_path, branch| {
                folder_in(&dir, list, repo_path, branch)
            });
        });
    }

    /// Suggests the folder for the branch as it is now, unless one was typed or picked.
    fn suggest_worktree_folder(&self) {
        let set = self
            .state()
            .new_worktree
            .as_ref()
            .is_none_or(|f| f.folder_set);
        if !set {
            self.put_worktree_folder(false, suggested_folder);
        }
    }

    /// Puts the folder `make` gives into the form, then the first free one after it when
    /// something is there already.
    fn put_worktree_folder(
        &self,
        chosen: bool,
        make: impl FnOnce(&Worktrees, &str, &str) -> String,
    ) {
        let s = self.state();
        let (Some(form), Some(repo)) = (&s.new_worktree, s.worktree_repo()) else {
            return;
        };
        let list = s.active_worktrees().cloned().unwrap_or_default();
        let folder = make(&list, &repo.path, &form.branch_name(&repo));
        self.edit_new_worktree(WorktreeField::Folder, |f| {
            f.folder.clone_from(&folder);
            f.folder_set = chosen;
        });
        let Some(bridge) = self.deps.bridge.clone().filter(|_| !s.in_demo()) else {
            return;
        };
        let taken = list.list.into_iter().map(|w| w.path).collect();
        let pending = bridge.free_folder(folder.clone(), taken, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let (Ok(free), Some(store)) = (pending.await, me.upgrade()) else {
                return;
            };
            // Typing went on: the newer suggestion asks for itself.
            store.update(|s| match open_form(s) {
                Some(f) if f.folder == folder && f.folder != free => {
                    f.folder = free;
                    true
                }
                _ => false,
            });
        });
    }

    /// "Create worktree" or Enter: checks the form (what is wrong shows at each field and
    /// nothing is made), then adds the worktree and opens it beside this repository's tab. When
    /// git refuses, the dialog stays open with the reason.
    pub fn submit_new_worktree(&self) {
        let s = self.state();
        let (Some(form), Some(repo)) = (&s.new_worktree, s.worktree_repo()) else {
            return;
        };
        if form.running || s.modal != Some(Modal::NewWorktree) {
            return;
        }
        let list = s.worktree_rows().unwrap_or_default();
        let source = match form.source(&repo, &list) {
            Ok(source) => source,
            Err(errors) => {
                self.update(|s| {
                    open_form(s).is_some_and(|f| {
                        f.errors = errors;
                        true
                    })
                });
                return;
            }
        };
        let Some(bridge) = self.deps.bridge.clone().filter(|_| !s.in_demo()) else {
            self.close_worktree_dialog(Modal::NewWorktree);
            self.toast(IN_DEMO, ToastOptions::default());
            return;
        };
        let repo_id = form.repo_id.clone();
        let path = form.folder.trim().trim_end_matches(['/', '\\']).to_owned();
        self.update(|s| {
            open_form(s).is_some_and(|f| {
                f.running = true;
                f.errors.clear();
                f.error = None;
                true
            })
        });
        let free = bridge.free_folder(path.clone(), Vec::new(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let free = free.await;
            let run = {
                let Some(store) = me.upgrade() else { return };
                match free {
                    Ok(free) if free == path => {}
                    Ok(_) => {
                        store.new_worktree_failed(Some(WorktreeField::Folder), FOLDER_TAKEN);
                        return;
                    }
                    Err(e) => {
                        store.new_worktree_failed(Some(WorktreeField::Folder), &e.message);
                        return;
                    }
                }
                let name = folder_name(&path);
                // No Undo in the toast: the new tab in front has its own history of changes.
                let mut o = RunOptions::new(format!("Creating the worktree {name}"))
                    .done(format!("Created the worktree {name}"));
                o.on_fail = Some(Box::new(|store: &AppStore, e: BridgeError| {
                    // These two are about the place: no permission, inside the repository.
                    let place = matches!(e.code.as_str(), "Io" | "PreconditionFailed");
                    let field = place.then_some(WorktreeField::Folder);
                    store.new_worktree_failed(field, &e.message);
                }));
                store.run_in(
                    repo_id.clone(),
                    RepoOp::WorktreeAdd {
                        path: path.clone(),
                        source,
                    },
                    o,
                )
            };
            if run.await.is_none() {
                return;
            }
            let open = {
                let Some(store) = me.upgrade() else { return };
                store.close_worktree_dialog(Modal::NewWorktree);
                // The list shows what was just made: with two worktrees it is open unless the
                // user closed it.
                store.update(|s| {
                    if s.collapsed.get(WORKTREES_SECTION) == Some(&true) {
                        s.collapsed.remove(WORKTREES_SECTION);
                    }
                    s.reveal_worktree = Some(path.clone());
                    true
                });
                store.open_beside(&repo_id, path)
            };
            if !open.await {
                return;
            }
            let Some(store) = me.upgrade() else { return };
            // The tab may keep another spelling of the folder than the one that was typed.
            store.update(|s| {
                let shown = s.active_tab().and_then(|t| t.path.clone());
                let made = s.reveal_worktree.as_mut();
                made.zip(shown).is_some_and(|(made, shown)| {
                    let other = *made != shown;
                    *made = shown;
                    other
                })
            });
        });
    }

    fn new_worktree_failed(&self, field: Option<WorktreeField>, message: &str) {
        self.update(|s| {
            let Some(f) = s.new_worktree.as_mut() else {
                return false;
            };
            f.running = false;
            match field {
                Some(field) => {
                    f.errors.insert(field, message.to_owned());
                }
                None => f.error = Some(message.to_owned()),
            }
            true
        });
    }

    /// Closes the worktree dialog `modal` and forgets its form.
    fn close_worktree_dialog(&self, modal: Modal) {
        self.update(|s| {
            if s.modal == Some(modal) {
                s.modal = None;
            }
            if modal == Modal::NewWorktree {
                s.new_worktree.take().is_some()
            } else {
                s.remove_worktree.take().is_some()
            }
        });
    }

    // ------------------------------------------------------------------ removing one

    /// Asks whether to remove the worktree in the folder `path` of the active repository,
    /// saying what is lost. Nothing is removed before
    /// [`confirm_remove_worktree`](Self::confirm_remove_worktree). A locked one asks to unlock
    /// it first.
    pub fn ask_remove_worktree(&self, path: &str) {
        if self.only_in_real() {
            return;
        }
        let Some((repo_id, row)) = self.worktree_row(path) else {
            return;
        };
        if let Some(why) = row.why_not_remove() {
            self.info(why);
            return;
        }
        if row.locked {
            self.ask_unlock_to_remove(repo_id, &row);
            return;
        }
        if self.holds_another(&row) {
            return;
        }
        let question = RemoveWorktree {
            number: self.next_seq(),
            ..RemoveWorktree::of(repo_id, row)
        };
        self.set(|s| {
            s.remove_worktree = Some(question.clone());
            s.modal = Some(Modal::RemoveWorktree);
        });
        let Some(read) = self.read_loss(&question) else {
            return;
        };
        let me = self.me.clone();
        self.spawn(async move {
            let read = read.await;
            if let Some(store) = me.upgrade() {
                store.show_loss(&question, read, false);
            }
        });
    }

    /// Says so when the folder of another worktree is inside this one's, and would go with it.
    fn holds_another(&self, row: &Worktree) -> bool {
        let s = self.state();
        let Some(inner) = s.active_worktrees().and_then(|list| list.inside(row)) else {
            return false;
        };
        self.say_holds_another(inner.name(), row);
        true
    }

    fn say_holds_another(&self, inner: &str, row: &Worktree) {
        self.toast(
            format!(
                "The worktree {inner} is inside the folder of {}",
                row.name()
            ),
            ToastOptions::with_icon("info")
                .and_fix(format!("Remove {inner} first."))
                .and_ms(9000),
        );
    }

    fn ask_unlock_to_remove(&self, repo_id: String, row: &Worktree) {
        let (path, name) = (row.path.clone(), row.name().to_owned());
        let why = match row.lock_reason.as_deref().map(str::trim) {
            Some(reason) if !reason.is_empty() => format!("It is locked: {reason}."),
            _ => "It is locked, without a reason.".to_owned(),
        };
        let run = self.callback(move |store| {
            let unlock = store.run_in(
                repo_id.clone(),
                RepoOp::WorktreeUnlock { path: path.clone() },
                RunOptions::new(format!("Unlocking {}", folder_name(&path))),
            );
            let (me, path, repo_id) = (store.me.clone(), path.clone(), repo_id.clone());
            store.spawn(async move {
                if unlock.await.is_none() {
                    return;
                }
                let Some(store) = me.upgrade() else { return };
                // The list is being read again; the question needs the row unlocked now.
                store.update(|s| {
                    let Some(list) = s.worktrees.get_mut(&repo_id) else {
                        return false;
                    };
                    let list = Arc::make_mut(list);
                    let Some(w) = list.list.iter_mut().find(|w| w.path == path) else {
                        return false;
                    };
                    w.locked = false;
                    w.lock_reason = None;
                    true
                });
                store.ask_remove_worktree(&path);
            });
        });
        self.confirm(Confirm {
            title: format!("Unlock the worktree {name}?"),
            body: format!("{why} Unlock it first, then choose whether to remove it."),
            lost: Vec::new(),
            label: "Unlock".to_owned(),
            danger: false,
            undoable: true,
            run,
            alternative: None,
        });
    }

    /// Reads what removing the worktree of `question` loses.
    fn read_loss(
        &self,
        question: &RemoveWorktree,
    ) -> Option<BoxFuture<'static, BridgeResult<WorktreeLoss>>> {
        let bridge = self.deps.bridge.as_ref()?;
        Some(bridge.worktree_loss(
            question.repo_id.clone(),
            question.worktree.path.clone(),
            self.call_options(),
        ))
    }

    /// Puts what was read into the open question `asked`; `again` when it was answered and
    /// something changed since. An answer for an earlier question, or one that comes when the
    /// removal is on its way, changes nothing.
    fn show_loss(&self, asked: &RemoveWorktree, read: BridgeResult<WorktreeLoss>, again: bool) {
        let w = &asked.worktree;
        let open = self.state().remove_worktree.as_ref().is_some_and(|q| {
            q.number == asked.number && (again || q.stage != RemoveStage::Removing)
        });
        if !open {
            return;
        }
        if let Ok(loss) = &read
            && (loss.locked || !loss.worktrees.is_empty())
        {
            self.close_worktree_dialog(Modal::RemoveWorktree);
            self.load_worktrees(&asked.repo_id, Counts::New);
            if let Some(inner) = loss.worktrees.first() {
                self.say_holds_another(folder_name(inner), w);
            } else {
                self.error(
                    format!("The worktree {} was locked meanwhile", w.name()),
                    ToastOptions::default(),
                );
            }
            return;
        }
        let unsaved = self.has_unsaved_message(&w.path);
        self.update(|s| {
            let Some(q) = s
                .remove_worktree
                .as_mut()
                .filter(|q| q.number == asked.number)
            else {
                return false;
            };
            match read {
                Ok(loss) => {
                    if loss.branch != q.loss.branch {
                        q.delete_branch = false;
                    }
                    q.loss = loss;
                    q.stage = RemoveStage::Asking;
                }
                Err(e) => q.stage = RemoveStage::Unreadable(e.message),
            }
            q.unsaved = unsaved;
            q.again = again;
            true
        });
    }

    /// "Also delete the branch" toggled in the open question.
    pub fn set_worktree_delete_branch(&self, on: bool) {
        self.update(|s| match s.remove_worktree.as_mut() {
            Some(q) if q.can_remove() && q.branch().is_some() && q.delete_branch != on => {
                q.delete_branch = on;
                true
            }
            _ => false,
        });
    }

    /// The question was answered with yes. What is in the folder is read once more: when
    /// something would be lost that the question did not name, it is asked again. Else the
    /// worktree's tabs close and it is removed; with force only when the question named changes
    /// that git refuses to delete without it. When the removal fails the tabs come back.
    pub fn confirm_remove_worktree(&self) {
        let mut asked = None;
        self.update(|s| {
            let Some(q) = s.remove_worktree.as_mut().filter(|q| q.can_remove()) else {
                return false;
            };
            asked = Some(q.clone());
            q.stage = RemoveStage::Removing;
            true
        });
        let Some(question) = asked else { return };
        let Some(read) = self.read_loss(&question) else {
            return;
        };
        let me = self.me.clone();
        self.spawn(async move {
            let read = read.await;
            let (closed, wait, now) = {
                let Some(store) = me.upgrade() else { return };
                let named = |now: &WorktreeLoss| {
                    question.loss.covers(now, question.delete_branch)
                        && (question.unsaved || !store.has_unsaved_message(&question.worktree.path))
                };
                let now = match read {
                    Ok(now) if named(&now) => now,
                    other => {
                        store.show_loss(&question, other, true);
                        return;
                    }
                };
                let (closed, wait) = store.close_folder_tabs(&question.worktree.path);
                (closed, wait, now)
            };
            wait.await;
            let run = {
                let Some(store) = me.upgrade() else { return };
                let name = question.worktree.name().to_owned();
                let mut o = RunOptions::new(format!("Removing the worktree {name}"))
                    .done(format!("Removed the worktree {name}"))
                    .icon("delete")
                    .undoable();
                let failed = question.clone();
                o.on_fail = Some(Box::new(move |store: &AppStore, e: BridgeError| {
                    store.spawn(store.removal_failed(failed, closed, e));
                }));
                store.run_in(
                    question.repo_id.clone(),
                    RepoOp::WorktreeRemove {
                        path: question.worktree.path.clone(),
                        force: question.loss.needs_force() && now.needs_force(),
                        delete_branch: question.delete_branch,
                        force_delete_branch: question.delete_branch
                            && question.loss.branch_commits > 0,
                        agreed: now.fingerprint,
                    },
                    o,
                )
            };
            if run.await.is_some()
                && let Some(store) = me.upgrade()
            {
                store.close_worktree_dialog(Modal::RemoveWorktree);
            }
        });
    }

    /// A removal failed: its tabs come back, and the question is asked again when the reason is
    /// something it did not name (files changed in the last moment, or while the removal waited
    /// for another operation); else an error says why. When git can't delete every file (a
    /// folder without write permission) it forgets the worktree all the same and leaves the rest
    /// of the folder: the error says that.
    fn removal_failed(
        &self,
        question: RemoveWorktree,
        closed: Vec<ClosedTab>,
        error: BridgeError,
    ) -> BoxFuture<'static, ()> {
        let read = self.read_loss(&question);
        let me = self.me.clone();
        Box::pin(async move {
            let Some(reopen) = me.upgrade().map(|store| store.reopen_tabs(closed)) else {
                return;
            };
            reopen.await;
            let read = match read {
                Some(read) => read.await,
                None => return,
            };
            let forgotten = {
                let list = me.upgrade().and_then(|store| {
                    let bridge = store.deps.bridge.clone()?;
                    Some(bridge.worktrees(question.repo_id.clone(), store.call_options()))
                });
                match list {
                    Some(list) => list
                        .await
                        .is_ok_and(|l| l.iter().all(|w| w.path != question.worktree.path)),
                    None => return,
                }
            };
            let Some(store) = me.upgrade() else { return };
            let name = question.worktree.name();
            match read {
                _ if forgotten => {
                    store.close_worktree_dialog(Modal::RemoveWorktree);
                    store.error(
                        format!("Git forgot the worktree {name}, but could not delete its folder"),
                        ToastOptions::default().and_fix(error.message),
                    );
                }
                Ok(now)
                    if error.code == "Stale"
                        || !question.loss.covers(&now, question.delete_branch) =>
                {
                    store.show_loss(&question, Ok(now), true);
                }
                _ => {
                    store.close_worktree_dialog(Modal::RemoveWorktree);
                    store.error(
                        format!("Could not remove {name}"),
                        ToastOptions::default().and_fix(error.message),
                    );
                }
            }
        })
    }

    // ------------------------------------------------------------------ locking and cleaning up

    /// Locks the worktree in the folder `path`, so that git neither removes nor cleans it up;
    /// `reason` says why.
    pub fn lock_worktree(&self, path: &str, reason: Option<String>) {
        self.set_worktree_lock(
            path,
            RepoOp::WorktreeLock {
                path: path.to_owned(),
                reason: reason
                    .map(|r| r.trim().to_owned())
                    .filter(|r| !r.is_empty()),
            },
            ("Locking", "Locked"),
        );
    }

    /// Unlocks the worktree in the folder `path`.
    pub fn unlock_worktree(&self, path: &str) {
        self.set_worktree_lock(
            path,
            RepoOp::WorktreeUnlock {
                path: path.to_owned(),
            },
            ("Unlocking", "Unlocked"),
        );
    }

    fn set_worktree_lock(&self, path: &str, op: RepoOp, (doing, done): (&str, &str)) {
        if self.only_in_real() {
            return;
        }
        let Some((_, row)) = self.worktree_row(path) else {
            return;
        };
        if let Some(why) = row.why_not_lock() {
            self.info(why);
            return;
        }
        let name = row.name();
        self.run_detached(
            op,
            RunOptions::new(format!("{doing} {name}"))
                .done(format!("{done} the worktree {name}"))
                .undoable(),
        );
    }

    /// Asks whether git should forget the worktrees whose folder can't be used, naming them and
    /// what is lost with them. Locked ones stay.
    pub fn ask_clean_up_worktrees(&self) {
        if self.only_in_real() {
            return;
        }
        if let Some(real) = self.real() {
            self.ask_clean_up_of(&real.repo_id);
        }
    }

    /// The same for the repository `repo_id`, whatever tab is in front.
    fn ask_clean_up_of(&self, repo_id: &str) {
        match self.state().worktrees.get(repo_id) {
            Some(list) => {
                let missing: Vec<Worktree> = list.to_clean_up().cloned().collect();
                self.ask_clean_up(repo_id, &missing);
            }
            None => self.info("That repository is closed. Open it to clean up its worktrees"),
        }
    }

    fn ask_clean_up(&self, repo_id: &str, missing: &[Worktree]) {
        if missing.is_empty() {
            self.info("No worktree is missing");
            return;
        }
        let answer = |keep: bool| {
            let (repo_id, named) = (repo_id.to_owned(), missing.to_vec());
            self.callback(move |store| store.clean_up_worktrees(&repo_id, named.clone(), keep))
        };
        let loses = clean_up_loses(missing);
        let can_keep = with_loose_commits(missing).next().is_some()
            || missing.iter().any(|w| !w.set_aside.is_empty());
        self.confirm(Confirm {
            title: clean_up_title(missing).to_owned(),
            body: clean_up_text(missing),
            lost: clean_up_lost(missing),
            label: loses.map_or("Clean up".to_owned(), |what| format!("Lose the {what}")),
            danger: loses.is_some(),
            undoable: false,
            run: answer(false),
            alternative: can_keep.then(|| Alternative {
                label: "Keep on a branch".to_owned(),
                run: answer(true),
            }),
        });
    }

    /// Makes git forget the missing worktrees `named` by the question, after a branch was made
    /// for the commits and the changes that only they hold when `keep` says so. When others are
    /// missing by now, or they stand somewhere else, it is asked again with all of them.
    fn clean_up_worktrees(&self, repo_id: &str, named: Vec<Worktree>, keep: bool) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let repo_id = repo_id.to_owned();
        let pending = bridge.worktrees(repo_id.clone(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let read = pending.await;
            let (missing, branches) = {
                let Some(store) = me.upgrade() else { return };
                let now = match read {
                    Ok(list) => Worktrees::new(list),
                    Err(e) => {
                        store.error(
                            "Could not read the worktrees",
                            ToastOptions::default().and_fix(e.message),
                        );
                        return;
                    }
                };
                let missing: Vec<Worktree> = now.to_clean_up().cloned().collect();
                let all_named = missing.iter().all(|w| {
                    named.iter().any(|n| {
                        n.path == w.path
                            && n.missing == w.missing
                            && n.head == w.head
                            && n.loose_commits == w.loose_commits
                            && n.set_aside == w.set_aside
                            && n.set_aside_unread == w.set_aside_unread
                    })
                });
                if missing.is_empty() || !all_named {
                    store.load_worktrees(&repo_id, Counts::New);
                    store.ask_clean_up(&repo_id, &missing);
                    return;
                }
                let branches = if keep {
                    store.branches_to_keep(&repo_id, &missing)
                } else {
                    Vec::new()
                };
                (missing, branches)
            };
            for (name, at) in &branches {
                let Some(store) = me.upgrade() else { return };
                let made = store.run_in(
                    repo_id.clone(),
                    RepoOp::CreateBranch {
                        name: name.clone(),
                        at: at.clone(),
                        checkout: false,
                    },
                    RunOptions::new(format!("Creating the branch {name}")),
                );
                drop(store);
                // Without its branch nothing is forgotten; the error says why.
                if made.await.is_none() {
                    return;
                }
            }
            let Some(store) = me.upgrade() else { return };
            let forgot = match missing.as_slice() {
                [one] => format!("Git forgot the worktree {}", one.name()),
                many => format!("Git forgot {} worktrees", many.len()),
            };
            let kept: Vec<&str> = branches.iter().map(|(name, _)| name.as_str()).collect();
            let kept = (!kept.is_empty()).then(|| {
                let what = clean_up_loses(&missing).unwrap_or("commits");
                format!("The {what} are on {}", kept.join(", "))
            });
            let done = match &kept {
                Some(kept) => format!("{forgot}. {kept}"),
                None => forgot,
            };
            let mut o = RunOptions::new("Cleaning up worktrees").done(done);
            let asked = repo_id.clone();
            o.on_fail = Some(Box::new(move |store: &AppStore, e: BridgeError| {
                store.clean_up_failed(&asked, e);
                // The branches were made before git was asked, and they stay.
                if let Some(kept) = kept {
                    store.info(kept);
                }
            }));
            let paths = missing.into_iter().map(|w| w.path).collect();
            store.spawn(store.run_in(repo_id, RepoOp::WorktreePrune { paths }, o));
        });
    }

    /// Between the last look and the clean up a folder came back, or another one went missing
    /// that git would have forgotten too: what is missing now is asked about again.
    fn clean_up_failed(&self, repo_id: &str, e: BridgeError) {
        let Some(bridge) = self.deps.bridge.clone().filter(|_| e.code == "Stale") else {
            self.error(e.message, ToastOptions::default());
            return;
        };
        let pending = bridge.worktrees(repo_id.to_owned(), self.call_options());
        let repo_id = repo_id.to_owned();
        let me = self.me.clone();
        self.spawn(async move {
            let read = pending.await;
            let Some(store) = me.upgrade() else { return };
            match read {
                Ok(list) => {
                    let now = Worktrees::new(list);
                    let missing: Vec<Worktree> = now.to_clean_up().cloned().collect();
                    store.ask_clean_up(&repo_id, &missing);
                }
                Err(_) => store.error(e.message, ToastOptions::default()),
            }
        });
    }

    /// The new branches, each with the commit it is made at, for the commits and the changes set
    /// aside that only `missing` hold.
    fn branches_to_keep(&self, repo_id: &str, missing: &[Worktree]) -> Vec<(String, String)> {
        let s = self.state();
        let in_front = s.active_tab().and_then(|t| t.repo_id.as_deref()) == Some(repo_id);
        // Of a repository behind another tab git says itself when a name is taken.
        let repo = s.repo.as_ref().filter(|_| in_front);
        let mut taken: Vec<String> = repo
            .iter()
            .flat_map(|r| &r.branches)
            .map(|b| b.name.clone())
            .collect();
        let commits =
            with_loose_commits(missing).map(|w| (w, "", w.head.clone().unwrap_or_default()));
        let changes = missing.iter().flat_map(|w| {
            let each = w.set_aside.iter();
            each.map(move |s| (w, "-changes", s.commit.clone()))
        });
        commits
            .chain(changes)
            .map(|(w, what, at)| {
                let name = kept_branch_name(w, what, &taken);
                taken.push(name.clone());
                (name, at)
            })
            .collect()
    }
}
