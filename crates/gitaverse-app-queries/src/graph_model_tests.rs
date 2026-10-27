//! Port of `queries/graph-model.test.ts` (with the `DomainGraphLayout` tests of
//! `queries/domain-graph-layout.test.ts`).

use std::sync::{Arc, Mutex};

use futures_lite::future::{block_on, yield_now, zip};
use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo, Revspec};
use gitaverse_graph::{CommitGraphStore, CommitGraphStoreOptions, GraphStoreView, LaneLayout};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Result, ResultStream,
    StreamSummary, deferred,
};
use gitaverse_ports::{
    ColumnarBatch, GraphLayoutPort, GraphOrder, GraphQuery, GraphSourcePort, LaneLayoutOptions,
};
use gitaverse_testing::FakeClock;
use gitaverse_testing::arb::{CommitDag, dag_to_commits};

use super::*;
use crate::commit_graph_service::CommitGraphPresence;
use crate::domain_graph_layout::DomainGraphLayout;
use crate::test_support::{batch_of, chain};

const F: ObjectFormat = ObjectFormat::Sha1;

fn commits(parents: &[Vec<usize>]) -> Vec<gitaverse_domain::Commit> {
    dag_to_commits(
        &CommitDag {
            parents: parents.to_vec(),
        },
        F,
    )
}

fn model_with(include: Vec<Revspec>, order: GraphOrder, exhausted: bool) -> GraphModel {
    GraphModel::new(GraphModelInit {
        object_format: F,
        layout: DomainGraphLayout::factory(Arc::new(FakeClock::new())),
        layout_options: LaneLayoutOptions::default(),
        paging: Paging {
            query: GraphQuery {
                include,
                order,
                ..GraphQuery::default()
            },
            streamed: 0,
        },
        order,
        commit_graph: CommitGraphPresence::Present,
        exhausted,
        initial_capacity: None,
    })
}

fn model() -> GraphModel {
    model_with(
        vec![Revspec::parse("HEAD").unwrap()],
        GraphOrder::Topo,
        false,
    )
}

/// A source yielding `batches`, then completing with `end`.
struct Source {
    batches: Vec<ColumnarBatch>,
    end: Option<AppError>,
    streams: Mutex<usize>,
}

fn source(batches: Vec<ColumnarBatch>, end: Option<AppError>) -> Source {
    Source {
        batches,
        end,
        streams: Mutex::new(0),
    }
}

impl GraphSourcePort for Source {
    fn stream(
        &self,
        _repo: &RepositoryInfo,
        _query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        *self.streams.lock().unwrap() += 1;
        let batches = self.batches.clone();
        let end = self.end.clone();
        ResultStream::with_cancel(
            move |push, token| async move {
                let mut count = 0;
                for b in batches {
                    if token.is_cancelled() {
                        break;
                    }
                    count += b.count as u64;
                    push.push(b).await;
                }
                match end {
                    None => Ok(StreamSummary {
                        count,
                        partial: false,
                    }),
                    Some(e) => Err(e),
                }
            },
            &opts.cancel,
        )
    }
}

fn repo() -> RepositoryInfo {
    RepositoryInfo {
        id: RepoId::parse("r").unwrap(),
        worktree: Some(RepoPath::parse("/repo").unwrap()),
        git_dir: RepoPath::parse("/repo/.git").unwrap(),
        common_dir: RepoPath::parse("/repo/.git").unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: F,
    }
}

const NOTHING: &(dyn Fn() + Send + Sync) = &|| {};

#[test]
fn runs_tasks_one_after_another_and_skips_a_queued_task_whose_token_is_cancelled() {
    block_on(async {
        let m = model();
        let order: Mutex<Vec<&str>> = Mutex::new(Vec::new());
        let (release, gate) = deferred::<()>();
        let never = CancellationToken::new();
        let c = CancellationToken::new();
        let first = m.run(
            || async {
                order.lock().unwrap().push("first:start");
                let _ = gate.await;
                order.lock().unwrap().push("first:end");
                Ok(1)
            },
            &never,
        );
        let second = m.run(
            || async {
                order.lock().unwrap().push("second");
                Ok(2)
            },
            &c,
        );
        let third_token = CancellationToken::new();
        let third = m.run(
            || async {
                order.lock().unwrap().push("third");
                Ok(3)
            },
            &third_token,
        );
        let driver = async {
            yield_now().await;
            c.cancel();
            release.resolve(());
        };
        let (((a, b), t), ()) = zip(zip(zip(first, second), third), driver).await;
        assert_eq!(a.unwrap(), 1);
        assert_eq!(b.unwrap_err().code(), ErrorCode::Cancelled);
        assert_eq!(t.unwrap(), 3);
        assert_eq!(
            *order.lock().unwrap(),
            ["first:start", "first:end", "third"]
        );
    });
}

