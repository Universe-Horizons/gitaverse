//! Graph rows as the UI reads them: the laid-out commits of a store with the synthetic rows
//! (WIP per worktree, stashes) inserted directly above the commit they hang off (port of
//! `queries/graph-rows.ts`).
//!
//! View rows vs store rows: synthetic row `i` is inserted before store row `at[i]`, so its view
//! row is `at[i] + i` and store row `s` is at view row `s + #{i : at[i] <= s}`. Edges of store
//! rows are re-targeted to view rows; synthetic rows get their own edges:
//!
//! - every line passing between store rows `s - 1` and `s` continues straight through the
//!   synthetic rows inserted there (same column, same target);
//! - each synthetic row of a group above store row `s` draws a line straight down its own
//!   column and joins the commit's column on the group's last row. The row right above the
//!   commit uses the commit's own column when no line already arrives there (the usual
//!   WIP-above-HEAD look); the others take columns right of every column in use there.

use std::collections::{BTreeMap, HashSet};

use gitaverse_domain::{Identity, Oid};
use gitaverse_graph::{
    Edge, EdgeKind, GraphStoreView, OwnedLaneRows, RowLabel, RowLabels, SyntheticRow, UNLOADED_ROW,
    row_edges,
};
use gitaverse_kernel::{AppError, Result};
use serde::Serialize;

/// One row of the graph view.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphRow {
    /// The commit id. A synthetic row carries its stash commit, or for a WIP row the commit it
    /// hangs off (the all-zero id on an unborn branch).
    pub oid: Oid,
    /// Column of the node.
    pub lane: u16,
    /// Colour id, stable along a line.
    pub color: u16,
    /// Segments between this row and the next one; `to_row` is a view row or `UNLOADED_ROW`.
    pub edges: Vec<Edge>,
    /// Author id in [`GraphRowsView::authors`]; -1 for synthetic rows.
    pub author_id: i64,
    /// Author time, Unix seconds (stash time for a stash row, 0 for a WIP row).
    pub time: i64,
    /// The subject (the stash message for a stash row, empty for a WIP row).
    pub subject: String,
    /// The commit is a merge in git.
    pub is_merge: bool,
    /// The row's labels.
    pub labels: Vec<RowLabel>,
    /// The synthetic row this view row shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synthetic: Option<SyntheticRow>,
}

/// A window of rows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphRowsView {
    /// View row of `rows[0]`.
    pub from: usize,
    /// The rows.
    pub rows: Vec<GraphRow>,
    /// The identities of the author ids used by `rows` (additive to the plan's sketch).
    pub authors: BTreeMap<u32, Identity>,
}

/// Where the synthetic rows of a view go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    /// Synthetic rows in view order.
    pub(crate) rows: Vec<SyntheticRow>,
    /// Store row each synthetic row is inserted before (non-decreasing).
    pub(crate) at: Vec<usize>,
    /// Whether the row's parent commit is laid out (it then has a line to it).
    pub(crate) anchored: Vec<bool>,
}

fn parent_of(row: &SyntheticRow) -> Option<&Oid> {
    match row {
        SyntheticRow::Wip(w) => w.parent.as_ref(),
        SyntheticRow::Stash(s) => Some(&s.parent),
    }
}

/// Places `synthetic` (in display order: WIP rows, then stashes newest first) directly above
/// their parent commits among the first `laid_out` store rows. A WIP row without a parent
/// (unborn branch) goes on top; rows whose parent is not laid out (filtered out or not loaded
/// yet) are left out.
pub(crate) fn place_synthetic(
    synthetic: &[SyntheticRow],
    index_of: impl Fn(&Oid) -> Option<usize>,
    laid_out: usize,
) -> Placement {
    let len = i64::try_from(synthetic.len()).unwrap_or(i64::MAX);
    let mut placed: Vec<(usize, i64, bool, &SyntheticRow)> = Vec::new();
    for (order, row) in synthetic.iter().enumerate() {
        let order = i64::try_from(order).unwrap_or(i64::MAX);
        match parent_of(row) {
            None => {
                // Above everything, before rows anchored at row 0 (it has no line to cross
                // them).
                if matches!(row, SyntheticRow::Wip(_)) {
                    placed.push((0, order - len, false, row));
                }
            }
            Some(parent) => {
                if let Some(at) = index_of(parent).filter(|at| *at < laid_out) {
                    placed.push((at, order, true, row));
                }
            }
        }
    }
    placed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    Placement {
        rows: placed.iter().map(|p| p.3.clone()).collect(),
        at: placed.iter().map(|p| p.0).collect(),
        anchored: placed.iter().map(|p| p.2).collect(),
    }
}

