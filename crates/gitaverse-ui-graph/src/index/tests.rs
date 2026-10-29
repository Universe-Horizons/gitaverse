use std::collections::HashSet;

use gitaverse_ui_model::graph::{Density, geometry, lane_commits, lineage, max_col, month_ticks};
use gitaverse_ui_model::initial_state;

use super::*;

fn demo() -> Vec<Commit> {
    initial_state(false).commits.into_vec()
}

/// A linear history of `n` commits over `lanes` lanes, with a merge every 50 commits that
/// reaches back up to 900 columns (long edges), one commit per column.
pub(crate) fn synthetic(n: usize, lanes: usize) -> Vec<Commit> {
    let mut out: Vec<Commit> = Vec::with_capacity(n);
    for i in 0..n {
        let lane = i % lanes;
        let mut parents = Vec::new();
        if i >= lanes {
            parents.push(format!("s{}", i - lanes));
        }
        if i % 50 == 49 && i > 900 {
            parents.push(format!("s{}", i - 900 + (i % 7)));
        }
        out.push(Commit {
            id: format!("s{i}"),
            lane,
            parents,
            msg: format!("Commit {i}"),
            author: "ana".to_owned(),
            col: u32::try_from(i).unwrap(),
            ts: 1_700_000_000_000 + i64::try_from(i).unwrap() * 3_600_000,
            ..Commit::default()
        });
    }
    out
}

#[test]
fn lineage_matches_the_view_model_for_every_demo_commit() {
    let commits = demo();
    let index = GraphIndex::new(&commits);
    for (pos, c) in commits.iter().enumerate() {
        let expected: HashSet<String> = lineage(&commits, &c.id)
            .into_iter()
            .filter(|id| commits.iter().any(|k| &k.id == id))
            .collect();
        let mask = index.lineage(pos);
        let got: HashSet<String> = commits
            .iter()
            .enumerate()
            .filter(|(i, _)| mask[*i])
            .map(|(_, k)| k.id.clone())
            .collect();
        assert_eq!(got, expected, "lineage of {}", c.id);
    }
}

#[test]
fn ticks_spans_and_max_column_match_the_view_model() {
    let commits = demo();
    let index = GraphIndex::new(&commits);
    let g = geometry(1.0, Density::Comfortable);
    let ticks: Vec<(f64, String)> = index
        .ticks()
        .iter()
        .map(|t| (col_x(f64::from(t.col)) - g.cw / 2.0, t.label.clone()))
        .collect();
    let expected: Vec<(f64, String)> = month_ticks(&g, &commits)
        .into_iter()
        .map(|t| (t.x, t.label))
        .collect();
    assert_eq!(ticks, expected);
    assert_eq!(index.max_col(), max_col(&commits));
    for lane in 0..8 {
        let lc = lane_commits(&commits, lane);
        let expected = lc.first().zip(lc.last()).map(|(a, b)| (a.col, b.col));
        assert_eq!(index.lane_span(lane), expected, "lane {lane}");
    }
}

fn col_x(col: f64) -> f64 {
    gitaverse_ui_model::graph::col_x(&geometry(1.0, Density::Comfortable), col)
}

#[test]
fn edges_in_a_window_are_exactly_those_crossing_it() {
    let commits = synthetic(5_000, 6);
    let index = GraphIndex::new(&commits);
    let mut all: Vec<Edge> = index.edges_in(0, u32::MAX);
    assert_eq!(all.len(), index.edge_count());
    all.sort_by_key(|e| (e.child, e.parent));
    for (lo, hi) in [
        (0, 10),
        (950, 990),
        (2_500, 2_530),
        (4_990, 6_000),
        (17, 17),
    ] {
        let mut got = index.edges_in(lo, hi);
        got.sort_by_key(|e| (e.child, e.parent));
        let expected: Vec<Edge> = all
            .iter()
            .filter(|e| e.lo <= hi && e.hi >= lo)
            .copied()
            .collect();
        assert_eq!(got, expected, "window {lo}..={hi}");
        assert!(got.iter().any(|e| e.hi - e.lo > 800) || hi < 900);
    }
}

#[test]
fn commits_in_returns_the_columns_in_order() {
    let commits = demo();
    let index = GraphIndex::new(&commits);
    let got: Vec<u32> = index
        .commits_in(3, 6)
        .iter()
        .map(|&p| commits[p].col)
        .collect();
    let mut expected: Vec<u32> = commits
        .iter()
        .map(|c| c.col)
        .filter(|c| (3..=6).contains(c))
        .collect();
    expected.sort_unstable();
    assert_eq!(got, expected);
    assert_eq!(index.commits_in(10_000, 20_000), [0_usize; 0]);
    assert_eq!(GraphIndex::new(&[]).commits_in(0, 5), [0_usize; 0]);
    assert_eq!(GraphIndex::new(&[]).max_col(), -1);
    assert!(GraphIndex::new(&[]).is_empty());
    assert_eq!(index.len(), commits.len());
}

/// rust-coding-standards.md §15.5: the rank of a commit is its place in the column order of the
/// whole history, whatever window it is read through.
#[test]
fn ranked_commits_in_numbers_the_commits_across_the_whole_history() {
    let commits = synthetic(1_000, 4);
    let index = GraphIndex::new(&commits);
    let window: Vec<(usize, usize)> = index.ranked_commits_in(500, 503).collect();
    assert_eq!(window, [(500, 500), (501, 501), (502, 502), (503, 503)]);
    let all: Vec<usize> = index
        .ranked_commits_in(0, u32::MAX)
        .map(|(r, _)| r)
        .collect();
    assert_eq!(all, (0..1_000).collect::<Vec<_>>());
    assert_eq!(index.ranked_commits_in(5_000, 6_000).count(), 0);

    // List order and column order differ: the rank follows the columns.
    let mut reversed = demo();
    reversed.reverse();
    let index = GraphIndex::new(&reversed);
    for (rank, pos) in index.ranked_commits_in(0, u32::MAX) {
        let earlier = reversed
            .iter()
            .filter(|c| c.col < reversed[pos].col)
            .count();
        assert_eq!(rank, earlier, "{}", reversed[pos].id);
    }
}

#[test]
fn first_parent_flags_follow_the_parent_order() {
    let commits = demo();
    let index = GraphIndex::new(&commits);
    for e in index.edges_in(0, u32::MAX) {
        let child = &commits[e.child];
        let k = child
            .parents
            .iter()
            .position(|p| *p == commits[e.parent].id)
            .unwrap();
        assert_eq!(e.first_parent, k == 0);
    }
}

#[test]
fn ticks_in_a_window() {
    let commits = synthetic(2_000, 3);
    let index = GraphIndex::new(&commits);
    let all = index.ticks();
    assert!(all.len() > 2);
    let lo = all[1].col;
    let hi = all[2].col;
    let got: Vec<u32> = index.ticks_in(lo, hi).iter().map(|t| t.col).collect();
    assert_eq!(got, vec![lo, hi]);
    assert!(index.ticks_in(hi + 1, hi + 1).is_empty() || all.iter().any(|t| t.col == hi + 1));
}
