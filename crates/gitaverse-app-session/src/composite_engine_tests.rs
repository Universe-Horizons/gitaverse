//! Port of `session/composite-engine.test.ts`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::future::{block_on, zip};
use gitaverse_kernel::{CancellationToken, Message};
use gitaverse_ports::GraphOrder;
use gitaverse_testing::read_model::{
    InMemoryReadModel, ScenarioBuilder, default_capabilities, files,
};

use super::*;
use crate::test_harness::engine_of;

fn unsupported() -> AppError {
    AppError::new(ErrorCode::Unsupported, Message::new("u", "unsupported"))
}

struct Fixture {
    model: InMemoryReadModel,
    repo: RepositoryInfo,
    builder: ScenarioBuilder,
}

impl Fixture {
    fn oid(&self, label: &str) -> Oid {
        self.builder.oid(label)
    }
}

fn model() -> Fixture {
    let builder = ScenarioBuilder::new()
        .commit("a", files(&[("a.txt", "a\n")]))
        .commit("b", files::<&str>(&[]));
    let data = builder.build();
    Fixture {
        model: InMemoryReadModel::new(&data),
        repo: data.repo.clone(),
        builder,
    }
}

fn base(m: &Fixture) -> PartialEngine {
    PartialEngine::from(engine_of(&m.model).0)
}

fn unsupported_stream<T: Send + 'static>() -> ResultStream<T> {
    ResultStream::new(|_, _| async { Err(unsupported()) })
}

async fn drain<T: Send + 'static>(mut s: ResultStream<T>) -> (Vec<T>, Result<StreamSummary>) {
    let mut items = Vec::new();
    while let Some(x) = s.next().await {
        items.push(x);
    }
    let completion = s.completion().await;
    (items, completion)
}

fn graph_query(rev: &Oid, order: GraphOrder) -> GraphQuery {
    GraphQuery {
        include: vec![Revspec::parse(rev.as_str()).unwrap()],
        exclude: Vec::new(),
        order,
        limit: None,
        skip: None,
        paths: Vec::new(),
        first_parent: false,
        authors: Vec::new(),
        since: None,
        until: None,
    }
}

fn head() -> Revspec {
    Revspec::parse("HEAD").unwrap()
}

fn opts() -> CallOptions {
    CallOptions::default()
}

/// What an accelerator's `CommitLogPort` method answers.
#[derive(Clone)]
enum Answer {
    Unsupported,
    Fail(AppError),
}

/// A log port that answers `commit` as configured, `rev_parse` with `rev` when set, and
/// `Unsupported` otherwise (TS: a partial port object).
struct AccLog {
    commit: Answer,
    rev: Option<Oid>,
    calls: AtomicUsize,
}

impl AccLog {
    fn new(commit: Answer, rev: Option<Oid>) -> Arc<Self> {
        Arc::new(Self {
            commit,
            rev,
            calls: AtomicUsize::new(0),
        })
    }
}

fn no<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    Box::pin(async { Err(unsupported()) })
}

impl CommitLogPort for AccLog {
    fn commit<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.commit.clone();
        Box::pin(async move {
            match answer {
                Answer::Unsupported => Err(unsupported()),
                Answer::Fail(e) => Err(e),
            }
        })
    }

    fn commits<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a [Oid],
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        no()
    }

    fn search(
        &self,
        _: &RepositoryInfo,
        _: &CommitQuery,
        _: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        unsupported_stream()
    }

    fn rev_parse<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        let rev = self.rev.clone();
        Box::pin(async move { rev.ok_or_else(unsupported) })
    }

    fn merge_base<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a Revspec,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        no()
    }

    fn is_ancestor<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a Revspec,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        no()
    }

    fn containing_refs<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Oid,
        _: ContainingRefKind,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        no()
    }
}

fn with_log(log: Arc<dyn CommitLogPort>) -> PartialEngine {
    PartialEngine {
        log: Some(log),
        ..PartialEngine::default()
    }
}

#[derive(Default)]
struct FakeMaintenance {
    calls: Mutex<Vec<String>>,
}

