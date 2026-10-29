//! Port of `lane-layout.test.ts` and `lane-layout.prop.test.ts`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::task::{Context, Poll, Waker};

use gitaverse_domain::{ObjectFormat, Oid};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use proptest::prelude::*;

use super::*;
use crate::test_fixtures::{
    DagOptions, RowsSnapshot, SteppingClock, TestCommit, arb_commit_dag, arb_splits, batch_of,
    commits_of, edges_at, frozen_clock, oid_for, snapshot_rows, store_of, synthetic_history,
};
use crate::test_invariants::{
    edge_continuity_violations, first_parent_chain, lane_uniqueness_violations,
};
use crate::{AuthorTable, CommitGraphStore, CommitGraphStoreOptions};

fn opts(compact: bool) -> LaneLayoutOptions {
    LaneLayoutOptions {
        compact,
        ..LaneLayoutOptions::default()
    }
}

fn pinned(compact: bool, tip: &str) -> LaneLayoutOptions {
    LaneLayoutOptions {
        compact,
        pinned_branch_tip: Some(oid_for(tip)),
        max_lanes: None,
    }
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn layout_of<S: GraphStoreView + ?Sized>(store: &S, o: LaneLayoutOptions) -> OwnedLaneRows {
    let mut layout = LaneLayout::new(o, frozen_clock());
    smol::block_on(layout.extend(store, 0, store.len(), &none()))
        .unwrap()
        .to_owned_rows()
}

fn snap<S: GraphStoreView + ?Sized>(store: &S, o: LaneLayoutOptions) -> RowsSnapshot {
    snapshot_rows(&layout_of(store, o).as_rows())
}

fn extend<S: GraphStoreView + ?Sized>(
    layout: &mut LaneLayout,
    store: &S,
    from: usize,
    to: usize,
) -> Result<usize> {
    smol::block_on(layout.extend(store, from, to, &none())).map(|rows| rows.len())
}

fn edge(from_lane: u16, to_lane: u16, to_row: u32, kind: EdgeKind) -> Edge {
    Edge {
        from_lane,
        to_lane,
        to_row,
        kind,
    }
}

use EdgeKind::{Merge, Parent};

fn sha1_store() -> CommitGraphStore {
    CommitGraphStore::new(CommitGraphStoreOptions::new(ObjectFormat::Sha1))
}

fn merge() -> Vec<TestCommit> {
    commits_of(
        "
        m: c f
        f: e
        c: b
        e: b
        b: a
        a:
        ",
    )
}

type IndexOf = Box<dyn Fn(&CommitGraphStore, &Oid) -> Option<usize> + Send + Sync>;

/// A `GraphStoreView` delegating to `store`, with `index_of` replaced and `parents_of` failing
/// while `fail` is set.
struct ViewOver<'a> {
    store: &'a CommitGraphStore,
    index_of: IndexOf,
    fail: Arc<AtomicBool>,
}

impl<'a> ViewOver<'a> {
    fn new(store: &'a CommitGraphStore, index_of: IndexOf) -> Self {
        Self {
            store,
            index_of,
            fail: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl GraphStoreView for ViewOver<'_> {
    fn len(&self) -> usize {
        self.store.len()
    }
    fn object_format(&self) -> ObjectFormat {
        self.store.object_format()
    }
    fn index_of(&self, oid: &Oid) -> Option<usize> {
        (self.index_of)(self.store, oid)
    }
    fn index_of_bytes(&self, oid: &[u8]) -> Option<usize> {
        self.store.index_of_bytes(oid)
    }
    fn oid_at(&self, i: usize) -> Result<Oid> {
        self.store.oid_at(i)
    }
    fn parents_of(&self, i: usize) -> Result<&[u32]> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(AppError::internal("boom"));
        }
        self.store.parents_of(i)
    }
    fn parent_oid_at(&self, i: usize, slot: usize) -> Result<Oid> {
        self.store.parent_oid_at(i, slot)
    }
    fn author_at(&self, i: usize) -> Result<u32> {
        self.store.author_at(i)
    }
    fn time_at(&self, i: usize) -> Result<u32> {
        self.store.time_at(i)
    }
    fn subject_at(&self, i: usize) -> Result<&str> {
        self.store.subject_at(i)
    }
    fn is_merge_at(&self, i: usize) -> Result<bool> {
        self.store.is_merge_at(i)
    }
    fn bytes(&self) -> usize {
        self.store.bytes()
    }
    fn authors(&self) -> &AuthorTable {
        self.store.authors()
    }
}

