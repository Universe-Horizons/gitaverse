//! Executable layout invariants (testing.md §6, `LaneLayout` row) shared by the property tests.
//! Port of `graph/__fixtures__/invariants.ts`. Each checker returns a list of violations (empty
//! when the rows are valid). Like `test_fixtures`, it names only crate-root items.

use std::collections::HashSet;

use crate::test_fixtures::edges_at;
use crate::{EdgeKind, GraphStoreView, LaneRows, UNLOADED_ROW};

/// No two live lines share a column at the same row:
/// - lines passing through row r (segments leaving a column other than the commit's) leave
///   distinct columns;
/// - every segment leaves either the commit's column or a column some line of the band above
///   arrived in (lines are continuous);
/// - a line that does not end at row r + 1 never arrives in the column of the commit at r + 1;
/// - a line that ends at row r + 1 arrives in that commit's column.
pub(crate) fn lane_uniqueness_violations(rows: &LaneRows<'_>) -> Vec<String> {
    let mut bad = Vec::new();
    let n = rows.lane.len();
    for r in 0..n {
        let commit_col = rows.lane[r];
        let edges = edges_at(rows, r);
        let above = if r > 0 {
            edges_at(rows, r - 1)
        } else {
            Vec::new()
        };
        let arrived: Vec<u16> = {
            let mut seen = HashSet::new();
            above
                .iter()
                .filter(|e| e.to_row as usize != r)
                .map(|e| e.to_lane)
                .filter(|c| seen.insert(*c))
                .collect()
        };
        let passing: Vec<u16> = edges
            .iter()
            .filter(|e| e.from_lane != commit_col)
            .map(|e| e.from_lane)
            .collect();
        if passing.iter().collect::<HashSet<_>>().len() != passing.len() {
            bad.push(format!("row {r}: two lines leave one column"));
        }
        for c in &passing {
            if !arrived.contains(c) {
                bad.push(format!(
                    "row {r}: line leaves column {c} where no line arrived"
                ));
            }
        }
        for &c in &arrived {
            if c == commit_col {
                bad.push(format!("row {r}: passing line in the commit's column {c}"));
            }
            if !edges.iter().any(|e| e.from_lane == c) {
                bad.push(format!("row {r}: line in column {c} stops"));
            }
        }
        if r + 1 < n {
            let next_col = rows.lane[r + 1];
            for e in &edges {
                if e.to_row as usize == r + 1 && e.to_lane != next_col {
                    bad.push(format!("row {r}: line to row {} misses its column", r + 1));
                }
                if e.to_row as usize != r + 1 && e.to_lane == next_col {
                    bad.push(format!(
                        "row {r}: line to {} runs into commit {}",
                        e.to_row,
                        r + 1
                    ));
                }
            }
        }
    }
    bad
}

/// Every parent edge is continuous: from the child's column, through one segment per row band
/// with the parent's row as `to_row`, into the parent's column. Lines to parents that are not
/// loaded run to the last laid-out row with `to_row` UNLOADED.
pub(crate) fn edge_continuity_violations<S: GraphStoreView + ?Sized>(
    store: &S,
    rows: &LaneRows<'_>,
) -> Vec<String> {
    let mut bad = Vec::new();
    let n = rows.lane.len();
    for r in 0..n {
        let parents = store.parents_of(r).unwrap();
        for (slot, &q) in parents.iter().enumerate() {
            if q != UNLOADED_ROW && q as usize <= r {
                continue;
            }
            let kind = if slot == 0 {
                EdgeKind::Parent
            } else {
                EdgeKind::Merge
            };
            let first = edges_at(rows, r)
                .into_iter()
                .find(|e| e.from_lane == rows.lane[r] && e.to_row == q && e.kind == kind);
            let Some(first) = first else {
                if r + 1 < n || q != UNLOADED_ROW {
                    bad.push(format!("row {r}: no {kind:?} edge to {q}"));
                }
                continue;
            };
            let mut col = first.to_lane;
            let end = if q == UNLOADED_ROW { n } else { q as usize };
            for b in r + 1..end {
                let seg = edges_at(rows, b)
                    .into_iter()
                    .find(|e| e.from_lane == col && e.to_row == q);
                let Some(seg) = seg else {
                    bad.push(format!("row {r}: line to {q} broken at row {b}"));
                    break;
                };
                col = seg.to_lane;
            }
            if q != UNLOADED_ROW && (q as usize) < n && col != rows.lane[q as usize] {
                bad.push(format!(
                    "row {r}: line to {q} ends in column {col}, commit is in {}",
                    rows.lane[q as usize]
                ));
            }
        }
    }
    bad
}

/// Rows of the first-parent chain starting at `tip`.
pub(crate) fn first_parent_chain<S: GraphStoreView + ?Sized>(
    store: &S,
    tip: Option<usize>,
) -> HashSet<usize> {
    let mut chain = HashSet::new();
    let Some(mut row) = tip else { return chain };
    while row < store.len() && chain.insert(row) {
        let p = store.parents_of(row).unwrap().first().copied();
        match p {
            Some(p) if p != UNLOADED_ROW && p as usize > row => row = p as usize,
            _ => break,
        }
    }
    chain
}
