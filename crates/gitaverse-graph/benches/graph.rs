//! Graph engine benchmarks (testing.md §9), port of `graph/graph.bench.ts`. Targets, enforced by
//! `cargo xtask bench` and never asserted in tests: 100k rows layout < 1.5 s and < 40 MB; a
//! 1M-row store <= 150 MB. (The layout's 8 ms yield interval is covered by the unit tests.) Each
//! benchmark prints one `gitaverse-bench` protocol line.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a benchmark binary treats a broken setup as fatal"
)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_domain::ObjectFormat;
use gitaverse_graph::{
    ColumnarBatch, CommitGraphStore, CommitGraphStoreOptions, EDGE_WORDS, Edge, GraphStoreView,
    LaneLayout, LaneLayoutOptions, LaneRows, read_edge,
};
use gitaverse_kernel::{CallOptions, Release, TimerSource};
use gitaverse_test_support::bench::{Bench, BenchRecord, Metric, format_line, selected};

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

const MIB: f64 = 1024.0 * 1024.0;

fn main() -> std::io::Result<()> {
    let args = gitaverse_test_support::bench::args();
    let mut out = std::io::stdout().lock();
    let clock: Arc<dyn TimerSource> = Arc::new(WallClock(Instant::now()));
    let history = synthetic_history(100_000, 2024, 24);
    let store = store_of(&history, 2000);

    let name = "graph/100k rows: full layout (target < 1.5 s, < 40 MB)";
    if selected(name, &args) {
        let mut bytes = 0;
        let record = Bench::new(name)
            .iterations(3)
            .target(Duration::from_millis(1500))
            .measure(|| {
                let mut layout = LaneLayout::new(LaneLayoutOptions::default(), Arc::clone(&clock));
                let rows =
                    smol::block_on(layout.extend(&store, 0, store.len(), &CallOptions::default()))
                        .unwrap();
                assert_eq!(rows.len(), store.len());
                bytes = row_bytes(&rows);
            });
        emit(&mut out, record, metric("layout bytes", bytes, 40.0 * MIB))?;
    }

    let name = "graph/100k rows: paged layout, 2000 rows per extend";
    if selected(name, &args) {
        Bench::new(name).iterations(3).run(&mut out, || {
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
            layout.len()
        })?;
    }

    let name = "graph/1M rows: build the store from 2000-row pages (target <= 150 MB)";
    if selected(name, &args) {
        let million = synthetic_history(1_000_000, 7, 24);
        let mut bytes = 0;
        let record = Bench::new(name).iterations(1).warmup(0).measure(|| {
            let store = store_of(&million, 2000);
            assert_eq!(store.len(), 1_000_000);
            bytes = store.bytes();
        });
        emit(&mut out, record, metric("store bytes", bytes, 150.0 * MIB))?;
    }
    // Keeps the crate-root imports the shared fixture module resolves through `crate::` in use.
    let _: Option<Edge> = read_edge(&[0; EDGE_WORDS], 0);
    let _ = ColumnarBatch::empty(ObjectFormat::Sha1);
    Ok(())
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a byte count far below 2^52 reported as a metric"
)]
fn metric(name: &str, bytes: usize, max: f64) -> Metric {
    Metric {
        name: name.to_owned(),
        value: bytes as f64,
        unit: "B".to_owned(),
        max: Some(max),
    }
}

/// Prints `record` with `metric`, measured during the run.
fn emit(
    out: &mut impl std::io::Write,
    mut record: BenchRecord,
    metric: Metric,
) -> std::io::Result<()> {
    record.metrics.push(metric);
    let line = format_line(&record).map_err(std::io::Error::other)?;
    writeln!(out, "{line}")
}
