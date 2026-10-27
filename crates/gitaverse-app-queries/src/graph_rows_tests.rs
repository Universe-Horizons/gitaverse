//! Port of `queries/graph-rows.test.ts` and `queries/graph-rows.prop.test.ts`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use futures_lite::future::block_on;
use gitaverse_domain::{ObjectFormat, Oid, RepoPath};
use gitaverse_graph::{
    CommitGraphStore, CommitGraphStoreOptions, EdgeKind, GraphStoreView, OwnedLaneRows, RowLabels,
    StashRow, SyntheticRow, UNLOADED_ROW, WipRow,
};
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{GraphLayoutPort, LaneLayoutOptions};
use gitaverse_testing::FakeClock;
use gitaverse_testing::arb::{
    CommitDag, CommitDagOptions, arb_commit_dag, dag_oid, dag_to_commits,
};
use proptest::prelude::*;

use super::*;
use crate::domain_graph_layout::DomainGraphLayout;
use crate::test_support::batch_of;

const F: ObjectFormat = ObjectFormat::Sha1;

fn oid(i: usize) -> Oid {
    dag_oid(i, F)
}

fn null() -> Oid {
    Oid::null(F)
}

/// Lays out the first `take` commits of `parents` (newest first).
fn laid_out(parents: &[Vec<usize>], take: usize) -> (CommitGraphStore, OwnedLaneRows) {
    let dag = CommitDag {
        parents: parents.to_vec(),
    };
    let commits: Vec<_> = dag_to_commits(&dag, F).into_iter().take(take).collect();
    let mut store = CommitGraphStore::new(CommitGraphStoreOptions::new(F));
    store.append(&batch_of(&commits)).unwrap();
    let opts = LaneLayoutOptions::default();
    let layout = DomainGraphLayout::new(&store, &opts, Arc::new(FakeClock::new()));
    let lanes =
        block_on(layout.extend(&store, 0, store.len(), &opts, &CallOptions::default())).unwrap();
    (store, lanes)
}

/// Commits 0 (root), 1 (on 0), 2 (on 0), 3 = merge(1, 2): rows 3, 2, 1, 0 newest first.
fn diamond() -> (CommitGraphStore, OwnedLaneRows) {
    laid_out(&[vec![], vec![0], vec![0], vec![1, 2]], 4)
}

fn stash(index: u32, parent: usize) -> SyntheticRow {
    SyntheticRow::Stash(StashRow {
        id: format!("stash:{index}"),
        index,
        oid: oid(100 + index as usize),
        parent: oid(parent),
        message: format!("stash {index}"),
        time: 1000 + i64::from(index),
    })
}

fn wip(path: &str, is_main: bool, parent: Option<Oid>) -> SyntheticRow {
    SyntheticRow::Wip(WipRow {
        id: format!("wip:{path}"),
        worktree_path: RepoPath::parse(path).unwrap(),
        is_main,
        parent,
        branch: None,
        counts: None,
        operation: None,
    })
}

fn id_of(row: &SyntheticRow) -> &str {
    match row {
        SyntheticRow::Wip(w) => &w.id,
        SyntheticRow::Stash(s) => &s.id,
    }
}

fn source<'a>(
    store: &'a CommitGraphStore,
    lanes: Option<&'a OwnedLaneRows>,
    labels: &'a RowLabels,
    placement: &'a Placement,
) -> RowSource<'a> {
    RowSource {
        store,
        lanes,
        labels,
        placement,
        null_oid: null(),
    }
}

// --- placeSynthetic / locate / viewOfStore -----------------------------------------------------

#[test]
fn without_synthetic_rows_view_rows_are_store_rows() {
    let p = place_synthetic(&[], |_| Some(0), 5);
    assert_eq!(p, Placement::default());
    assert_eq!(locate(&p, 3), LocatedRow::Store(3));
    assert_eq!(view_of_store(&p, 3), 3);
}