#[test]
fn a_task_that_fails_does_not_wedge_the_queue() {
    // TS: a task that throws. Rust tasks fail with `Err` (a panic is a defect).
    block_on(async {
        let m = model();
        let never = CancellationToken::new();
        let bad: Result<()> = m
            .run(|| async { Err(AppError::internal("defect")) }, &never)
            .await;
        assert_eq!(bad.unwrap_err().code(), ErrorCode::Internal);
        assert_eq!(
            m.run(|| async { Ok("next") }, &never).await.unwrap(),
            "next"
        );
    });
}

#[test]
fn loads_batches_lays_them_out_and_counts_streamed_commits_limit_decides_exhaustion() {
    block_on(async {
        let all = commits(&[vec![], vec![0], vec![1], vec![2], vec![3]]);
        let m = model();
        let progress = Mutex::new(0);
        let count = || *progress.lock().unwrap() += 1;
        let src = source(vec![batch_of(&all[..2]), batch_of(&all[2..])], None);
        let o = CallOptions::default();
        assert_eq!(m.load(&src, &repo(), Some(5), &o, &count).await.unwrap(), 5);
        assert_eq!(*progress.lock().unwrap(), 2);
        assert_eq!(m.laid_out(), 5);
        assert!(!m.read(|s| s.exhausted));
        assert_eq!(m.read(|s| s.paging.streamed), 5);
        let empty = source(Vec::new(), None);
        assert_eq!(
            m.load(&empty, &repo(), Some(5), &o, NOTHING).await.unwrap(),
            0
        );
        assert!(m.read(|s| s.exhausted));
        assert!(m.complete());
        // Once exhausted nothing is streamed again.
        let again = source(vec![batch_of(&all)], None);
        assert_eq!(
            m.load(&again, &repo(), Some(5), &o, NOTHING).await.unwrap(),
            0
        );
        assert_eq!(*again.streams.lock().unwrap(), 0);
    });
}

#[test]
fn keeps_batches_loaded_before_a_source_failure() {
    block_on(async {
        let all = commits(&[vec![], vec![0], vec![1]]);
        let m = model();
        let failure = AppError::new(ErrorCode::ParseError, Message::new("k", "x"));
        let src = source(vec![batch_of(&all[..2])], Some(failure));
        let r = m
            .load(&src, &repo(), None, &CallOptions::default(), NOTHING)
            .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError);
        assert_eq!(m.read(|s| s.store.len()), 2);
        assert_eq!(m.read(|s| s.paging.streamed), 2);
        assert!(!m.read(|s| s.exhausted));
    });
}

#[test]
fn an_empty_walk_is_exhausted_without_streaming() {
    block_on(async {
        let m = GraphModel::new(GraphModelInit {
            object_format: ObjectFormat::Sha256,
            layout: DomainGraphLayout::factory(Arc::new(FakeClock::new())),
            layout_options: LaneLayoutOptions {
                compact: true,
                ..LaneLayoutOptions::default()
            },
            paging: Paging {
                query: GraphQuery {
                    order: GraphOrder::Date,
                    ..GraphQuery::default()
                },
                streamed: 0,
            },
            order: GraphOrder::Date,
            commit_graph: CommitGraphPresence::Absent,
            exhausted: false,
            initial_capacity: Some(10),
        });
        let src = source(Vec::new(), None);
        let r = m
            .load(&src, &repo(), Some(10), &CallOptions::default(), NOTHING)
            .await;
        assert_eq!(r.unwrap(), 0);
        assert_eq!(*src.streams.lock().unwrap(), 0);
        assert!(m.complete());
    });
}