/// Polls `fut` to completion with a no-op waker, calling `on_pending(n)` after the n-th
/// `Pending` (every `Pending` is one yield of the layout).
fn drive<F: Future>(fut: F, mut on_pending: impl FnMut(usize)) -> (F::Output, usize) {
    let mut fut = std::pin::pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    let mut pendings = 0;
    loop {
        match Pin::as_mut(&mut fut).poll(&mut cx) {
            Poll::Ready(out) => return (out, pendings),
            Poll::Pending => {
                pendings += 1;
                on_pending(pendings);
            }
        }
    }
}

// ---- LaneLayout basics ----

#[test]
fn lays_out_an_empty_store() {
    let store = sha1_store();
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    let rows = smol::block_on(layout.extend(&store, 0, 0, &none())).unwrap();
    assert_eq!(rows.lane.len(), 0);
    assert_eq!(rows.edge_offsets, [0]);
    assert_eq!(rows.len(), 0);
    assert!(rows.is_empty());
    assert_eq!(layout.len(), 0);
    assert!(layout.is_empty());
    assert!(store.is_empty());
}

#[test]
fn puts_a_linear_history_in_one_lane_with_first_parent_edges() {
    let store = store_of(&commits_of("c: b\nb: a\na:"));
    let owned = layout_of(&store, opts(false));
    let rows = owned.as_rows();
    assert_eq!(rows.lane, [0, 0, 0]);
    assert!(!rows.is_empty());
    assert_eq!(
        rows.color
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        1
    );
    assert_eq!(row_edges(&rows, 0), [edge(0, 0, 1, Parent)]);
    assert_eq!(row_edges(&rows, 2), []);
    assert_eq!(rows.edges.len(), 2 * EDGE_WORDS);
}

#[test]
fn draws_a_merge_as_a_merge_edge_to_a_new_lane_and_converges_at_the_fork_point() {
    let store = store_of(&merge());
    let owned = layout_of(&store, opts(false));
    let rows = owned.as_rows();
    assert_eq!(rows.lane, [0, 1, 0, 1, 0, 0]);
    assert_eq!(
        row_edges(&rows, 0),
        [edge(0, 0, 2, Parent), edge(0, 1, 1, Merge)]
    );
    // e (lane 1) and c's line both reach b at row 4 in lane 0.
    assert_eq!(
        row_edges(&rows, 3),
        [edge(0, 0, 4, Parent), edge(1, 0, 4, Parent)]
    );
    // The second-parent line keeps the merge colour distinct from the main line.
    assert_ne!(rows.color[1], rows.color[0]);
}

#[test]
fn joins_a_merge_parent_into_a_line_that_already_waits_for_it() {
    // Both x and m need b; m's second parent reuses x's line (a diagonal join).
    let store = store_of(&commits_of("x: b\nm: c b\nc: b\nb:"));
    let owned = layout_of(&store, opts(false));
    let rows = owned.as_rows();
    assert_eq!(rows.lane, [0, 1, 1, 0]);
    assert_eq!(
        row_edges(&rows, 1),
        [
            edge(0, 0, 3, Parent),
            edge(1, 0, 3, Merge),
            edge(1, 1, 2, Parent)
        ]
    );
}

#[test]
fn lines_to_parents_that_are_not_loaded_have_to_row_unloaded_row() {
    let store = store_of(&merge()[..2]);
    let owned = layout_of(&store, opts(false));
    assert_eq!(
        row_edges(&owned.as_rows(), 1),
        [
            edge(0, 0, UNLOADED_ROW, Parent),
            edge(1, 1, UNLOADED_ROW, Parent)
        ]
    );
}

#[test]
fn exposes_the_edge_kinds() {
    assert_eq!(EDGE_KINDS, [Parent, Merge]);
    let edges = [3 | (5 << 16), 0x8000_0000 | 7];
    assert_eq!(read_edge(&edges, 0), Some(edge(3, 5, 7, Merge)));
    assert_eq!(read_edge(&edges, 1), None);
    assert_eq!(
        serde_json::to_value(edge(3, 5, 7, Merge)).unwrap(),
        serde_json::json!({ "fromLane": 3, "toLane": 5, "toRow": 7, "kind": "merge" })
    );
}

#[test]
fn ignores_a_parent_listed_above_its_child_order_violation_and_a_self_parent() {
    // a is loaded before its child b: no line can be drawn upwards.
    let store = store_of(&commits_of("a:\nb: a\nc: c"));
    let owned = layout_of(&store, opts(false));
    assert_eq!(owned.lane, [0, 0, 0]);
    assert_eq!(owned.edges.len(), 0);
}

