//! The vertical history of the active tab and the keys that move through it.

use std::collections::HashSet;
use std::sync::Arc;

use super::AppStore;
use crate::demo::short_sha;
use crate::fold::Fold;
use crate::graph::matches_search;
use crate::history::moves::Node;
use crate::history::{History, Row};
use crate::shared::Shared;
use crate::state::{AppState, Selection};
use crate::types::{Commit, Lane, Stash};

/// The last [`History`] and what it was computed from.
#[derive(Debug)]
pub(super) struct HistoryMemo {
    commits: Shared<Commit>,
    folds: Shared<Fold>,
    lanes: Shared<Lane>,
    visible: Vec<usize>,
    wip_lane: usize,
    head: Option<String>,
    stashes: Vec<Stash>,
    history: Arc<History>,
}

impl HistoryMemo {
    fn of(s: &AppState) -> Self {
        Self {
            commits: s.commits.clone(),
            folds: s.folds.clone(),
            lanes: s.lanes.clone(),
            visible: s.visible_lanes(),
            wip_lane: s.wip_lane(),
            head: s.head_commit_id().map(str::to_owned),
            stashes: s.stashes.clone(),
            history: Arc::new(History::of(s)),
        }
    }

    /// Whether `s` has the same history. The long lists are compared by identity.
    fn fits(&self, s: &AppState) -> bool {
        Shared::ptr_eq(&self.commits, &s.commits)
            && Shared::ptr_eq(&self.folds, &s.folds)
            && Shared::ptr_eq(&self.lanes, &s.lanes)
            && self.wip_lane == s.wip_lane()
            && self.head.as_deref() == s.head_commit_id()
            && self.stashes == s.stashes
            && self.visible == s.visible_lanes()
    }
}

impl AppStore {
    /// The vertical history of what `s` shows. Computed once per change of the commits, the
    /// folds, the stashes or the lanes shown; asking again costs nothing.
    pub fn history(&self, s: &AppState) -> Arc<History> {
        if let Some(memo) = self.inner().history.as_ref().filter(|m| m.fits(s)) {
            return Arc::clone(&memo.history);
        }
        // Outside the lock: a long history takes a moment.
        let memo = HistoryMemo::of(s);
        let history = Arc::clone(&memo.history);
        let old = self.inner().history.replace(memo);
        drop(old);
        history
    }

    /// Selects what the row below or above shows, whatever its branch (Down and Up, J and K).
    /// Above the newest commit are the working changes. A stash is stepped over.
    pub fn step_row(&self, down: bool) {
        self.step(|h, at| if down { h.below(at) } else { h.above(at) });
    }

    /// Selects the next older or newer commit of the same branch (Shift with Down and Up, J and
    /// K). Above HEAD's newest commit are the working changes.
    pub fn step_branch(&self, older: bool) {
        self.step(|h, at| if older { h.older(at) } else { h.newer(at) });
    }

    /// Goes to the lane on the right or left, at its commit nearest in time (Right and Left, L
    /// and H).
    pub fn step_lane(&self, right: bool) {
        self.step(|h, at| h.beside(at, right));
    }

    /// Goes to the newest (Home) or oldest loaded (End) commit of the selected branch. The working
    /// changes are already above HEAD's newest commit, so Home stays on them.
    pub fn step_branch_end(&self, newest: bool) {
        self.step(|h, at| {
            if newest {
                h.newest_of(at)
            } else {
                h.oldest_of(at)
            }
        });
    }

    /// Goes to the newest (Ctrl+Home) or oldest loaded (Ctrl+End) commit the graph shows.
    pub fn step_graph_end(&self, newest: bool) {
        let s = self.state();
        let history = self.history(&s);
        let target = if newest {
            history.newest()
        } else {
            history.oldest()
        };
        self.go_to_node(&s, target);
    }

    /// Selects the next commit below that the search finds, or above, and starts over at the end
    /// (Enter and Shift+Enter in the search). A merge stands for the work folded into it.
    pub fn step_match(&self, down: bool) {
        let s = self.state();
        let q = s.search.trim().to_lowercase();
        if q.is_empty() {
            return;
        }
        let found = |c: &Commit| matches_search(c, &q, short_sha, |a| s.author(a).name);
        let merges: HashSet<&str> = s
            .folds
            .iter()
            .filter(|f| f.commits.iter().any(found))
            .map(|f| f.merge.as_str())
            .collect();
        let history = self.history(&s);
        let rows = history.rows();
        let n = rows.len();
        let selected = match &s.sel {
            Selection::Wip => rows.iter().position(|r| *r == Row::Wip),
            Selection::Commit(id) => history
                .position(id)
                .or_else(|| history.position(s.drawn_id(id)))
                .and_then(|pos| history.place(pos))
                .map(|p| p.row),
        };
        // Without a row the search starts at the end it comes from.
        let at = selected.unwrap_or(if down { n.saturating_sub(1) } else { 0 });
        let hit = (1..=n)
            .map(|k| if down { (at + k) % n } else { (at + n - k) % n })
            .filter_map(|row| match rows.get(row) {
                Some(Row::Commit(pos)) => s.commits.get(*pos),
                _ => None,
            })
            .find(|c| merges.contains(c.id.as_str()) || found(c));
        if let Some(c) = hit {
            self.select(&c.id);
        }
    }

    /// Selects what `to` finds from the selection; nothing when the selected commit is not loaded.
    fn step(&self, to: impl FnOnce(&History, Node) -> Option<Node>) {
        let s = self.state();
        let history = self.history(&s);
        let from = match &s.sel {
            Selection::Wip => Some(Node::Wip),
            // A folded commit stands at its merge.
            Selection::Commit(id) => history
                .position(id)
                .or_else(|| history.position(s.drawn_id(id)))
                .map(Node::Commit),
        };
        self.go_to_node(&s, from.and_then(|from| to(&history, from)));
    }

    fn go_to_node(&self, s: &AppState, node: Option<Node>) {
        match node {
            Some(Node::Wip) => self.select_wip(),
            Some(Node::Commit(pos)) => {
                if let Some(c) = s.commits.get(pos) {
                    self.select(&c.id);
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests;