#[test]
fn orders_by_parent_row_keeping_input_order_within_a_parent_drops_unplaceable_rows() {
    let rows = vec![
        stash(0, 2),
        wip("/a", true, Some(oid(3))),
        stash(1, 9),
        stash(2, 3),
        SyntheticRow::Stash(StashRow {
            id: "s".into(),
            index: 3,
            oid: oid(7),
            parent: oid(8),
            message: String::new(),
            time: 0,
        }),
    ];
    let row_of: HashMap<Oid, usize> = [(oid(3), 0), (oid(2), 1), (oid(9), 7)].into();
    let p = place_synthetic(&rows, |o| row_of.get(o).copied(), 4);
    let ids: Vec<&str> = p.rows.iter().map(id_of).collect();
    assert_eq!(ids, ["wip:/a", "stash:2", "stash:0"]);
    assert_eq!(p.at, [0, 0, 1]);
    assert_eq!(view_length(4, &p), 7);
    let located: Vec<LocatedRow> = (0..7).map(|v| locate(&p, v)).collect();
    assert_eq!(
        located,
        [
            LocatedRow::Synthetic(0),
            LocatedRow::Synthetic(1),
            LocatedRow::Store(0),
            LocatedRow::Synthetic(2),
            LocatedRow::Store(1),
            LocatedRow::Store(2),
            LocatedRow::Store(3),
        ]
    );
    let views: Vec<usize> = (0..4).map(|s| view_of_store(&p, s)).collect();
    assert_eq!(views, [2, 4, 5, 6]);
}

// --- buildRows ---------------------------------------------------------------------------------

#[test]
fn a_synthetic_row_above_a_commit_that_a_line_already_reaches_takes_a_new_column() {
    let (store, lanes) = diamond();
    assert_eq!(store.index_of(&oid(0)), Some(3));
    let placement = place_synthetic(&[stash(0, 0)], |o| store.index_of(o), store.len());
    let labels = RowLabels::new();
    let src = source(&store, Some(&lanes), &labels, &placement);
    let (rows, _) = build_rows(&src, 0, view_length(store.len(), &placement)).unwrap();
    let kinds: Vec<String> = rows
        .iter()
        .map(|r| match &r.synthetic {
            Some(SyntheticRow::Stash(_)) => "stash".to_owned(),
            Some(SyntheticRow::Wip(_)) => "wip".to_owned(),
            None => r.subject.clone(),
        })
        .collect();
    assert_eq!(kinds, ["c3", "c2", "c1", "stash", "c0"]);
    let s = &rows[3];
    let root_lane = rows[4].lane;
    let above: Vec<u16> = rows[2].edges.iter().map(|e| e.to_lane).collect();
    assert!(above.contains(&root_lane));
    // The commit's column is busy: the stash row uses a column right of every busy one.
    assert!(s.lane > *above.iter().max().unwrap());
    assert!(s.edges.contains(&Edge {
        from_lane: s.lane,
        to_lane: root_lane,
        to_row: 4,
        kind: EdgeKind::Parent,
    }));
    // Lines from row c1 pass through the stash row unchanged.
    for lane in &above {
        assert!(
            s.edges
                .iter()
                .any(|e| e.from_lane == *lane && e.to_lane == *lane)
        );
    }
    assert_eq!(s.oid, oid(100));
    assert_eq!(s.time, 1000);
    assert_eq!(s.subject, "stash 0");
    assert_eq!(s.author_id, -1);
}

#[test]
fn a_wip_row_without_parent_goes_above_rows_anchored_at_the_first_commit_regression() {
    let (store, lanes) = diamond();
    let top = store.oid_at(0).unwrap();
    let rows = vec![wip("/a", true, Some(top)), wip("/b", false, None)];
    let placement = place_synthetic(&rows, |o| store.index_of(o), store.len());
    let ids: Vec<&str> = placement.rows.iter().map(id_of).collect();
    assert_eq!(ids, ["wip:/b", "wip:/a"]);
    let labels = RowLabels::new();
    let src = source(&store, Some(&lanes), &labels, &placement);
    let (built, _) = build_rows(&src, 0, 3).unwrap();
    assert_eq!(built[0].edges, []);
    assert_eq!(
        built[1].edges,
        [Edge {
            from_lane: built[2].lane,
            to_lane: built[2].lane,
            to_row: 2,
            kind: EdgeKind::Parent,
        }]
    );
}

