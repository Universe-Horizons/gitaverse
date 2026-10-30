//! Merged work (Rust addition, [`crate::fold`]): opening a merge's folded commits and the
//! "Show merged work" setting.

use gitaverse_kernel::BoxFuture;

use super::AppStore;
use super::slice::Slice;
use crate::bridge::ChangedAreas;
use crate::fold::{fold_merged, unfold_merged};
use crate::state::RightPanelMode;

impl AppStore {
    /// Selects merge commit `merge` and shows the commits folded into it in the details panel
    /// (a click on its chip, or Enter on the selected merge).
    pub fn open_fold(&self, merge: &str) {
        if self.state().fold_at(merge).is_none() {
            return;
        }
        if !self.state().sel.is_commit(merge) {
            self.select(merge);
        }
        self.set(|s| {
            s.right_open = true;
            s.rp = RightPanelMode::Auto;
        });
    }

    /// Reads the "Show merged work" setting at startup.
    pub(super) fn load_merged_setting(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return Box::pin(std::future::ready(()));
        };
        let pending = bridge.show_merged_work(self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            if let (Ok(on), Some(store)) = (pending.await, me.upgrade()) {
                store.update(|s| {
                    let changed = s.show_merged != on;
                    s.show_merged = on;
                    changed
                });
            }
        })
    }

    /// Turns "Show merged work" on or off: merged history on lanes named after its branches,
    /// or folded into its merge commits (the default). The setting is saved and every open
    /// repository is laid out again (the active one now, the others when shown); the demo
    /// folds or unfolds in place.
    pub fn toggle_merged_work(&self) {
        let on = !self.state().show_merged;
        self.update_with_inner(|s, inner| {
            s.show_merged = on;
            if s.active_tab().is_some_and(|t| t.id == DEMO_TAB) {
                let mut slice = Slice::take(s);
                show_merged_demo(&mut slice, on);
                slice.put(s);
            } else if let Some(saved) = inner.slices.get_mut(DEMO_TAB) {
                show_merged_demo(saved, on);
            }
            true
        });
        self.info(if on {
            "Showing merged work on its own lanes"
        } else {
            "Merged work folded into its merge commits"
        });
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let saved = bridge.set_show_merged_work(on, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = saved.await;
            let Some(store) = me.upgrade() else {
                return;
            };
            if let Err(e) = result {
                tracing::debug!(code = %e.code, "ui.store.showMergedWorkFailed");
            }
            let repos: Vec<String> = store
                .state()
                .tabs
                .iter()
                .filter_map(|t| t.repo_id.clone())
                .collect();
            for repo_id in repos {
                store.repo_changed(&repo_id, None, ChangedAreas::ALL);
            }
        });
    }
}

/// The id of the demo tab.
const DEMO_TAB: &str = "demo";

/// Folds or unfolds the demo history of `slice`, keeping its lane settings.
fn show_merged_demo(slice: &mut Slice, on: bool) {
    let commits = slice.commits.clone().into_vec();
    let lanes = slice.lanes.clone().into_vec();
    if on {
        if slice.folds.is_empty() {
            return;
        }
        let (commits, lanes) = unfold_merged(&commits, &lanes, &slice.folds);
        slice.commits = commits.into();
        slice.lanes = lanes.into();
        slice.folds = Vec::new().into();
    } else {
        let (mut commits, mut lanes) = (commits, lanes);
        let folded = fold_merged(&mut commits, &mut lanes);
        if folded.folds.is_empty() {
            return;
        }
        let map = |li: usize| folded.lane_map.get(li).copied().flatten();
        slice.head = map(slice.head).unwrap_or(0);
        slice.hidden = std::mem::take(&mut slice.hidden)
            .into_iter()
            .filter_map(|(li, h)| map(li).map(|n| (n, h)))
            .collect();
        slice.solo = slice.solo.and_then(map);
        slice.commits = commits.into();
        slice.lanes = lanes.into();
        slice.folds = folded.folds.into();
    }
}