#[test]
fn starts_a_new_lane_for_an_orphan_root_and_frees_it_after_the_root() {
    let store = store_of(&commits_of("x: w\ny:\nw:"));
    let owned = layout_of(&store, opts(false));
    assert_eq!(owned.lane, [0, 1, 0]);
    assert_eq!(row_edges(&owned.as_rows(), 1), [edge(0, 0, 2, Parent)]);
}

#[test]
fn clamps_columns_at_max_lanes_minus_1() {
    let store = store_of(&commits_of("o: a b c d\nd:\nc:\nb:\na:"));
    let with_max = |m: u32| LaneLayoutOptions {
        max_lanes: Some(m),
        ..opts(false)
    };
    let owned = layout_of(&store, with_max(2));
    assert_eq!(owned.lane.iter().max(), Some(&1));
    for r in 0..store.len() {
        for e in edges_at(&owned.as_rows(), r) {
            assert!(e.from_lane.max(e.to_lane) < 2);
        }
    }
    let wide = layout_of(&store, with_max(0));
    assert_eq!(wide.lane.iter().max(), Some(&0));
    let unclamped = layout_of(&store, with_max(1_000_000_000));
    assert_eq!(unclamped.lane.iter().max(), Some(&3));
}

#[test]
fn compact_mode_closes_the_gap_a_finished_line_leaves() {
    let commits = commits_of("x2: x1\ny2: y1\nz2: z1\ny1:\nx1: x0\nz1: x0\nx0:");
    let loose = layout_of(&store_of(&commits), opts(false));
    let tight = layout_of(&store_of(&commits), opts(true));
    assert_eq!(loose.lane, [0, 1, 2, 1, 0, 2, 0]);
    assert_eq!(tight.lane, [0, 1, 2, 1, 0, 1, 0]);
}

#[test]
fn pins_a_branch_to_column_0_even_before_its_tip_is_loaded() {
    let commits = commits_of("x: b\np: b\nb:");
    let mut store = sha1_store();
    store.append(&batch_of(&commits[..1])).unwrap();
    let mut layout = LaneLayout::new(pinned(false, "p"), frozen_clock());
    assert!(extend(&mut layout, &store, 0, 1).is_ok());
    assert_eq!(layout.rows().lane, [1]);
    store.append(&batch_of(&commits[1..])).unwrap();
    assert!(extend(&mut layout, &store, 0, store.len()).is_ok());
    assert_eq!(layout.rows().lane, [1, 0, 0]);
    assert_eq!(
        snapshot_rows(&layout.rows()),
        snap(&store, pinned(false, "p"))
    );
}

#[test]
fn a_pinned_tip_that_is_never_loaded_only_reserves_column_0() {
    let store = store_of(&merge());
    let owned = layout_of(&store, pinned(true, "nope"));
    assert_eq!(owned.lane.iter().min(), Some(&1));
}

// ---- LaneLayout incremental behaviour ----

#[test]
fn rejects_bad_ranges_with_invalid_argument() {
    let store = store_of(&merge());
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    for (from, to) in [(3, 2), (0, 7), (usize::MAX, 2)] {
        let e = extend(&mut layout, &store, from, to).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "error.graph.layoutRange");
    }
    assert_eq!(layout.len(), 0);
}

#[test]
fn returns_rows_already_laid_out_without_recomputing() {
    let store = store_of(&merge());
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    extend(&mut layout, &store, 0, 6).unwrap();
    assert_eq!(extend(&mut layout, &store, 2, 4).unwrap(), 6);
}