/// Number of synthetic rows inserted at or before store row `s` (`at[i] <= s`).
fn inserted_through(p: &Placement, s: usize) -> usize {
    p.at.partition_point(|at| *at <= s)
}

/// The view row of store row `s`.
pub(crate) fn view_of_store(p: &Placement, s: usize) -> usize {
    s + inserted_through(p, s)
}

/// An edge target (store row or `UNLOADED_ROW`) as a view row (`UNLOADED_ROW` stays as is).
pub(crate) fn retarget(p: &Placement, to_row: u32) -> u32 {
    if to_row == UNLOADED_ROW {
        return UNLOADED_ROW;
    }
    let s = usize::try_from(to_row).unwrap_or(usize::MAX);
    u32::try_from(view_of_store(p, s)).unwrap_or(UNLOADED_ROW)
}

/// Number of synthetic rows whose view row is below `v` (first synthetic at or after `v`).
fn synthetic_before(p: &Placement, v: usize) -> usize {
    let mut lo = 0;
    let mut hi = p.at.len();
    while lo < hi {
        let mid = usize::midpoint(lo, hi);
        if p.at.get(mid).copied().unwrap_or(0) + mid < v {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// What view row `v` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocatedRow {
    /// Store row `row`.
    Store(usize),
    /// Synthetic row `index` of the placement.
    Synthetic(usize),
}

/// Maps view row `v` (`0 <= v < laid_out + p.rows.len()`) to a store or synthetic row.
pub(crate) fn locate(p: &Placement, v: usize) -> LocatedRow {
    let j = synthetic_before(p, v);
    if p.at.get(j).is_some_and(|at| at + j == v) {
        LocatedRow::Synthetic(j)
    } else {
        LocatedRow::Store(v - j)
    }
}

/// What [`build_rows`] reads.
pub(crate) struct RowSource<'a> {
    pub(crate) store: &'a dyn GraphStoreView,
    pub(crate) lanes: Option<&'a OwnedLaneRows>,
    pub(crate) labels: &'a RowLabels,
    pub(crate) placement: &'a Placement,
    /// The all-zero object id of the repository's format (WIP rows on an unborn branch).
    pub(crate) null_oid: Oid,
}

/// Total view rows of a source with `laid_out` store rows and `placement`.
pub(crate) fn view_length(laid_out: usize, placement: &Placement) -> usize {
    laid_out + placement.rows.len()
}

fn edges_of(lanes: &OwnedLaneRows, r: usize) -> Vec<Edge> {
    row_edges(&lanes.as_rows(), r)
}

/// Group of synthetic rows inserted above one store row: `(first, last)` synthetic indices.
/// Rows without a parent line (unborn WIP) form their own group, placed first.
fn group_of(p: &Placement, index: usize) -> (usize, usize) {
    let at = p.at.get(index).copied();
    let anchored = p.anchored.get(index).copied();
    let same = |i: usize| p.at.get(i).copied() == at && p.anchored.get(i).copied() == anchored;
    let mut first = index;
    while first > 0 && same(first - 1) {
        first -= 1;
    }
    let mut last = index;
    while last + 1 < p.at.len() && same(last + 1) {
        last += 1;
    }
    (first, last)
}

/// The view rows `[from, to)` of `src` (callers clamp the window to [`view_length`]) and the
/// identities of their authors.
///
/// # Errors
///
/// `Internal` when the store or the placement is inconsistent (a defect).
pub(crate) fn build_rows(
    src: &RowSource<'_>,
    from: usize,
    to: usize,
) -> Result<(Vec<GraphRow>, BTreeMap<u32, Identity>)> {
    let mut rows = Vec::with_capacity(to.saturating_sub(from));
    let mut authors = BTreeMap::new();
    let store = src.store;
    let p = src.placement;
    for v in from..to {
        match locate(p, v) {
            LocatedRow::Store(s) => {
                let oid = store.oid_at(s)?;
                let author_id = store.author_at(s)?;
                if let std::collections::btree_map::Entry::Vacant(e) = authors.entry(author_id) {
                    e.insert(store.authors().get(author_id)?.clone());
                }
                let lane = src.lanes.and_then(|l| l.lane.get(s).copied()).unwrap_or(0);
                let color = src.lanes.and_then(|l| l.color.get(s).copied()).unwrap_or(0);
                let edges = src.lanes.map_or_else(Vec::new, |l| {
                    edges_of(l, s)
                        .into_iter()
                        .map(|e| Edge {
                            to_row: retarget(p, e.to_row),
                            ..e
                        })
                        .collect()
                });
                let labels = src.labels.get(&oid).cloned().unwrap_or_default();
                rows.push(GraphRow {
                    oid,
                    lane,
                    color,
                    edges,
                    author_id: i64::from(author_id),
                    time: i64::from(store.time_at(s)?),
                    subject: store.subject_at(s)?.to_owned(),
                    is_merge: store.is_merge_at(s)?,
                    labels,
                    synthetic: None,
                });
            }
            LocatedRow::Synthetic(index) => rows.push(synthetic_row(src, index)?),
        }
    }
    Ok((rows, authors))
}

fn lane16(n: i64) -> u16 {
    u16::try_from(n.max(0)).unwrap_or(u16::MAX)
}

fn synthetic_row(src: &RowSource<'_>, index: usize) -> Result<GraphRow> {
    let p = src.placement;
    let row = p
        .rows
        .get(index)
        .ok_or_else(|| AppError::internal("synthetic row index out of range"))?;
    let s = p.at.get(index).copied().unwrap_or(0);
    let lanes = src.lanes;
    let anchored = p.anchored.get(index).copied().unwrap_or(false) && lanes.is_some();
    let (first, last) = group_of(p, index);
    let mut through: Vec<Edge> = Vec::new();
    if let Some(l) = lanes
        && s > 0
    {
        let mut seen: HashSet<(u16, u32, EdgeKind)> = HashSet::new();
        for e in edges_of(l, s - 1) {
            if !seen.insert((e.to_lane, e.to_row, e.kind)) {
                continue;
            }
            through.push(Edge {
                from_lane: e.to_lane,
                to_lane: e.to_lane,
                to_row: retarget(p, e.to_row),
                kind: e.kind,
            });
        }
    }
    let commit_lane: i64 = if anchored {
        lanes
            .and_then(|l| l.lane.get(s).copied())
            .map_or(0, i64::from)
    } else {
        0
    };
    let busy: HashSet<u16> = through.iter().map(|e| e.from_lane).collect();
    let mut max_lane: i64 = if anchored { commit_lane } else { -1 };
    for lane in &busy {
        max_lane = max_lane.max(i64::from(*lane));
    }
    let last_uses_commit_lane = anchored && !busy.contains(&lane16(commit_lane));
    let offset = |i: usize| i64::try_from(i - first).unwrap_or(i64::MAX);
    let lane_of = |i: usize| -> i64 {
        if !anchored {
            return (max_lane + 1).max(0) + offset(i);
        }
        if i == last && last_uses_commit_lane {
            return commit_lane;
        }
        max_lane + 1 + offset(i)
    };
    let lane = lane16(lane_of(index));
    let mut edges = through;
    if anchored {
        let target = u32::try_from(view_of_store(p, s)).unwrap_or(UNLOADED_ROW);
        for i in first..=index {
            let own = lane16(lane_of(i));
            edges.push(Edge {
                from_lane: own,
                to_lane: if index == last {
                    lane16(commit_lane)
                } else {
                    own
                },
                to_row: target,
                kind: EdgeKind::Parent,
            });
        }
    }
    let color = if anchored {
        lanes.and_then(|l| l.color.get(s).copied()).unwrap_or(0)
    } else {
        0
    };
    let (oid, time, subject) = match row {
        SyntheticRow::Stash(stash) => (stash.oid.clone(), stash.time, stash.message.clone()),
        SyntheticRow::Wip(wip) => (
            wip.parent.clone().unwrap_or_else(|| src.null_oid.clone()),
            0,
            String::new(),
        ),
    };
    Ok(GraphRow {
        oid,
        lane,
        color,
        edges,
        author_id: -1,
        time,
        subject,
        is_merge: false,
        labels: Vec::new(),
        synthetic: Some(row.clone()),
    })
}

#[cfg(test)]
#[path = "graph_rows_tests.rs"]
mod tests;
