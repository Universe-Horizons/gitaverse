//! Benchmarks (B) of `CommitGraphService`, port of `queries/graph.bench.ts` (never asserted in
//! unit tests):
//!
//! - open on a 100k-commit history, first 2000 rows (target < 300 ms with a commit-graph);
//! - loading and laying out all 100k rows.
//!
//! The graph source is synthetic (columnar batches of a linear history with real-looking ids),
//! so the numbers measure the service, the store and the layout, not git. Prints one
//! `gitaverse-bench` protocol line per benchmark (`cargo xtask bench -p gitaverse-app-queries`).

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "benchmark setup")]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_app_queries::{
    CommitGraphProbe, CommitGraphService, CommitGraphServiceDeps, DomainGraphLayout, GraphLoadCount,
};
use gitaverse_application_testing::queries::{
    FakeMaintenance, QueryTestSession, batch_of, chain, linear, open_opts, session_of,
};
use gitaverse_domain::{Commit, ObjectFormat, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ResultStream, StreamSummary, TimerSource};
use gitaverse_ports::{ColumnarBatch, GraphQuery, GraphSourcePort};
use gitaverse_test_support::bench::{Bench, selected};
use gitaverse_testing::read_model::InMemoryReadModel;

const TOTAL: usize = 100_000;
const BATCH_ROWS: usize = 2048;

/// Streams the synthetic history honouring `skip` and `limit`.
struct Source {
    history: Arc<Vec<Commit>>,
}

impl GraphSourcePort for Source {
    fn stream(
        &self,
        _repo: &RepositoryInfo,
        query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        let history = Arc::clone(&self.history);
        let from = query.skip.map_or(0, |s| s as usize);
        let to = query
            .limit
            .map_or(TOTAL, |l| (from + l as usize).min(TOTAL));
        ResultStream::with_cancel(
            move |push, token| async move {
                let mut count = 0_u64;
                let mut i = from;
                while i < to && !token.is_cancelled() {
                    let end = to.min(i + BATCH_ROWS);
                    let b = batch_of(&history[i..end], ObjectFormat::Sha1);
                    count += b.count as u64;
                    push.push(b).await;
                    i = end;
                }
                Ok(StreamSummary {
                    count,
                    partial: false,
                })
            },
            &opts.cancel,
        )
    }
}

fn service(s: &QueryTestSession) -> CommitGraphService {
    let clock: Arc<dyn TimerSource> = Arc::new(s.clock.clone());
    CommitGraphService::new(CommitGraphServiceDeps::new(
        DomainGraphLayout::factory(Arc::clone(&clock)),
        Arc::new(FakeMaintenance::default()) as Arc<dyn CommitGraphProbe>,
        clock,
    ))
}

fn main() -> std::io::Result<()> {
    let args = gitaverse_test_support::bench::args();
    let mut out = std::io::stdout().lock();
    let history = Arc::new(chain(TOTAL));
    let mut model = InMemoryReadModel::new(&linear(1, None).build());
    model.graph = Arc::new(Source { history });
    let s = smol::block_on(session_of(Arc::new(model), None));

    let name = "queries/CommitGraphService 100k commits: open, first 2000 rows (target < 300 ms)";
    if selected(name, &args) {
        Bench::new(name)
            .target(Duration::from_millis(300))
            .run(&mut out, || {
                smol::block_on(async {
                    let graph = service(&s);
                    let h = graph
                        .open(
                            &s.session,
                            &open_opts(|x| x.initial_limit = 2000),
                            &CallOptions::default(),
                        )
                        .await
                        .unwrap();
                    let rows = graph.rows(&h.id, 0, 1000).unwrap().rows.len();
                    graph.dispose();
                    rows
                })
            })?;
    }

    let name = "queries/CommitGraphService 100k commits: open and load all";
    if selected(name, &args) {
        Bench::new(name).iterations(3).run(&mut out, || {
            smol::block_on(async {
                let graph = service(&s);
                let h = graph
                    .open(
                        &s.session,
                        &open_opts(|x| x.initial_limit = 2000),
                        &CallOptions::default(),
                    )
                    .await
                    .unwrap();
                let done = graph
                    .load_more(&h.id, GraphLoadCount::All, &CallOptions::default())
                    .await
                    .unwrap();
                graph.dispose();
                done.total
            })
        })?;
    }
    smol::block_on(s.dispose());
    Ok(())
}