#[test]
fn returns_cancelled_when_the_signal_is_already_aborted() {
    let store = store_of(&merge());
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    let o = CallOptions::default();
    o.cancel.cancel();
    let e = smol::block_on(layout.extend(&store, 0, store.len(), &o)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(layout.len(), 0);
}

#[test]
fn reports_timeout_when_the_signal_aborted_with_a_timeout_reason() {
    let store = store_of(&merge());
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    let o = CallOptions::default();
    o.cancel
        .cancel_with(AppError::timeout(Duration::from_millis(5)));
    let e = smol::block_on(layout.extend(&store, 0, store.len(), &o)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
}

#[test]
fn honours_timeout_ms_on_the_injected_clock_and_reports_timeout() {
    let store = store_of(&synthetic_history(400, 7, 12));
    let timeout = |ms: u64| CallOptions {
        timeout: Some(Duration::from_millis(ms)),
        ..CallOptions::default()
    };
    // A timeout of 0 aborts before any row is laid out.
    let mut nothing = LaneLayout::new(opts(false), frozen_clock());
    let e = smol::block_on(nothing.extend(&store, 0, store.len(), &timeout(0))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert_eq!(nothing.len(), 0);
    // 1 ms per now(): the layout yields about every 8 rows and sees the timeout at the first
    // yield after 50 ms of clock time.
    let clock = SteppingClock::new(1);
    let mut layout = LaneLayout::new(opts(false), Arc::new(clock.clone()));
    let e = smol::block_on(layout.extend(&store, 0, store.len(), &timeout(50))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert!(!layout.is_empty());
    assert!(layout.len() < store.len());
    // Without a timeout the same layout finishes, identically to an uninterrupted run.
    assert!(extend(&mut layout, &store, 0, store.len()).is_ok());
    assert_eq!(snapshot_rows(&layout.rows()), snap(&store, opts(false)));
    // A timeout that does not fire is released when the call ends (no timer left behind).
    let quiet = SteppingClock::new(1);
    let mut short = LaneLayout::new(opts(false), Arc::new(quiet.clone()));
    assert!(smol::block_on(short.extend(&store, 0, 5, &timeout(1000))).is_ok());
    assert_eq!(quiet.timers(), 1);
    assert_eq!(quiet.released(), 1);
}

#[test]
fn yields_every_8_ms_of_clock_time_and_stops_at_a_yield_when_cancelled() {
    let store = store_of(&synthetic_history(400, 7, 12));
    // 1 ms per now(): a yield roughly every 8 rows.
    let clock = SteppingClock::new(1);
    let mut layout = LaneLayout::new(opts(false), Arc::new(clock));
    // A timeout that never fires is linked with the caller's token: the cancel is still
    // Cancelled.
    let o = CallOptions {
        timeout: Some(Duration::MAX),
        ..CallOptions::default()
    };
    let cancel = o.cancel.clone();
    let (r, first) = drive(layout.extend(&store, 0, store.len(), &o), |n| {
        if n == 3 {
            cancel.cancel();
        }
    });
    assert_eq!(
        r.map(|rows| rows.len()).unwrap_err().code(),
        ErrorCode::Cancelled
    );
    assert!(layout.len() > 8, "{}", layout.len());
    assert!(layout.len() < 40, "{}", layout.len());
    // Resuming later finishes the job with the same result as an uninterrupted run.
    let (done, rest) = drive(layout.extend(&store, 0, store.len(), &none()), |_| {});
    assert!(done.is_ok());
    assert_eq!(snapshot_rows(&layout.rows()), snap(&store, opts(false)));
    assert!(first + rest > 400 / 16, "{} yields", first + rest);
}

/// TS queues overlapping `extend` calls; in Rust `extend` takes `&mut self`, so calls cannot
/// overlap. The observable contract (two extends end like one) is kept.
#[test]
fn queues_concurrent_extends() {
    let store = store_of(&synthetic_history(300, 3, 12));
    let mut layout = LaneLayout::new(opts(true), Arc::new(SteppingClock::new(4)));
    assert!(extend(&mut layout, &store, 0, 150).is_ok());
    assert!(extend(&mut layout, &store, 0, 300).is_ok());
    assert_eq!(layout.len(), 300);
    assert_eq!(snapshot_rows(&layout.rows()), snap(&store, opts(true)));
}

#[test]
fn a_defect_in_one_extend_does_not_block_later_ones() {
    let store = store_of(&merge());
    let flaky = ViewOver::new(
        &store,
        Box::new(<CommitGraphStore as GraphStoreView>::index_of),
    );
    flaky.fail.store(true, Ordering::SeqCst);
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    let e = extend(&mut layout, &flaky, 0, 6).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    assert!(e.cause().unwrap().message.contains("boom"));
    flaky.fail.store(false, Ordering::SeqCst);
    layout.invalidate_from(0);
    assert!(extend(&mut layout, &flaky, 0, 6).is_ok());
    assert_eq!(snapshot_rows(&layout.rows()), snap(&store, opts(false)));
}

#[test]
fn a_defect_mid_layout_rolls_back_to_a_consistent_state() {
    // Addition: the TS layout is left half-updated by a throwing view; the Rust layout restores
    // the nearest checkpoint, so a retry continues without `invalidate_from`.
    let store = store_of(&synthetic_history(600, 4, 12));
    let flaky = ViewOver::new(
        &store,
        Box::new(<CommitGraphStore as GraphStoreView>::index_of),
    );
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    extend(&mut layout, &flaky, 0, 300).unwrap();
    flaky.fail.store(true, Ordering::SeqCst);
    assert!(extend(&mut layout, &flaky, 0, 600).is_err());
    // Back to the checkpoint at or before the failing row 300.
    assert_eq!(layout.len(), 256);
    flaky.fail.store(false, Ordering::SeqCst);
    extend(&mut layout, &flaky, 0, 600).unwrap();
    assert_eq!(snapshot_rows(&layout.rows()), snap(&store, opts(false)));
}

#[test]
fn invalidate_from_recomputes_from_the_nearest_checkpoint() {
    let store = store_of(&synthetic_history(1200, 11, 12));
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    extend(&mut layout, &store, 0, store.len()).unwrap();
    let before = snapshot_rows(&layout.rows());
    layout.invalidate_from(5000); // beyond the laid-out rows: no-op
    assert_eq!(layout.len(), 1200);
    layout.invalidate_from(700);
    assert_eq!(layout.len(), 512);
    extend(&mut layout, &store, 0, store.len()).unwrap();
    assert_eq!(snapshot_rows(&layout.rows()), before);
    layout.invalidate_from(512); // exactly at a checkpoint: that checkpoint is kept
    assert_eq!(layout.len(), 512);
    extend(&mut layout, &store, 0, store.len()).unwrap();
    assert_eq!(snapshot_rows(&layout.rows()), before);
    layout.invalidate_from(0);
    assert_eq!(layout.len(), 0);
    extend(&mut layout, &store, 0, 10).unwrap();
    assert_eq!(layout.rows().lane, &before.lane[..10]);
}

#[test]
fn re_targets_lines_to_parents_that_load_later_also_across_checkpoints() {
    let commits = synthetic_history(1500, 5, 12);
    let expected = snap(&store_of(&commits), opts(false));
    let mut store = sha1_store();
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    for at in (0..commits.len()).step_by(333) {
        let end = (at + 333).min(commits.len());
        store.append(&batch_of(&commits[at..end])).unwrap();
        // Lay out a bit less than what is loaded, then everything.
        extend(&mut layout, &store, 0, store.len().saturating_sub(100)).unwrap();
        assert_eq!(
            lane_uniqueness_violations(&layout.rows()),
            Vec::<String>::new()
        );
        extend(&mut layout, &store, 0, store.len()).unwrap();
        assert_eq!(
            edge_continuity_violations(&store, &layout.rows()),
            Vec::<String>::new()
        );
    }
    assert_eq!(snapshot_rows(&layout.rows()), expected);
}

#[test]
fn starts_over_after_a_prepend() {
    let commits = commits_of("n2: n1\nn1: m\nm: c f\nf: e\nc: b\ne: b\nb: a\na:");
    let mut store = store_of(&commits[2..]);
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    extend(&mut layout, &store, 0, store.len()).unwrap();
    store.prepend(&batch_of(&commits[..2])).unwrap();
    extend(&mut layout, &store, 0, store.len()).unwrap();
    assert_eq!(
        snapshot_rows(&layout.rows()),
        snap(&store_of(&commits), opts(false))
    );
}

#[test]
fn detects_a_prepend_when_the_layout_stopped_short_of_the_store_end() {
    // Not at the frontier: only the changed first row can reveal that every row moved.
    let commits = synthetic_history(600, 13, 12);
    let mut store = store_of(&commits);
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    extend(&mut layout, &store, 0, 300).unwrap();
    let top = vec![
        TestCommit::new("n2", &["n1"]),
        TestCommit::new("n1", &[commits[0].name.as_str()]),
    ];
    store.prepend(&batch_of(&top)).unwrap();
    extend(&mut layout, &store, 0, store.len()).unwrap();
    let all: Vec<TestCommit> = top.iter().chain(&commits).cloned().collect();
    assert_eq!(
        snapshot_rows(&layout.rows()),
        snap(&store_of(&all), opts(false))
    );
}

#[test]
fn after_a_frontier_invalidation_edges_below_the_restored_checkpoint_still_get_their_rows() {
    // A chain c0..c299 where every 10th commit also merges a parent f<k> that loads only with
    // the second batch: 30 lines stay pending across the checkpoint at row 256, with edges in
    // rows 0..299 that must be patched once the parents load.
    let mut commits: Vec<TestCommit> = (0..300)
        .map(|i| {
            let next = format!("c{}", i + 1);
            if i % 10 == 0 {
                let f = format!("f{}", i / 10);
                TestCommit::new(format!("c{i}"), &[next.as_str(), f.as_str()])
            } else {
                TestCommit::new(format!("c{i}"), &[next.as_str()])
            }
        })
        .collect();
    commits.push(TestCommit::new("c300", &[]));
    commits.extend((0..30).map(|k| TestCommit::new(format!("f{k}"), &[])));
    let mut store = sha1_store();
    store.append(&batch_of(&commits[..300])).unwrap();
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    extend(&mut layout, &store, 0, store.len()).unwrap(); // open frontier at row 299
    assert_eq!(store.pending_parents().len(), 31);
    store.append(&batch_of(&commits[300..])).unwrap();
    extend(&mut layout, &store, 0, store.len()).unwrap();
    let rows = layout.rows();
    let unloaded = (0..rows.len())
        .flat_map(|r| edges_at(&rows, r))
        .filter(|e| e.to_row == UNLOADED_ROW)
        .count();
    assert_eq!(unloaded, 0);
    assert_eq!(
        edge_continuity_violations(&store, &rows),
        Vec::<String>::new()
    );
    assert_eq!(snapshot_rows(&rows), snap(&store_of(&commits), opts(false)));
}

#[test]
fn starts_over_when_the_pinned_tip_moves_above_the_laid_out_rows() {
    let commits = commits_of("t: m\nm: c f\nf: e\nc: b\ne: b\nb: a\na:");
    let mut store = store_of(&commits[1..]);
    let mut layout = LaneLayout::new(pinned(false, "t"), frozen_clock());
    extend(&mut layout, &store, 0, store.len()).unwrap();
    store.prepend(&batch_of(&commits[..1])).unwrap();
    extend(&mut layout, &store, 0, store.len()).unwrap();
    assert_eq!(layout.rows().lane[0], 0);
    assert_eq!(
        snapshot_rows(&layout.rows()),
        snap(&store_of(&commits), pinned(false, "t"))
    );
}

#[test]
fn invalidating_rows_with_lines_to_unloaded_parents_re_emits_them_identically() {
    // Only the newest 700 commits are loaded: many lines wait for parents further down.
    let commits: Vec<TestCommit> = synthetic_history(3000, 9, 12)
        .into_iter()
        .take(700)
        .collect();
    let store = store_of(&commits);
    let mut layout = LaneLayout::new(opts(true), frozen_clock());
    extend(&mut layout, &store, 0, store.len()).unwrap();
    let before = snapshot_rows(&layout.rows());
    assert_ne!(store.pending_parents().len(), 0);
    layout.invalidate_from(600);
    extend(&mut layout, &store, 0, store.len()).unwrap();
    assert_eq!(snapshot_rows(&layout.rows()), before);
}

#[test]
fn starts_over_when_a_view_reports_a_pending_parent_above_the_laid_out_rows() {
    // A custom view whose history was rewritten in place (no prepend signature at row 0).
    let store = store_of(&commits_of("x: gone\ny:"));
    let rewritten = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&rewritten);
    let gone = oid_for("gone");
    let view = ViewOver::new(
        &store,
        Box::new(move |s, oid| {
            if flag.load(Ordering::SeqCst) && *oid == gone {
                Some(1)
            } else {
                s.index_of(oid)
            }
        }),
    );
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    extend(&mut layout, &view, 0, 2).unwrap();
    rewritten.store(true, Ordering::SeqCst);
    assert!(extend(&mut layout, &view, 0, 2).is_ok());
    assert_eq!(layout.len(), 2);
}

#[test]
fn re_lays_out_rows_when_a_pinned_tip_moves_inside_the_laid_out_rows() {
    let store = store_of(&merge());
    let pinned_at = Arc::new(AtomicI64::new(3));
    let at = Arc::clone(&pinned_at);
    let pin = oid_for("pin");
    let view = ViewOver::new(
        &store,
        Box::new(move |s, oid| {
            if *oid == pin {
                usize::try_from(at.load(Ordering::SeqCst)).ok()
            } else {
                s.index_of(oid)
            }
        }),
    );
    let mut layout = LaneLayout::new(pinned(false, "pin"), frozen_clock());
    extend(&mut layout, &view, 0, 6).unwrap();
    assert_eq!(layout.rows().lane[3], 0);
    pinned_at.store(-1, Ordering::SeqCst);
    extend(&mut layout, &view, 0, 6).unwrap();
    assert_ne!(layout.rows().lane[3], 0);
    pinned_at.store(1, Ordering::SeqCst);
    extend(&mut layout, &view, 0, 6).unwrap();
    assert_eq!(layout.rows().lane[1], 0);
}

#[test]
fn handles_a_wide_history_many_live_lines() {
    // 150 independent branches converging on one base commit.
    let mut spec: Vec<String> = (0..150).map(|i| format!("t{i}: base")).collect();
    spec.push("base:".into());
    let store = store_of(&commits_of(&spec.join("\n")));
    let owned = layout_of(&store, opts(false));
    let rows = owned.as_rows();
    assert_eq!(rows.lane.iter().max(), Some(&149));
    assert_eq!(lane_uniqueness_violations(&rows), Vec::<String>::new());
    assert_eq!(
        edge_continuity_violations(&store, &rows),
        Vec::<String>::new()
    );
}

#[test]
fn extend_futures_are_send_and_options_serialise_like_ts() {
    fn assert_send<T: Send>(_: &T) {}
    let store = store_of(&merge());
    let mut layout = LaneLayout::new(opts(false), frozen_clock());
    let o = none();
    let fut = layout.extend(&store, 0, 1, &o);
    assert_send(&fut);
    drop(fut);
    assert!(format!("{layout:?}").contains("LaneLayout"));
    assert_eq!(
        serde_json::to_value(pinned(true, "p")).unwrap(),
        serde_json::json!({ "compact": true, "pinnedBranchTip": oid_for("p").as_str() })
    );
    let owned = layout_of(&store, opts(false));
    assert_eq!(owned.as_rows().to_owned_rows(), owned);
}

// ---- properties (lane-layout.prop.test.ts) ----

fn dag_opts(max: usize) -> DagOptions {
    DagOptions {
        octopus: true,
        criss_cross: true,
        ..DagOptions::new(max)
    }
}

fn arb_options(n: usize) -> impl Strategy<Value = (bool, Option<usize>)> {
    (any::<bool>(), proptest::option::of(0..n))
}

fn options_for(commits: &[TestCommit], (compact, pin): (bool, Option<usize>)) -> LaneLayoutOptions {
    LaneLayoutOptions {
        compact,
        pinned_branch_tip: pin.map(|i| oid_for(&commits[i].name)),
        max_lanes: None,
    }
}

fn with_options() -> impl Strategy<Value = (Vec<TestCommit>, LaneLayoutOptions, Vec<usize>)> {
    arb_commit_dag(dag_opts(40)).prop_flat_map(|commits| {
        let n = commits.len();
        (Just(commits), arb_options(n), arb_splits(n)).prop_map(|(commits, o, cuts)| {
            let o = options_for(&commits, o);
            (commits, o, cuts)
        })
    })
}

proptest! {
    #[test]
    fn incremental_extend_equals_one_batch_extend_fixed_store(
        (commits, o, cuts) in with_options()
    ) {
        let store = store_of(&commits);
        let batch = snap(&store, o.clone());
        let mut layout = LaneLayout::new(o, frozen_clock());
        for c in cuts.iter().copied().chain([store.len()]) {
            prop_assert!(extend(&mut layout, &store, 0, c.min(store.len())).is_ok());
        }
        prop_assert_eq!(snapshot_rows(&layout.rows()), batch);
    }

    #[test]
    fn incremental_extend_equals_batch_while_the_store_grows_by_append_lanes_staying_stable(
        (commits, o, cuts) in with_options(),
        partial in any::<bool>(),
    ) {
        let batch = snap(&store_of(&commits), o.clone());
        let mut growing = sha1_store();
        let tip = o.pinned_branch_tip.clone();
        let mut layout = LaneLayout::new(o, frozen_clock());
        let pinned_row = |s: &CommitGraphStore| tip.as_ref().and_then(|t| s.index_of(t));
        let mut at = 0;
        let mut stable: Vec<u16> = Vec::new();
        let mut pinned_before = pinned_row(&growing);
        for c in cuts.iter().copied().chain([commits.len()]) {
            growing.append(&batch_of(&commits[at.min(c)..c])).unwrap();
            at = at.max(c);
            // Sometimes lay out only part of what is loaded.
            let to = if partial { growing.len() / 2 } else { growing.len() };
            prop_assert!(extend(&mut layout, &growing, 0, to).is_ok());
            // A commit's lane is stable while only ancestors are added (testing.md §6). The one
            // legitimate change is the pinned tip loading, which re-lays out rows from its row on.
            let pinned_now = pinned_row(&growing);
            let limit = if pinned_now == pinned_before {
                usize::MAX
            } else {
                pinned_now.unwrap_or(usize::MAX)
            };
            let lanes = layout.rows().lane.to_vec();
            let n = stable.len().min(lanes.len()).min(limit);
            prop_assert_eq!(&lanes[..n], &stable[..n]);
            stable = lanes;
            pinned_before = pinned_now;
        }
        prop_assert!(extend(&mut layout, &growing, 0, growing.len()).is_ok());
        prop_assert_eq!(snapshot_rows(&layout.rows()), batch);
    }

    #[test]
    fn no_two_live_lanes_share_a_column_on_the_same_row((commits, o, _cuts) in with_options()) {
        let store = store_of(&commits);
        let owned = layout_of(&store, o);
        prop_assert_eq!(lane_uniqueness_violations(&owned.as_rows()), Vec::<String>::new());
    }

    #[test]
    fn every_parent_edge_is_continuous_between_rows_also_on_a_partial_load(
        (commits, o, _cuts) in with_options(),
        cut in any::<usize>(),
    ) {
        let store = store_of(&commits);
        let owned = layout_of(&store, o.clone());
        prop_assert_eq!(edge_continuity_violations(&store, &owned.as_rows()), Vec::<String>::new());
        let prefix = store_of(&commits[..=(cut % commits.len())]);
        let partial = layout_of(&prefix, o);
        prop_assert_eq!(edge_continuity_violations(&prefix, &partial.as_rows()), Vec::<String>::new());
        prop_assert_eq!(lane_uniqueness_violations(&partial.as_rows()), Vec::<String>::new());
    }

    #[test]
    fn the_pinned_branch_stays_leftmost_and_nothing_else_uses_column_0(
        commits in arb_commit_dag(dag_opts(40)),
        pick in any::<usize>(),
        compact in any::<bool>(),
    ) {
        let tip = &commits[pick % commits.len()];
        let store = store_of(&commits);
        let owned = layout_of(&store, pinned(compact, &tip.name));
        let chain = first_parent_chain(&store, store.index_of(&oid_for(&tip.name)));
        for r in 0..store.len() {
            prop_assert_eq!(owned.lane[r] == 0, chain.contains(&r));
        }
        prop_assert_eq!(lane_uniqueness_violations(&owned.as_rows()), Vec::<String>::new());
    }

    #[test]
    fn prepending_a_descendant_batch_yields_the_same_store_and_rows_as_a_full_rebuild(
        commits in arb_commit_dag(dag_opts(40)),
        cut in any::<usize>(),
        compact in any::<bool>(),
    ) {
        let k = cut % (commits.len() + 1);
        let full = store_of(&commits);
        let mut store = CommitGraphStore::new(CommitGraphStoreOptions {
            object_format: ObjectFormat::Sha1,
            initial_capacity: Some(4),
        });
        store.append(&batch_of(&commits[k..])).unwrap();
        let mut layout = LaneLayout::new(opts(compact), frozen_clock());
        prop_assert!(extend(&mut layout, &store, 0, store.len()).is_ok());
        store.prepend(&batch_of(&commits[..k])).unwrap();
        prop_assert_eq!(store.len(), full.len());
        for r in 0..full.len() {
            prop_assert_eq!(store.oid_at(r).unwrap(), full.oid_at(r).unwrap());
            prop_assert_eq!(store.parents_of(r).unwrap(), full.parents_of(r).unwrap());
            prop_assert_eq!(
                store.authors().get(store.author_at(r).unwrap()).unwrap(),
                full.authors().get(full.author_at(r).unwrap()).unwrap()
            );
            prop_assert_eq!(store.subject_at(r).unwrap(), full.subject_at(r).unwrap());
            prop_assert_eq!(store.time_at(r).unwrap(), full.time_at(r).unwrap());
            prop_assert_eq!(store.is_merge_at(r).unwrap(), full.is_merge_at(r).unwrap());
        }
        let mut a = store.pending_parents();
        a.sort();
        let mut b = full.pending_parents();
        b.sort();
        prop_assert_eq!(a, b);
        let batch = snap(&full, opts(compact));
        // The layout notices the prepend (row 0 changed) and starts over.
        prop_assert!(extend(&mut layout, &store, 0, store.len()).is_ok());
        prop_assert_eq!(snapshot_rows(&layout.rows()), batch);
    }
}
