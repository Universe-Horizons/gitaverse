//! Graph engine benchmarks (testing.md §9), port of `graph/graph.bench.ts`. Targets, reported
//! and never asserted in tests: 100k rows layout < 1.5 s and < 40 MB; a 1M-row store <= 150 MB;
//! the layout yields about every 8 ms. Run with `cargo bench -p gitaverse-graph` (the xtask bench
//! runner of wave 2 will collect the numbers).

#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    reason = "a benchmark binary reports on stdout and treats a broken setup as fatal"
)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_domain::ObjectFormat;
use gitaverse_graph::{
    ColumnarBatch, CommitGraphStore, CommitGraphStoreOptions, EDGE_WORDS, Edge, GraphStoreView,
    LaneLayout, LaneLayoutOptions, LaneRows, read_edge,
};
use gitaverse_kernel::{CallOptions, Release, TimerSource};

#[allow(
    dead_code,
    reason = "shared with the unit tests; not every helper is used here"
)]
#[path = "../src/test_fixtures.rs"]
mod test_fixtures;

use test_fixtures::{TestCommit, batch_of, synthetic_history};

/// Wall-clock time for the layout's time slicing.
struct WallClock(Instant);

impl TimerSource for WallClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn set_timeout(&self, _delay: Duration, _callback: Box<dyn FnOnce() + Send>) -> Release {
        Release::noop()
    }
}

fn store_of(commits: &[TestCommit], page: usize) -> CommitGraphStore {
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

fn bench(name: &str, iterations: u32, mut run: impl FnMut() -> String) {
    let _ = run(); // warm-up
    let start = Instant::now();
    let mut note = String::new();
    for _ in 0..iterations {
        note = run();
    }
    let mean = start.elapsed() / iterations;
    println!("{name}: {mean:?} per iteration ({note})");
}

fn main() {
    let clock: Arc<dyn TimerSource> = Arc::new(WallClock(Instant::now()));
    let history = synthetic_history(100_000, 2024, 24);
    let store = store_of(&history, 2000);
    bench(
        "100k rows: full layout (target < 1.5 s, < 40 MB)",
        3,
        || {
            let mut layout = LaneLayout::new(LaneLayoutOptions::default(), Arc::clone(&clock));
            let rows =
                smol::block_on(layout.extend(&store, 0, store.len(), &CallOptions::default()))
                    .unwrap();
            format!("{} rows, {} bytes", rows.len(), row_bytes(&rows))
        },
    );
    bench("100k rows: paged layout, 2000 rows per extend", 3, || {
        let mut layout = LaneLayout::new(
            LaneLayoutOptions {
                compact: true,
                ..LaneLayoutOptions::default()
            },
            Arc::clone(&clock),
        );
        for to in (2000..=store.len()).step_by(2000) {
            smol::block_on(layout.extend(&store, 0, to, &CallOptions::default())).unwrap();
        }
        format!("{} rows", layout.len())
    });
    let million = synthetic_history(1_000_000, 7, 24);
    bench(
        "1M rows: build the store from 2000-row pages (target <= 150 MB)",
        1,
        || {
            let store = store_of(&million, 2000);
            format!("{} rows, {} bytes", store.len(), store.bytes())
        },
    );
    // Keeps the crate-root imports the shared fixture module resolves through `crate::` in use.
    let _: Option<Edge> = read_edge(&[0; EDGE_WORDS], 0);
    let _ = ColumnarBatch::empty(ObjectFormat::Sha1);
}