#[test]
fn copies_every_row_including_parents_that_are_not_loaded_across_several_batches() {
    block_on(async {
        // 5000 commits in a chain; only the newest 4500 are loaded, so the last one's parent is
        // pending.
        let all = chain(5000);
        let mut store = CommitGraphStore::new(CommitGraphStoreOptions::new(F));
        store.append(&batch_of(&all[..4500])).unwrap();
        let mut copy = CommitGraphStore::new(CommitGraphStoreOptions::new(F));
        let mut batches = 0;
        store_batches(&store, &FakeClock::new(), &CancellationToken::new(), |b| {
            batches += 1;
            copy.append(&b).map(|_| ())
        })
        .await
        .unwrap();
        assert_eq!(batches, 2);
        assert_eq!(copy.len(), store.len());
        for row in [0, 1, 4095, 4096, 4499] {
            assert_eq!(copy.oid_at(row).unwrap(), store.oid_at(row).unwrap());
            assert_eq!(
                copy.subject_at(row).unwrap(),
                store.subject_at(row).unwrap()
            );
            assert_eq!(copy.time_at(row).unwrap(), store.time_at(row).unwrap());
            assert_eq!(
                copy.authors().get(copy.author_at(row).unwrap()).unwrap(),
                store.authors().get(store.author_at(row).unwrap()).unwrap()
            );
            assert_eq!(
                copy.parent_oid_at(row, 0).unwrap(),
                store.parent_oid_at(row, 0).unwrap()
            );
        }
        assert_eq!(copy.pending_parents(), store.pending_parents());
    });
}

#[test]
fn stops_with_the_cancellation_reason() {
    block_on(async {
        let mut store = CommitGraphStore::new(CommitGraphStoreOptions::new(F));
        store
            .append(&batch_of(&commits(&[vec![], vec![0]])))
            .unwrap();
        let c = CancellationToken::new();
        c.cancel();
        let mut called = false;
        let r = store_batches(&store, &FakeClock::new(), &c, |_| {
            called = true;
            Ok(())
        })
        .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert!(!called);
    });
}

// --- DomainGraphLayout (domain-graph-layout.test.ts) --------------------------------------------

fn store(parents: &[Vec<usize>]) -> CommitGraphStore {
    let mut s = CommitGraphStore::new(CommitGraphStoreOptions::new(F));
    s.append(&batch_of(&commits(parents))).unwrap();
    s
}

#[test]
fn lays_out_like_the_graph_crate_lane_layout_incrementally() {
    block_on(async {
        let st = store(&[vec![], vec![0], vec![0], vec![1, 2], vec![3], vec![2]]);
        let clock = Arc::new(FakeClock::new());
        let opts = LaneLayoutOptions {
            compact: true,
            ..LaneLayoutOptions::default()
        };
        let port = DomainGraphLayout::new(&st, &opts, clock.clone());
        assert_eq!(port.len(), 0);
        let o = CallOptions::default();
        let part = port.extend(&st, 0, 3, &opts, &o).await.unwrap();
        assert_eq!(part.lane.len(), 3);
        let full = port.extend(&st, 3, st.len(), &opts, &o).await.unwrap();
        let mut direct = LaneLayout::new(opts.clone(), clock);
        let direct = direct.extend(&st, 0, st.len(), &o).await.unwrap();
        assert_eq!(full.lane, direct.lane);
        assert_eq!(full.edges, direct.edges);
        assert_eq!(port.len(), st.len());
    });
}

#[test]
fn refuses_another_store_and_bad_windows_honours_cancellation() {
    block_on(async {
        let a = store(&[vec![], vec![0]]);
        let b = store(&[vec![], vec![0]]);
        let opts = LaneLayoutOptions::default();
        let port = (DomainGraphLayout::factory(Arc::new(FakeClock::new())))(&a, &opts);
        let o = CallOptions::default();
        assert_eq!(
            port.extend(&b, 0, 1, &opts, &o).await.unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            port.extend(&a, 0, 5, &opts, &o).await.unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        let c = CancellationToken::new();
        c.cancel();
        assert_eq!(
            port.extend(&a, 0, 2, &opts, &CallOptions::with_cancel(c))
                .await
                .unwrap_err()
                .code(),
            ErrorCode::Cancelled
        );
    });
}