impl MaintenancePort for FakeMaintenance {
    fn write_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CommitGraphWriteOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.calls.lock().unwrap().push("write".to_owned());
        Box::pin(async { Ok(()) })
    }

    fn has_commit_graph<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        Box::pin(async {
            Ok(CommitGraphInfo {
                present: true,
                changed_paths: false,
            })
        })
    }

    fn gc<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a GcOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn routes_each_port_to_the_first_delegate_that_provides_it() {
    let m = model();
    let maintenance = Arc::new(FakeMaintenance::default());
    let port: Arc<dyn MaintenancePort> = Arc::clone(&maintenance) as Arc<dyn MaintenancePort>;
    let engine = create_composite_engine(
        &[
            PartialEngine {
                maintenance: Some(Arc::clone(&port)),
                ..PartialEngine::default()
            },
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    assert!(Arc::ptr_eq(engine.maintenance.as_ref().unwrap(), &port));
    assert!(Arc::ptr_eq(&engine.refs, &m.model.refs));
    assert_eq!(engine.capabilities, default_capabilities());
    assert!(engine.commit.is_none());
    assert!(!engine.has(EngineMember::Commit));
    block_on(engine.maintenance.as_ref().unwrap().write_commit_graph(
        &m.repo,
        &CommitGraphWriteOptions {
            changed_paths: true,
        },
        &opts(),
    ))
    .unwrap();
    assert_eq!(*maintenance.calls.lock().unwrap(), ["write"]);
}

#[test]
fn falls_back_to_the_next_delegate_on_unsupported_async_result_methods() {
    let m = model();
    let accelerator = AccLog::new(Answer::Unsupported, Some(m.oid("a")));
    let engine = create_composite_engine(
        &[
            with_log(Arc::clone(&accelerator) as Arc<dyn CommitLogPort>),
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    let c = block_on(engine.log.commit(&m.repo, &m.oid("b"), &opts())).unwrap();
    assert_eq!(c.oid, m.oid("b"));
    assert_eq!(accelerator.calls.load(Ordering::SeqCst), 1);
    // A supported answer is final, even when the next delegate would answer differently.
    assert_eq!(
        block_on(engine.log.rev_parse(&m.repo, &head(), &opts())).unwrap(),
        m.oid("a")
    );
    // A method the first delegate does not support is answered by the second.
    assert_eq!(
        block_on(engine.log.merge_base(&m.repo, &head(), &head(), &opts())).unwrap(),
        Some(m.oid("b"))
    );
}

#[test]
fn other_errors_are_final() {
    let m = model();
    let failure = AppError::new(ErrorCode::NotFound, Message::new("n", "nf"));
    let engine = create_composite_engine(
        &[
            with_log(AccLog::new(Answer::Fail(failure.clone()), None)),
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    assert_eq!(
        block_on(engine.log.commit(&m.repo, &m.oid("a"), &opts())).unwrap_err(),
        failure
    );
}

#[test]
fn the_last_unsupported_answer_is_returned_when_nobody_supports_the_call() {
    let m = model();
    let port: Arc<dyn CommitLogPort> = AccLog::new(Answer::Unsupported, None);
    let engine = create_composite_engine(
        &[
            with_log(Arc::clone(&port)),
            with_log(Arc::clone(&port)),
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    let mut lone_base = base(&m);
    lone_base.log = Some(Arc::clone(&port));
    let lone = create_composite_engine(
        &[
            with_log(Arc::clone(&port)),
            with_log(Arc::clone(&port)),
            lone_base,
        ],
        default_capabilities(),
    )
    .unwrap();
    assert!(block_on(engine.log.commit(&m.repo, &m.oid("a"), &opts())).is_ok());
    let r = block_on(lone.log.commit(&m.repo, &m.oid("a"), &opts()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Unsupported);
}

/// A graph source that first answers `Unsupported` without yielding.
struct UnsupportedGraph(AtomicUsize);

impl GraphSourcePort for UnsupportedGraph {
    fn stream(
        &self,
        _: &RepositoryInfo,
        _: &GraphQuery,
        _: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        self.0.fetch_add(1, Ordering::SeqCst);
        unsupported_stream()
    }
}

fn with_graph(graph: Arc<dyn GraphSourcePort>) -> PartialEngine {
    PartialEngine {
        graph: Some(graph),
        ..PartialEngine::default()
    }
}

#[test]
fn routes_each_graph_source_call_falling_back_when_the_stream_is_unsupported_before_yielding() {
    let m = model();
    let accelerator = Arc::new(UnsupportedGraph(AtomicUsize::new(0)));
    let engine = create_composite_engine(
        &[
            with_graph(Arc::clone(&accelerator) as Arc<dyn GraphSourcePort>),
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    let (items, completion) = block_on(drain(engine.graph.stream(
        &m.repo,
        &graph_query(&m.oid("b"), GraphOrder::Topo),
        &opts(),
    )));
    assert_eq!(accelerator.0.load(Ordering::SeqCst), 1);
    assert_eq!(items.iter().map(|b| b.count).sum::<usize>(), 2);
    assert_eq!(
        completion.unwrap(),
        StreamSummary {
            count: items.len() as u64,
            partial: false
        }
    );
}

/// The model's stream, ending with `Unsupported` after its records.
struct PartialGraph(Arc<dyn GraphSourcePort>);

impl GraphSourcePort for PartialGraph {
    fn stream(
        &self,
        repo: &RepositoryInfo,
        query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        let mut inner = self.0.stream(repo, query, opts);
        ResultStream::new(|push, _| async move {
            while let Some(b) = inner.next().await {
                push.push(b).await;
            }
            Err(unsupported())
        })
    }
}

#[test]
fn does_not_fall_back_once_the_first_stream_yielded_records() {
    let m = model();
    let partial: Arc<dyn GraphSourcePort> = Arc::new(PartialGraph(Arc::clone(&m.model.graph)));
    let engine =
        create_composite_engine(&[with_graph(partial), base(&m)], default_capabilities()).unwrap();
    let (items, completion) = block_on(drain(engine.graph.stream(
        &m.repo,
        &graph_query(&m.oid("b"), GraphOrder::Date),
        &opts(),
    )));
    assert_ne!(items.len(), 0);
    assert_eq!(completion.unwrap_err().code(), ErrorCode::Unsupported);
}

/// A stream that waits for cancellation, then answers `Unsupported`.
struct SlowGraph;

impl GraphSourcePort for SlowGraph {
    fn stream(
        &self,
        _: &RepositoryInfo,
        _: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        ResultStream::with_cancel(
            |_, token: CancellationToken| async move {
                token.cancelled().await;
                Err(unsupported())
            },
            &opts.cancel,
        )
    }
}

#[test]
fn streams_other_completions_unchanged_and_supports_cancellation() {
    let m = model();
    let engine = create_composite_engine(
        &[with_graph(Arc::new(SlowGraph)), base(&m)],
        default_capabilities(),
    )
    .unwrap();
    let mut s = engine.graph.stream(
        &m.repo,
        &graph_query(&m.oid("a"), GraphOrder::Topo),
        &opts(),
    );
    let completion = s.completion();
    // Start iterating: the slow stream yields nothing until cancelled.
    assert!(block_on(future::poll_once(s.next())).is_none());
    s.cancel();
    assert!(block_on(s.next()).is_none());
    assert_eq!(
        block_on(completion).unwrap_err().code(),
        ErrorCode::Cancelled
    );
}

#[test]
fn falls_back_for_other_stream_methods_too_history_search() {
    let m = model();
    let engine = create_composite_engine(
        &[with_log(AccLog::new(Answer::Unsupported, None)), base(&m)],
        default_capabilities(),
    )
    .unwrap();
    let query = CommitQuery {
        refs: Some(gitaverse_ports::CommitRefs::All),
        ..CommitQuery::default()
    };
    let (items, completion) = block_on(drain(engine.log.search(&m.repo, &query, &opts())));
    assert_eq!(items.len(), 2);
    assert!(completion.is_ok());
}

// `routes methods defined on a class prototype` and `passes synchronous non-promise results
// through` are waived: they test JavaScript reflection over arbitrary objects; Rust routes typed
// trait methods (PARITY.md).

#[test]
fn treats_null_ports_as_absent() {
    let m = model();
    let engine = create_composite_engine(
        &[
            PartialEngine {
                commit: None,
                ..PartialEngine::default()
            },
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    assert!(engine.commit.is_none());
}

struct RejectingDisposer(AtomicUsize);

impl EngineDisposer for RejectingDisposer {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
}

#[test]
fn disposes_every_distinct_delegate_once_and_never_rejects() {
    let m = model();
    let (engine_a, counter) = engine_of(&m.model);
    let a = PartialEngine::from(engine_a);
    let rejected = Arc::new(RejectingDisposer(AtomicUsize::new(0)));
    let b = PartialEngine {
        disposer: Some(Arc::clone(&rejected) as Arc<dyn EngineDisposer>),
        ..PartialEngine::default()
    };
    let engine = create_composite_engine(
        &[a.clone(), b, a, PartialEngine::default()],
        default_capabilities(),
    )
    .unwrap();
    block_on(zip(engine.dispose(), engine.dispose()));
    block_on(engine.dispose());
    assert_eq!(counter.count(), 1);
    assert_eq!(rejected.0.load(Ordering::SeqCst), 1);
}

#[test]
fn requires_every_read_port_a_configuration_defect() {
    let e =
        create_composite_engine(&[PartialEngine::default()], default_capabilities()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    let cause = e.cause().unwrap().message.clone();
    assert!(cause.contains("no delegate provides discovery"), "{cause}");
}

#[test]
fn lists_every_engine_port_key() {
    assert_eq!(ENGINE_PORT_KEYS.len(), 21);
    let m = model();
    let p = base(&m);
    assert!(ENGINE_PORT_KEYS[..9].iter().all(|k| p.has(*k)));
    assert!(format!("{p:?}").contains("discovery"));
}

// --- Rust additions: every routed port forwards ------------------------------------------------

#[test]
fn routes_every_read_port_over_two_providers() {
    let m = model();
    let engine = create_composite_engine(&[base(&m), base(&m)], default_capabilities()).unwrap();
    let o = opts();
    block_on(async {
        let repo = &m.repo;
        assert!(engine.discovery.head(repo, &o).await.is_ok());
        assert!(engine.discovery.operation_state(repo, &o).await.is_ok());
        assert!(
            engine
                .refs
                .list(repo, &RefListOptions::default(), &o)
                .await
                .is_ok()
        );
        assert!(engine.refs.stashes(repo, &o).await.is_ok());
        assert!(engine.config.list(Some(repo), &o).await.is_ok());
        assert!(engine.log.commits(repo, &[m.oid("a")], &o).await.is_ok());
        assert!(
            engine
                .log
                .is_ancestor(repo, &head(), &head(), &o)
                .await
                .is_ok()
        );
        let rev = Revspec::parse(m.oid("b").as_str()).unwrap();
        let path = RepoRelativePath::parse("a.txt").unwrap();
        assert!(engine.blob.info(repo, &rev, &path, &o).await.is_ok());
        assert!(engine.blob.ls_tree(repo, &rev, None, &o).await.is_ok());
        let (items, done) = drain(engine.history.history(
            repo,
            &path,
            &FileHistoryOptions::default(),
            &o,
        ))
        .await;
        assert!(done.is_ok());
        assert_ne!(items.len(), 0);
    });
}

// --- Rust addition (Architecture, ADR-0009): the recursive tree listing ------------------------

/// A blob port that answers only `ls_tree_recursive`: `Unsupported`, or a fixed listing.
struct AccBlob {
    listing: Option<TreeListing>,
    calls: AtomicUsize,
}

impl AccBlob {
    fn new(listing: Option<TreeListing>) -> Arc<Self> {
        Arc::new(Self {
            listing,
            calls: AtomicUsize::new(0),
        })
    }
}

impl BlobPort for AccBlob {
    fn read<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a RepoRelativePath,
        _: &'a BlobReadOptions,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        no()
    }

    fn info<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: &'a RepoRelativePath,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        no()
    }

    fn ls_tree<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: Option<&'a RepoRelativePath>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        no()
    }

    fn ls_tree_recursive<'a>(
        &'a self,
        _: &'a RepositoryInfo,
        _: &'a Revspec,
        _: Option<usize>,
        _: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let listing = self.listing.clone();
        Box::pin(async move { listing.ok_or_else(unsupported) })
    }
}

fn with_blob(blob: Arc<dyn BlobPort>) -> PartialEngine {
    PartialEngine {
        blob: Some(blob),
        ..PartialEngine::default()
    }
}

#[test]
fn routes_the_recursive_tree_listing_to_the_delegate_that_supports_it() {
    let m = model();
    let rev = Revspec::parse(m.oid("a").as_str()).unwrap();
    let unsupported = AccBlob::new(None);
    let engine = create_composite_engine(
        &[
            with_blob(Arc::clone(&unsupported) as Arc<dyn BlobPort>),
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    let listing = block_on(engine.blob.ls_tree_recursive(&m.repo, &rev, None, &opts())).unwrap();
    let paths: Vec<&str> = listing.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["a.txt"]);
    assert!(!listing.truncated);
    assert_eq!(unsupported.calls.load(Ordering::SeqCst), 1);
    // A supported answer is final, even when the next delegate would answer differently.
    let fixed = TreeListing {
        entries: Vec::new(),
        truncated: true,
    };
    let supported = AccBlob::new(Some(fixed.clone()));
    let engine = create_composite_engine(
        &[
            with_blob(Arc::clone(&unsupported) as Arc<dyn BlobPort>),
            with_blob(Arc::clone(&supported) as Arc<dyn BlobPort>),
            base(&m),
        ],
        default_capabilities(),
    )
    .unwrap();
    assert_eq!(
        block_on(
            engine
                .blob
                .ls_tree_recursive(&m.repo, &rev, Some(1), &opts())
        )
        .unwrap(),
        fixed
    );
    assert_eq!(supported.calls.load(Ordering::SeqCst), 1);
    assert_eq!(unsupported.calls.load(Ordering::SeqCst), 2);
}
