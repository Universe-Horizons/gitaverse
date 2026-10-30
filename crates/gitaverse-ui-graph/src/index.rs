//! An index over the loaded commits that lets the Universe paint only what is on screen.
//!
//! TS rendered every commit, edge and label of the history as DOM on each render. The port
//! builds this index once per history (it only depends on the commits) and then asks it for
//! the columns, edges and month ticks inside the viewport, so a frame costs the same with 600
//! or 100,000 commits (rust-coding-standards.md §15.3, rust-port-plan.md §5 wave 6 spike).
//! Lineage (the hovered commit's ancestors and descendants) also runs on the index, over
//! commit positions instead of id strings.

use std::collections::{BTreeMap, HashMap};

use gitaverse_ui_model::demo::{civil_utc, month_name};
use gitaverse_ui_model::{Commit, Fold};

/// Edges per block of the edge index; each block records the furthest column its edges reach.
const EDGE_BLOCK: usize = 64;

/// A parent → child link of the graph (TS: one `c.parents.forEach((pid, k) => …)` step).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    /// Position of the child in the commit list.
    pub child: usize,
    /// Position of the parent in the commit list.
    pub parent: usize,
    /// True for the first parent (TS `k === 0`).
    pub first_parent: bool,
    /// The smaller of the two columns.
    pub lo: u32,
    /// The larger of the two columns.
    pub hi: u32,
}

/// A month tick: the column of the first commit of a calendar month (TS `monthTicks`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tick {
    /// The column.
    pub col: u32,
    /// `Apr 2026`.
    pub label: String,
}

/// The index of one history (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct GraphIndex {
    ids: HashMap<String, usize>,
    /// Commit positions sorted by column (ties keep list order).
    by_col: Vec<usize>,
    /// The column of each entry of `by_col`.
    cols: Vec<u32>,
    parents: Vec<Vec<usize>>,
    children: Vec<Vec<usize>>,
    /// Edges sorted by `lo`.
    edges: Vec<Edge>,
    /// Per block of [`EDGE_BLOCK`] edges: the smallest `lo` and the largest `hi`.
    blocks: Vec<(u32, u32)>,
    /// Per lane: the first and last column of its commits.
    lane_spans: BTreeMap<usize, (u32, u32)>,
    ticks: Vec<Tick>,
    /// The fold of each merge commit that has one: position to index into the folds.
    folds: HashMap<usize, usize>,
}

impl GraphIndex {
    /// Indexes `commits`.
    pub fn new(commits: &[Commit]) -> Self {
        Self::with_folds(commits, &[])
    }

    /// Indexes `commits` and the merge commits of `folds` (built once per history, so a frame
    /// finds a star's fold without searching).
    pub fn with_folds(commits: &[Commit], folds: &[Fold]) -> Self {
        let ids: HashMap<String, usize> = commits
            .iter()
            .enumerate()
            .map(|(i, c)| (c.id.clone(), i))
            .collect();
        let mut by_col: Vec<usize> = (0..commits.len()).collect();
        by_col.sort_by_key(|&i| commits[i].col);
        let cols = by_col.iter().map(|&i| commits[i].col).collect();

        let mut parents = vec![Vec::new(); commits.len()];
        let mut children = vec![Vec::new(); commits.len()];
        let mut edges = Vec::new();
        let mut lane_spans: BTreeMap<usize, (u32, u32)> = BTreeMap::new();
        for (i, c) in commits.iter().enumerate() {
            lane_spans
                .entry(c.lane)
                .and_modify(|(lo, hi)| {
                    *lo = (*lo).min(c.col);
                    *hi = (*hi).max(c.col);
                })
                .or_insert((c.col, c.col));
            for (k, pid) in c.parents.iter().enumerate() {
                let Some(&p) = ids.get(pid) else {
                    continue;
                };
                parents[i].push(p);
                children[p].push(i);
                let pc = commits[p].col;
                edges.push(Edge {
                    child: i,
                    parent: p,
                    first_parent: k == 0,
                    lo: pc.min(c.col),
                    hi: pc.max(c.col),
                });
            }
        }
        edges.sort_by_key(|e| e.lo);
        let blocks = edges
            .chunks(EDGE_BLOCK)
            .map(|chunk| {
                let lo = chunk.first().map_or(0, |e| e.lo);
                let hi = chunk.iter().map(|e| e.hi).max().unwrap_or(0);
                (lo, hi)
            })
            .collect();

        let mut ticks = Vec::new();
        let mut last: Option<(i64, usize)> = None;
        for &i in &by_col {
            let c = &commits[i];
            let d = civil_utc(c.ts);
            let month = (d.year, d.month);
            if last != Some(month) {
                last = Some(month);
                ticks.push(Tick {
                    col: c.col,
                    label: format!("{} {}", month_name(d.month), d.year),
                });
            }
        }

        let folds = folds
            .iter()
            .enumerate()
            .filter_map(|(k, f)| ids.get(&f.merge).map(|&pos| (pos, k)))
            .collect();

        Self {
            ids,
            by_col,
            cols,
            parents,
            children,
            edges,
            blocks,
            lane_spans,
            ticks,
            folds,
        }
    }