#[test]
fn rows_without_a_layout_yet_have_no_edges_and_lane_0() {
    let (store, _) = diamond();
    let placement = place_synthetic(&[wip("/w", true, None)], |_| None, 4);
    let labels = RowLabels::new();
    let src = source(&store, None, &labels, &placement);
    let (rows, _) = build_rows(&src, 0, 5).unwrap();
    assert_eq!(rows[0].oid, null());
    assert_eq!(rows[0].lane, 0);
    assert_eq!(rows[0].edges, []);
    assert_eq!(rows[0].subject, "");
    assert_eq!(rows[0].time, 0);
    assert!(rows[1..].iter().all(|r| r.edges.is_empty() && r.lane == 0));
}

#[test]
fn collects_the_authors_of_the_window_only() {
    let (store, lanes) = diamond();
    let placement = Placement::default();
    let labels = RowLabels::new();
    let src = source(&store, Some(&lanes), &labels, &placement);
    let (rows, authors) = build_rows(&src, 1, 2).unwrap();
    assert_eq!(rows.len(), 1);
    let keys: Vec<i64> = authors.keys().map(|k| i64::from(*k)).collect();
    assert_eq!(keys, [rows[0].author_id]);
}

// --- properties (graph-rows.prop.test.ts) ------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Spec {
    wip: bool,
    /// Index into the DAG's commits, or -1 for no parent / an unknown commit.
    parent: i64,
}

fn arb_specs() -> impl Strategy<Value = Vec<Spec>> {
    prop::collection::vec(
        (any::<bool>(), -1_i64..=40).prop_map(|(wip, parent)| Spec { wip, parent }),
        0..=8,
    )
}

fn synthetic(specs: &[Spec], size: usize) -> Vec<SyntheticRow> {
    specs
        .iter()
        .enumerate()
        .map(|(i, sp)| {
            let parent = usize::try_from(sp.parent)
                .ok()
                .map(|p| if p < size { oid(p) } else { oid(10_000 + p) });
            if sp.wip {
                SyntheticRow::Wip(WipRow {
                    id: format!("wip:{i}"),
                    worktree_path: RepoPath::parse(&format!("/w{i}")).unwrap(),
                    is_main: i == 0,
                    parent,
                    branch: None,
                    counts: None,
                    operation: None,
                })
            } else {
                SyntheticRow::Stash(StashRow {
                    id: format!("stash:{i}"),
                    index: u32::try_from(i).unwrap(),
                    oid: oid(20_000 + i),
                    parent: parent.unwrap_or_else(|| oid(30_000 + i)),
                    message: format!("s{i}"),
                    time: i64::try_from(i).unwrap(),
                })
            }
        })
        .collect()
}

fn to_lanes(edges: &[Edge]) -> BTreeSet<u16> {
    edges.iter().map(|e| e.to_lane).collect()
}

