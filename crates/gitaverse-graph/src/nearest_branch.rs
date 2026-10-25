//! The nearest branch containing a commit. Port of `graph/nearest-branch.ts`.

use std::collections::HashMap;

use gitaverse_domain::RefName;
use gitaverse_kernel::Result;

use crate::commit_graph_store::GraphStoreView;
use crate::typed::{idx, js_cmp};

const UNSET: u32 = u32::MAX;

/// Finds the nearest branch containing a commit (F-015 "ghost branch").
///
/// A branch contains a commit when the commit is reachable from the branch tip. Among those,
/// the nearest is the one reached with the fewest merge hops (stepping to a non-first parent),
/// then the fewest commits, then the smallest ref name; so a commit on `main`'s first-parent
/// line resolves to `main` even when a feature branch that merged it is closer.
///
/// Computed lazily in one pass over the rows in display order (children before parents, which
/// topo and date order guarantee): each row's best answer is final once every row above it has
/// been processed. The resolver borrows the store, so it cannot outlive a store change.
pub struct NearestBranchResolver<'a, S: GraphStoreView + ?Sized> {
    store: &'a S,
    names: Vec<RefName>,
    /// Per row: merge hops, hops and the name index of the best tip so far.
    merges: Vec<u32>,
    hops: Vec<u32>,
    name: Vec<u32>,
    done: usize,
}

impl<S: GraphStoreView + ?Sized> std::fmt::Debug for NearestBranchResolver<'_, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NearestBranchResolver")
            .field("rows", &self.merges.len())
            .field("names", &self.names)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

impl<'a, S: GraphStoreView + ?Sized> NearestBranchResolver<'a, S> {
    /// A resolver over `store` with branch names by tip row (the caller picks local and/or
    /// remote branches). Tip rows out of range are ignored.
    pub fn new<'t>(store: &'a S, tips: impl IntoIterator<Item = (usize, &'t [RefName])>) -> Self {
        let n = store.len();
        let tips: Vec<(usize, &[RefName])> = tips.into_iter().collect();
        let mut names: Vec<RefName> = tips
            .iter()
            .flat_map(|(_, names)| names.iter().cloned())
            .collect();
        names.sort_by(|a, b| js_cmp(a.as_str(), b.as_str()));
        names.dedup();
        let index: HashMap<&str, u32> = names
            .iter()
            .zip(0u32..)
            .map(|(name, i)| (name.as_str(), i))
            .collect();
        let offers: Vec<(usize, u32)> = tips
            .iter()
            .filter(|(row, _)| *row < n)
            .flat_map(|(row, tip_names)| {
                tip_names
                    .iter()
                    .map(|name| (*row, index.get(name.as_str()).copied().unwrap_or(UNSET)))
            })
            .collect();
        drop(index);
        let mut this = Self {
            store,
            names,
            merges: vec![UNSET; n],
            hops: vec![UNSET; n],
            name: vec![UNSET; n],
            done: 0,
        };
        for (row, name) in offers {
            this.offer(row, 0, 0, name);
        }
        this
    }

    /// The nearest branch containing `row`, or `None` when no tip reaches it (or `row` is out of
    /// range).
    ///
    /// # Errors
    ///
    /// `Internal` when the store reports a defect while propagating.
    pub fn nearest(&mut self, row: usize) -> Result<Option<&RefName>> {
        if row >= self.merges.len() {
            return Ok(None);
        }
        while self.done <= row {
            self.propagate(self.done)?;
            self.done += 1;
        }
        let name = self.name.get(row).copied().unwrap_or(UNSET);
        Ok(if name == UNSET {
            None
        } else {
            self.names.get(idx(name))
        })
    }

    fn offer(&mut self, row: usize, merges: u32, hops: u32, name: u32) {
        let (Some(m), Some(h), Some(n)) = (
            self.merges.get(row).copied(),
            self.hops.get(row).copied(),
            self.name.get(row).copied(),
        ) else {
            return;
        };
        let better = merges < m || (merges == m && (hops < h || (hops == h && name < n)));
        if !better {
            return;
        }
        if let (Some(m), Some(h), Some(n)) = (
            self.merges.get_mut(row),
            self.hops.get_mut(row),
            self.name.get_mut(row),
        ) {
            (*m, *h, *n) = (merges, hops, name);
        }
    }

    fn propagate(&mut self, row: usize) -> Result<()> {
        let name = self.name.get(row).copied().unwrap_or(UNSET);
        if name == UNSET {
            return Ok(());
        }
        let merges = self.merges.get(row).copied().unwrap_or(UNSET);
        let hops = self
            .hops
            .get(row)
            .copied()
            .unwrap_or(UNSET)
            .saturating_add(1);
        let store = self.store;
        let n = self.merges.len();
        for (slot, &p) in store.parents_of(row)?.iter().enumerate() {
            let p = idx(p);
            // Unloaded parents (UNLOADED_ROW, which is >= any length) and order violations
            // (parent above child) cannot be propagated to.
            if p <= row || p >= n {
                continue;
            }
            let step = u32::from(slot != 0);
            self.offer(p, merges.saturating_add(step), hops, name);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "nearest_branch_tests.rs"]
mod tests;
