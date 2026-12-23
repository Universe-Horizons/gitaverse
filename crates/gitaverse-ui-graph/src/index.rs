//! What the graph asks of the loaded commits beside where they stand
//! ([`History`](gitaverse_ui_model::history::History)): who descends from whom, the newest commit
//! of a lane, and the work folded into a merge. Built once per history, so a frame searches
//! nothing (rust-coding-standards.md §15.3).

use std::collections::HashMap;

use gitaverse_ui_model::{Commit, Fold};

/// The index of one history (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct GraphIndex {
    ids: HashMap<String, usize>,
    parents: Vec<Vec<usize>>,
    children: Vec<Vec<usize>>,
    /// The newest commit of each lane.
    newest: HashMap<usize, usize>,
    /// The fold of each merge commit that has one: position to index into the folds.
    folds: HashMap<usize, usize>,
}

impl GraphIndex {
    /// Indexes `commits` and the merge commits of `folds`.
    pub fn new(commits: &[Commit], folds: &[Fold]) -> Self {
        let ids: HashMap<String, usize> = commits
            .iter()
            .enumerate()
            .map(|(i, c)| (c.id.clone(), i))
            .collect();
        let mut parents = vec![Vec::new(); commits.len()];
        let mut children = vec![Vec::new(); commits.len()];
        let mut newest: HashMap<usize, usize> = HashMap::new();
        for (i, c) in commits.iter().enumerate() {
            let top = newest.entry(c.lane).or_insert(i);
            if commits[*top].col < c.col {
                *top = i;
            }
            for p in c.parents.iter().filter_map(|id| ids.get(id).copied()) {
                parents[i].push(p);
                children[p].push(i);
            }
        }
        let folds = folds
            .iter()
            .enumerate()
            .filter_map(|(k, f)| ids.get(&f.merge).map(|&pos| (pos, k)))
            .collect();
        Self {
            ids,
            parents,
            children,
            newest,
            folds,
        }
    }

    /// The position of commit `id`.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// The position of the newest commit of lane `lane`.
    pub fn newest_of(&self, lane: usize) -> Option<usize> {
        self.newest.get(&lane).copied()
    }

    /// The index into the folds of the merge commit at `pos`, when work is folded into it.
    pub fn fold_at(&self, pos: usize) -> Option<usize> {
        self.folds.get(&pos).copied()
    }

    /// The ancestors and descendants of commit `pos`, itself included, as a membership mask
    /// over commit positions (TS `lineage`).
    pub fn lineage(&self, pos: usize) -> Vec<bool> {
        let mut out = vec![false; self.parents.len()];
        if pos >= out.len() {
            return out;
        }
        out[pos] = true;
        for links in [&self.parents, &self.children] {
            let mut stack = vec![pos];
            while let Some(cur) = stack.pop() {
                for &next in &links[cur] {
                    if !out[next] {
                        out[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests;
