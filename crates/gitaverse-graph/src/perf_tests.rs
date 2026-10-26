//! The memory budgets of `graph.bench.ts` (testing.md §9) as deterministic assertions: a
//! 100k-row layout stays under 40 MB and a 1M-row store under 150 MB. Timings are not asserted
//! here (no timing assertions in gating tests); `benches/graph.rs` reports them.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::CallOptions;

use crate::test_fixtures::{TestCommit, batch_of, frozen_clock, synthetic_history};
use crate::{
    CommitGraphStore, CommitGraphStoreOptions, GraphStoreView, LaneLayout, LaneLayoutOptions,
    LaneRows,
};

fn large_tests_enabled() -> bool {
    std::env::var("GITAVERSE_TEST_LARGE").is_ok_and(|v| v == "1")
}

fn paged_store(commits: &[TestCommit], page: usize) -> CommitGraphStore {
    let mut store = CommitGraphStore::new(CommitGraphStoreOptions {
        object_format: ObjectFormat::Sha1,
        initial_capacity: Some(commits.len()),
    });
    for chunk in commits.chunks(page) {
        store.append(&batch_of(chunk)).unwrap();
    }
    store
}

fn row_bytes(rows: &LaneRows<'_>) -> usize {
    rows.lane.len() * 2 + rows.color.len() * 2 + rows.edge_offsets.len() * 4 + rows.edges.len() * 4
}

#[test]
fn layout_of_100k_rows_stays_under_40_mb() {
    let store = paged_store(&synthetic_history(100_000, 2024, 24), 2000);
    for compact in [false, true] {
        let mut layout = LaneLayout::new(
            LaneLayoutOptions {
                compact,
                ..LaneLayoutOptions::default()
            },
            frozen_clock(),
        );
        // Paged like the UI does it: 2000 rows per extend.
        for to in (2000..=store.len()).step_by(2000) {
            smol::block_on(layout.extend(&store, 0, to, &CallOptions::default())).unwrap();
        }
        let rows = layout.rows();
        assert_eq!(rows.len(), 100_000);
        assert!(
            row_bytes(&rows) <= 40 * 1024 * 1024,
            "{} bytes",
            row_bytes(&rows)
        );
    }
}

#[test]
fn store_of_1m_rows_stays_under_150_mb() {
    // 1M commits: only with GITAVERSE_TEST_LARGE=1 (rust-coding-standards.md §10).
    if !large_tests_enabled() {
        return;
    }
    let store = paged_store(&synthetic_history(1_000_000, 7, 24), 2000);
    assert_eq!(store.len(), 1_000_000);
    assert!(
        store.bytes() <= 150 * 1024 * 1024,
        "{} bytes",
        store.bytes()
    );
}