    /// The index into the folds of the merge commit at `pos`, when work is folded into it.
    pub fn fold_at(&self, pos: usize) -> Option<usize> {
        self.folds.get(&pos).copied()
    }

    /// The position of commit `id`.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// The number of commits.
    pub fn len(&self) -> usize {
        self.by_col.len()
    }

    /// True without commits.
    pub fn is_empty(&self) -> bool {
        self.by_col.is_empty()
    }

    /// The highest column, -1 without commits (TS `maxCol`).
    pub fn max_col(&self) -> i64 {
        self.cols.last().map_or(-1, |&c| i64::from(c))
    }

    /// Positions of the commits whose column is in `lo..=hi`, by column.
    pub fn commits_in(&self, lo: u32, hi: u32) -> &[usize] {
        &self.by_col[self.ranks_in(lo, hi)]
    }

    /// The commits whose column is in `lo..=hi`, by column, each as `(rank, position)`: the
    /// rank is the commit's 0-based place in the column order of the whole history (oldest
    /// first, ties in list order), which the graph reports as its position in the commit list
    /// (rust-coding-standards.md §15.5).
    pub fn ranked_commits_in(&self, lo: u32, hi: u32) -> impl Iterator<Item = (usize, usize)> {
        let ranks = self.ranks_in(lo, hi);
        let start = ranks.start;
        self.by_col[ranks]
            .iter()
            .enumerate()
            .map(move |(i, &pos)| (start + i, pos))
    }

    /// The range of ranks whose column is in `lo..=hi`.
    fn ranks_in(&self, lo: u32, hi: u32) -> std::ops::Range<usize> {
        let start = self.cols.partition_point(|&c| c < lo);
        let end = self.cols.partition_point(|&c| c <= hi);
        start..end.max(start)
    }

    /// The edges that cross the columns `lo..=hi`, in index order.
    pub fn edges_in(&self, lo: u32, hi: u32) -> Vec<Edge> {
        let mut out = Vec::new();
        for (b, &(block_lo, block_hi)) in self.blocks.iter().enumerate() {
            if block_lo > hi {
                break;
            }
            if block_hi < lo {
                continue;
            }
            let start = b * EDGE_BLOCK;
            let end = (start + EDGE_BLOCK).min(self.edges.len());
            out.extend(
                self.edges[start..end]
                    .iter()
                    .filter(|e| e.lo <= hi && e.hi >= lo)
                    .copied(),
            );
        }
        out
    }

    /// The number of edges.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// The first and last column of lane `lane`'s commits (TS `laneCommits(…)[0]` and its last
    /// entry); `None` for an empty lane.
    pub fn lane_span(&self, lane: usize) -> Option<(u32, u32)> {
        self.lane_spans.get(&lane).copied()
    }

    /// The month ticks, by column (TS `monthTicks`).
    pub fn ticks(&self) -> &[Tick] {
        &self.ticks
    }

    /// The month ticks whose column is in `lo..=hi`.
    pub fn ticks_in(&self, lo: u32, hi: u32) -> &[Tick] {
        let start = self.ticks.partition_point(|t| t.col < lo);
        let end = self.ticks.partition_point(|t| t.col <= hi);
        &self.ticks[start..end.max(start)]
    }

    /// The ancestors and descendants of commit `pos`, itself included, as a membership mask
    /// over commit positions (TS `lineage`).
    pub fn lineage(&self, pos: usize) -> Vec<bool> {
        let mut out = vec![false; self.parents.len()];
        if pos >= out.len() {
            return out;
        }
        out[pos] = true;
        let mut stack = vec![pos];
        while let Some(cur) = stack.pop() {
            for &p in &self.parents[cur] {
                if !out[p] {
                    out[p] = true;
                    stack.push(p);
                }
            }
        }
        let mut down = vec![pos];
        while let Some(cur) = down.pop() {
            for &k in &self.children[cur] {
                if !out[k] {
                    out[k] = true;
                    down.push(k);
                }
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests;
