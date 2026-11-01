//! The changed-files trees and the composition bar (Rust addition, board A of the change map):
//! the working copy's line counts, the repository's layers, the "Tests under code" setting, and
//! the trees' expansion, filter, split and scope.

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_change_map::LayerMap;
use gitaverse_kernel::BoxFuture;

use super::{AppStore, Load};
use crate::bridge::ChangedAreas;
use crate::composition::Split;
use crate::file_tree::{TreeSide, TreeUi};
use crate::state::{AppState, FileArea, Selection, ToastOptions, WipScope};

fn ready() -> BoxFuture<'static, ()> {
    Box::pin(std::future::ready(()))
}

/// The tree state of `side` in `s`.
fn tree_ui(s: &mut AppState, side: TreeSide) -> &mut TreeUi {
    match side {
        TreeSide::Commit => &mut s.tree_ui.commit,
        TreeSide::Staged | TreeSide::Unstaged => &mut s.tree_ui.wip,
    }
}

impl AppStore {
    /// Loads the line counts of the working copy's staged and unstaged files of the active real
    /// repository, while its working changes are shown. A newer load supersedes a running one,
    /// and an answer to an older one is dropped.
    pub(super) fn load_wip_stats(&self) -> BoxFuture<'static, ()> {
        let Some((real, bridge)) = self.real_bridge() else {
            return ready();
        };
        if self.state().sel != Selection::Wip {
            return ready();
        }
        // A newer load cancels this one's token: its answer is dropped.
        let opts = self.superseding(Load::WipStats);
        let token = opts.cancel.clone();
        let staged = bridge.wip_stats(real.repo_id.clone(), FileArea::Staged, opts.clone());
        let unstaged = bridge.wip_stats(real.repo_id.clone(), FileArea::Unstaged, opts);
        let me = self.me.clone();
        let repo_id = real.repo_id;
        Box::pin(async move {
            let (staged, unstaged) = (staged.await, unstaged.await);
            let Some(store) = me.upgrade() else {
                return;
            };
            if token.is_cancelled() {
                return;
            }
            store.update(|s| {
                let same_repo = s
                    .active_tab()
                    .and_then(|t| t.repo_id.as_deref())
                    .is_some_and(|r| r == repo_id);
                if !same_repo {
                    return false;
                }
                let mut changed = false;
                match staged {
                    Ok(v) => {
                        s.wip_stats.staged = Some(v);
                        changed = true;
                    }
                    Err(e) => tracing::debug!(code = %e.code, "ui.store.wipStatsFailed"),
                }
                match unstaged {
                    Ok(v) => {
                        s.wip_stats.unstaged = Some(v);
                        changed = true;
                    }
                    Err(e) => tracing::debug!(code = %e.code, "ui.store.wipStatsFailed"),
                }
                if changed {
                    s.wip_stats.generation += 1;
                }
                changed
            });
        })
    }

    /// Reloads the working copy's line counts after a change of `changed` that can alter them
    /// (the files, the index or HEAD), or when they were never loaded. Nothing loads while the
    /// working changes are hidden.
    pub(super) fn refresh_wip_stats(&self, changed: ChangedAreas) -> BoxFuture<'static, ()> {
        let s = self.state();
        let missing = s.wip_stats.staged.is_none() || s.wip_stats.unstaged.is_none();
        let touched = changed.intersects(
            ChangedAreas::WORKTREE
                .union(ChangedAreas::INDEX)
                .union(ChangedAreas::HEAD),
        );
        if s.sel != Selection::Wip || !(missing || touched) {
            return ready();
        }
        self.load_wip_stats()
    }

    /// Loads the composition bar's layers of real repository `repo_id` (`ui.diffLayers`) into
    /// its tab. An invalid setting falls back to the built-in layers, with a toast.
    pub(super) fn load_layers(&self, repo_id: String) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready();
        };
        let pending = bridge.diff_layers(repo_id.clone(), self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            let spec = match result {
                Ok(spec) => spec,
                Err(e) => {
                    tracing::debug!(code = %e.code, "ui.store.diffLayersUnread");
                    return;
                }
            };
            let map = match LayerMap::from_spec(&spec) {
                Ok(map) => map,
                Err(e) => {
                    store.toast(
                        format!(
                            "The ui.diffLayers setting is invalid ({e}); using the built-in layers."
                        ),
                        ToastOptions::with_icon("warning"),
                    );
                    LayerMap::default_rules()
                }
            };
            let map = Arc::new(map);
            store.update_with_inner(|s, inner| {
                let Some(i) = s
                    .tabs
                    .iter()
                    .position(|t| t.repo_id.as_deref() == Some(repo_id.as_str()))
                else {
                    return false;
                };
                if i == s.active {
                    if *s.layer_map == *map {
                        return false;
                    }
                    s.layer_map = Arc::clone(&map);
                    return true;
                }
                if let Some(saved) = s.tabs.get(i).and_then(|t| inner.slices.get_mut(&t.id)) {
                    saved.layer_map = Arc::clone(&map);
                }
                false
            });
        })
    }

    /// Reads the "Tests under code" setting at startup.
    pub(super) fn load_tests_nested(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready();
        };
        let pending = bridge.tests_nested(self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            if let (Ok(on), Some(store)) = (pending.await, me.upgrade()) {
                store.apply_nest_tests(on);
            }
        })
    }

    /// Sets "Tests under code" in the window and every saved tab.
    fn apply_nest_tests(&self, on: bool) -> bool {
        self.update_with_inner(|s, inner| {
            if s.tree_ui.commit.nest_tests == on && s.tree_ui.wip.nest_tests == on {
                return false;
            }
            s.tree_ui.commit.nest_tests = on;
            s.tree_ui.wip.nest_tests = on;
            for saved in inner.slices.values_mut() {
                saved.tree_ui.commit.nest_tests = on;
                saved.tree_ui.wip.nest_tests = on;
            }
            true
        })
    }

    /// Turns "Tests under code" on or off and saves the setting (`ui.diffTestsNested`).
    pub fn set_nest_tests(&self, on: bool) {
        if !self.apply_nest_tests(on) {
            return;
        }
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let saved = bridge.set_tests_nested(on, self.call_options());
        self.spawn(async move {
            if let Err(e) = saved.await {
                tracing::debug!(code = %e.code, "ui.store.testsNestedUnsaved");
            }
        });
    }

    /// Flips "Tests under code".
    pub fn toggle_nest_tests(&self) {
        let on = !self.state().tree_ui.commit.nest_tests;
        self.set_nest_tests(on);
    }

    /// Opens a closed group of the tree of `side`, or closes an open one; `open_now` is whether
    /// it shows open now (groups follow the change's size until the user toggles them).
    pub fn toggle_tree_node(&self, side: TreeSide, key: &str, open_now: bool) {
        self.set_tree_nodes(side, &[Arc::from(key)], !open_now);
    }

    /// Opens (or closes) the groups `keys` of the tree of `side`: revealing a selected file,
    /// or the arrow keys.
    pub fn set_tree_nodes(&self, side: TreeSide, keys: &[Arc<str>], open: bool) {
        self.update(|s| {
            let ui = tree_ui(s, side);
            if keys.iter().all(|k| ui.overrides.get(k) == Some(&open)) {
                return false;
            }
            let mut next: BTreeMap<Arc<str>, bool> = (*ui.overrides).clone();
            for k in keys {
                next.insert(Arc::clone(k), open);
            }
            ui.overrides = Arc::new(next);
            true
        });
    }

    /// Sets the filter of the tree of `side`: part of a path, or `layer:<name>`,
    /// `kind:<code|test|docs>`, `package:<name>`.
    pub fn set_tree_filter(&self, side: TreeSide, text: &str) {
        self.update(|s| {
            let ui = tree_ui(s, side);
            if &*ui.filter == text {
                return false;
            }
            ui.filter = Arc::from(text);
            true
        });
    }

    /// A click on a segment of the composition bar: shows only its files (its filter key), or
    /// every file again when it is the filter already.
    pub fn filter_layer(&self, side: TreeSide, key: &str) {
        let s = self.state();
        let current = match side {
            TreeSide::Commit => Arc::clone(&s.tree_ui.commit.filter),
            TreeSide::Staged | TreeSide::Unstaged => Arc::clone(&s.tree_ui.wip.filter),
        };
        let next = if &*current == key { "" } else { key };
        self.set_tree_filter(side, next);
    }

    /// How the composition bar splits the change.
    pub fn set_composition_split(&self, split: Split) {
        self.update(|s| {
            let changed = s.tree_ui.split != split;
            s.tree_ui.split = split;
            changed
        });
    }

    /// Which working-copy files the composition bar splits.
    pub fn set_wip_scope(&self, scope: WipScope) {
        self.update(|s| {
            let changed = s.tree_ui.wip_scope != scope;
            s.tree_ui.wip_scope = scope;
            changed
        });
    }
}