proptest! {
    #[test]
    fn view_rows_are_a_bijection_over_store_and_synthetic_rows_synthetic_rows_sit_right_above_their_parent(
        dag in arb_commit_dag(CommitDagOptions { max_commits: 30, ..CommitDagOptions::default() }),
        specs in arb_specs(),
        cut in any::<usize>(),
    ) {
        let n = dag.parents.len();
        let take = 1 + cut % n;
        let (store, _) = laid_out(&dag.parents, take);
        let rows = synthetic(&specs, n);
        let p = place_synthetic(&rows, |o| store.index_of(o), store.len());
        let total = view_length(store.len(), &p);
        let mut seen_store = HashSet::new();
        let mut seen_synthetic = HashSet::new();
        for v in 0..total {
            match locate(&p, v) {
                LocatedRow::Store(row) => {
                    prop_assert_eq!(view_of_store(&p, row), v);
                    seen_store.insert(row);
                }
                LocatedRow::Synthetic(index) => {
                    seen_synthetic.insert(index);
                    if p.anchored[index] {
                        // The first store row below is the parent.
                        let mut w = v + 1;
                        let mut below = locate(&p, w);
                        while let LocatedRow::Synthetic(_) = below {
                            w += 1;
                            below = locate(&p, w);
                        }
                        let LocatedRow::Store(row) = below else { unreachable!() };
                        prop_assert_eq!(Some(store.oid_at(row).unwrap()), parent_of(&p.rows[index]).cloned());
                    }
                }
            }
        }
        prop_assert_eq!(seen_store.len(), store.len());
        prop_assert_eq!(seen_synthetic.len(), p.rows.len());
        // Only rows whose parent is laid out (or unborn WIP rows) are placed.
        for r in &p.rows {
            match parent_of(r) {
                None => prop_assert!(matches!(r, SyntheticRow::Wip(_))),
                Some(parent) => prop_assert!(store.index_of(parent).is_some()),
            }
        }
        prop_assert_eq!(retarget(&p, UNLOADED_ROW), UNLOADED_ROW);
    }

    #[test]
    fn edges_go_downwards_lines_continue_through_synthetic_rows_and_store_edges_are_kept(
        dag in arb_commit_dag(CommitDagOptions { max_commits: 25, octopus: true, ..CommitDagOptions::default() }),
        specs in arb_specs(),
    ) {
        let (store, lanes) = laid_out(&dag.parents, dag.parents.len());
        let rows = synthetic(&specs, dag.parents.len());
        let placement = place_synthetic(&rows, |o| store.index_of(o), store.len());
        let labels = RowLabels::new();
        let src = source(&store, Some(&lanes), &labels, &placement);
        let total = view_length(store.len(), &placement);
        let (built, _) = build_rows(&src, 0, total).unwrap();
        prop_assert_eq!(built.len(), total);
        for (v, row) in built.iter().enumerate() {
            for e in &row.edges {
                if e.to_row != UNLOADED_ROW {
                    let to = usize::try_from(e.to_row).unwrap();
                    prop_assert!(to > v);
                    prop_assert!(to < total);
                }
            }
            match locate(&placement, v) {
                LocatedRow::Store(s) => {
                    let count = lanes.edge_offsets[s + 1] - lanes.edge_offsets[s];
                    prop_assert_eq!(row.edges.len(), usize::try_from(count).unwrap());
                    prop_assert!(row.synthetic.is_none());
                }
                LocatedRow::Synthetic(index) => {
                    prop_assert_eq!(row.synthetic.as_ref(), Some(&placement.rows[index]));
                    if v > 0 {
                        // Every line arriving at a synthetic row continues below it.
                        let from: BTreeSet<u16> = row.edges.iter().map(|e| e.from_lane).collect();
                        for lane in to_lanes(&built[v - 1].edges) {
                            prop_assert!(from.contains(&lane));
                        }
                    }
                    if placement.anchored[index] {
                        prop_assert!(row.edges.iter().any(|e| e.from_lane == row.lane));
                    }
                }
            }
            // A store row right below synthetic rows receives their lines in its own lane or
            // in lanes that continue.
            if let LocatedRow::Store(_) = locate(&placement, v)
                && v > 0
                && matches!(locate(&placement, v - 1), LocatedRow::Synthetic(_))
            {
                let arriving = to_lanes(&built[v - 1].edges);
                let continuing: BTreeSet<u16> = row.edges.iter().map(|e| e.from_lane).collect();
                for lane in arriving {
                    prop_assert!(lane == row.lane || continuing.contains(&lane));
                }
            }
        }
    }
}
