//! Shared fixtures of the `queries` module (feature `queries`), ported from
//! `packages/application/src/queries/__fixtures__/harness.ts`: [`FakeMaintenance`], [`linear`],
//! [`branchy`], [`session_of`], [`graph_of`], [`open_opts`], [`graph_queries`], [`changed`],
//! [`head`], [`oids`], [`batch_of`], [`chain`]. Used by the tests of `gitaverse-app-queries` and
//! `gitaverse-app-search`. Owner: the porter of `gitaverse-app-queries`.
//!
//! [`session_of`] builds what TS `createTestSession({ readModel })` builds: a real
//! `RepositorySession` from a real `RepositoryRegistry` (production lock, caches, generations
//! and refresh scheduler) over the in-memory read model, on a fake clock, a fake watcher and an
//! in-memory file system, with every engine port call recorded ([`Recorder`], TS
//! `recordEngine`, the root [`record_engine`] of this crate). It predates the root
//! `create_test_session` and can move onto it.
//!
//! Recorded arguments leave out the repository (TS `args[0]`) and the call options, which are
//! kept apart ([`RecordedCall::priority`], [`RecordedCall::timeout`], [`RecordedCall::cancel`]):
//! TS `args[1]` is Rust `args[0]`. TS tests that monkeypatch a read-model method install a
//! [`Hook`] instead; it runs before the model is called and may answer in its place.

#![allow(
    clippy::missing_panics_doc,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test fixtures fail loudly on setup defects, as the TS helpers throw"
)]

use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_app_queries::{
    CommitGraphProbe, CommitGraphService, CommitGraphServiceDeps, DomainGraphLayout,
    GraphOpenOptions, GraphOpenOrder, GraphRow, sha256_hex,
};
use gitaverse_app_session::{
    CommitGraphState, EngineFactory, OpenOptions, RefreshCause, RepoChanged, RepoEvent,
    RepositoryRegistry, RepositoryRegistryDeps, RepositorySession, ResourceGovernor,
    ResourceGovernorOptions, SessionCore,
};
use gitaverse_domain::{
    ChangeArea, Commit, Identity, ObjectFormat, Oid, RefName, RepositoryInfo, Signature,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, Result, TimerSource};
use gitaverse_ports::{ColumnarBatch, GitEngine, GraphQuery, NoopDisposer};
use gitaverse_testing::read_model::{
    InMemoryReadModel, InMemoryReadModelOptions, ReadModelMethod, ScenarioBuilder,
    ScenarioBuilderOptions, ScenarioCommit, ScenarioData,
};
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryFileSystem, InMemoryFileSystemOptions,
    RecordingLogger,
};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// --- recording ---------------------------------------------------------------------------------

// The recorder is the root one of this crate (TS `recordEngine`); re-exported here for the
// tests of the queries and search modules.
pub use crate::recorder::{Hook, RecordedCall, Recorder, record_engine};

// --- sessions ----------------------------------------------------------------------------------

/// The engine factory of a test session: discovery answers with the fixed repository, `create`
/// hands out the recorded engine.
struct FixedFactory {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl EngineFactory for FixedFactory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(std::future::ready(Ok(self.info.clone())))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        Box::pin(std::future::ready(Ok(self.engine.clone())))
    }
}

/// A repository session over the in-memory read model with everything recorded (TS
/// `TestSession` as `sessionOf` builds it). Dereferences to the `RepositorySession`, so it can
/// be passed where a `QuerySession` (`&SessionCore`) is expected.
pub struct QueryTestSession {
    /// The session (pass `&s.session` where an `Arc<impl StatusSession>` is expected).
    pub session: Arc<RepositorySession>,
    /// The registry that opened it.
    pub registry: Arc<RepositoryRegistry>,
    /// The fake clock of the registry, lock and refresh.
    pub clock: FakeClock,
    /// The read side.
    pub model: Arc<InMemoryReadModel>,
    /// The recorded engine calls and the hooks.
    pub recorder: Arc<Recorder>,
    /// The fake file watcher.
    pub watcher: Arc<FakeFileWatcher>,
    /// The in-memory file system (refresh fingerprints).
    pub fs: Arc<InMemoryFileSystem>,
}

impl std::fmt::Debug for QueryTestSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryTestSession")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Deref for QueryTestSession {
    type Target = RepositorySession;

    fn deref(&self) -> &RepositorySession {
        &self.session
    }
}

impl QueryTestSession {
    /// The session core (TS `QuerySession`).
    pub fn core(&self) -> &SessionCore {
        self.session.core()
    }

    /// Every recorded engine call.
    pub fn calls(&self) -> Vec<RecordedCall> {
        self.recorder.calls()
    }

    /// Recorded calls of `name` (`refs.enrich`).
    pub fn calls_of(&self, name: &str) -> Vec<RecordedCall> {
        self.recorder.calls_of(name)
    }

    /// Calls the read model answered for `method` (TS `model.callCount('refs.list')`).
    pub fn call_count(&self, method: ReadModelMethod) -> usize {
        self.model.call_count(Some(method))
    }

    /// Calls the read model answered in total (TS `model.callCount()`).
    pub fn total_calls(&self) -> usize {
        self.model.call_count(None)
    }

    /// Disposes the session and its registry.
    pub async fn dispose(&self) {
        self.session.dispose().await;
        self.registry.dispose().await;
    }
}

/// Seeds a minimal git dir layout (the refresh scheduler fingerprints it).
fn seed_git_dir(fs: &InMemoryFileSystem, info: &RepositoryInfo) {
    let dir = info.git_dir.as_str().trim_end_matches('/');
    fs.seed([
        (format!("{dir}/HEAD"), "ref: refs/heads/main\n".to_owned()),
        (format!("{dir}/index"), "DIRC-index-v1".to_owned()),
        (
            format!("{dir}/refs/heads/main"),
            format!("{}\n", "a".repeat(40)),
        ),
        (format!("{dir}/config"), "[core]\n".to_owned()),
    ]);
}

/// Where the data of a session comes from: plain scenario data (with an optional graph batch
/// size) or a ready model the test keeps mutating.
#[derive(Debug, Clone)]
pub enum ModelSource {
    /// Scenario data; the model is built with the batch size of [`session_of`] (default 256).
    Data(Box<ScenarioData>),
    /// A model the test owns.
    Model(Arc<InMemoryReadModel>),
}

impl From<ScenarioData> for ModelSource {
    fn from(data: ScenarioData) -> Self {
        Self::Data(Box::new(data))
    }
}

impl From<Arc<InMemoryReadModel>> for ModelSource {
    fn from(model: Arc<InMemoryReadModel>) -> Self {
        Self::Model(model)
    }
}

/// A session over `data` (or a model) with everything recorded (TS `sessionOf(data, {
/// batchSize })`).
pub async fn session_of(
    data: impl Into<ModelSource>,
    batch_size: Option<usize>,
) -> QueryTestSession {
    let model = match data.into() {
        ModelSource::Model(model) => model,
        ModelSource::Data(data) => Arc::new(InMemoryReadModel::with_options(
            &data,
            InMemoryReadModelOptions {
                capabilities: None,
                batch_size: Some(batch_size.unwrap_or(256)),
            },
        )),
    };
    let info = model.data().repo;
    let recorder = Arc::new(Recorder::default());
    let engine = record_engine(
        GitEngine::new(model.engine(), Arc::new(NoopDisposer)),
        &recorder,
    );
    let clock = FakeClock::new();
    let fs = Arc::new(InMemoryFileSystem::with_options(
        InMemoryFileSystemOptions {
            windows: false,
            clock: Some(Arc::new(clock.clone())),
        },
    ));
    seed_git_dir(&fs, &info);
    let watcher = Arc::new(FakeFileWatcher::new());
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_secs(60),
        },
        Arc::new(clock.clone()),
    ));
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(FixedFactory {
            info: info.clone(),
            engine,
        }),
        watcher: Arc::clone(&watcher) as Arc<_>,
        fs: Arc::clone(&fs) as Arc<_>,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
        governor,
        refresh: gitaverse_app_session::RefreshSchedulerOptions::default(),
    }));
    let root = info
        .worktree
        .as_ref()
        .unwrap_or(&info.git_dir)
        .as_str()
        .to_owned();
    let session = registry
        .open(
            Path::new(&root),
            OpenOptions::default(),
            &CallOptions::default(),
        )
        .await
        .unwrap_or_else(|e| panic!("session_of: open: {:?} {}", e.code(), e.message().fallback));
    QueryTestSession {
        session,
        registry,
        clock,
        model,
        recorder,
        watcher,
        fs,
    }
}

/// Bumps `areas` on the session and emits `repo.changed` as a refresh would (TS `changed`).
pub fn changed(s: &SessionCore, areas: &[ChangeArea]) {
    let generations = s.generations.bump(areas);
    s.caches.invalidate(areas);
    s.events.emit(&RepoEvent::Changed(RepoChanged {
        areas: areas.to_vec(),
        generations,
        cause: RefreshCause::Manual,
    }));
}

// --- scenarios ---------------------------------------------------------------------------------

/// A builder for a repository at `/repo` (TS `scenarioBuilder({ path: '/repo' })`).
pub fn repo_builder() -> ScenarioBuilder {
    ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/repo".into()),
        ..ScenarioBuilderOptions::default()
    })
}

/// A linear history `c0 ← c1 ← ... ← c<n-1>` on `main`, appended to `b` (TS `linear`).
pub fn linear(n: usize, b: Option<ScenarioBuilder>) -> ScenarioBuilder {
    let mut b = b.unwrap_or_else(repo_builder);
    for i in 0..n {
        b = b.commit(
            &format!("c{i}"),
            ScenarioCommit::new()
                .file("f.txt", format!("{i}\n"))
                .author(Identity::new(
                    format!("Author {}", i % 3),
                    format!("a{}@example.com", i % 3),
                )),
        );
    }
    b
}

/// A small branchy history: main (a, b, m), feature (f1, f2) merged as m, topic off b, tag v1
/// on a, `origin/main` at b as main's upstream (TS `branchy`).
pub fn branchy() -> ScenarioBuilder {
    repo_builder()
        .commit("a", ScenarioCommit::new().file("a.txt", "a\n"))
        .commit("b", ScenarioCommit::new().file("a.txt", "b\n"))
        .branch("feature", Some("b"), false)
        .branch("topic", Some("b"), false)
        .checkout("feature")
        .commit("f1", ScenarioCommit::new().file("f.txt", "1\n"))
        .commit("f2", ScenarioCommit::new().file("f.txt", "2\n"))
        .checkout("topic")
        .commit("t1", ScenarioCommit::new().file("t.txt", "1\n"))
        .checkout("main")
        .merge("m", &["feature"], None)
        .tag("v1", Some("a"), Some("release 1"))
        .remote_branch("origin", "main", Some("b"))
        .upstream("main", "origin", None)
}

/// `refs/heads/<name>` (TS `head`).
pub fn head(name: &str) -> RefName {
    RefName::parse(&format!("refs/heads/{name}")).unwrap()
}

/// Oids of rows as a compact list (TS `oids`).
pub fn oids(rows: &[GraphRow]) -> Vec<Oid> {
    rows.iter().map(|r| r.oid.clone()).collect()
}

/// A columnar batch of `commits` in the given order (graph tests that bypass a source).
pub fn batch_of(commits: &[Commit], format: ObjectFormat) -> ColumnarBatch {
    let mut b = ColumnarBatch::empty(format);
    b.count = commits.len();
    let mut parents = 0_u32;
    for c in commits {
        b.oids.extend(c.oid.to_bytes());
        for p in &c.parents {
            b.parent_oids.extend(p.to_bytes());
            parents += 1;
        }
        b.parent_offsets.push(parents);
        b.author_times.push(c.author.time);
        b.author_names.push(c.author.name.clone());
        b.author_emails.push(c.author.email.clone());
        b.subjects.push(c.subject.clone());
        b.is_merge.push(c.parents.len() > 1);
    }
    b
}

/// A linear chain of `n` commits, newest first, with uniformly distributed ids (the graph
/// store's id index hashes leading bytes, so zero-padded test ids would all collide).
pub fn chain(n: usize) -> Vec<Commit> {
    let id = |i: i64| Oid::parse(&sha256_hex(&format!("commit {i}"))[..40]).unwrap();
    (0..n)
        .rev()
        .map(|i| {
            let i = i64::try_from(i).unwrap();
            let sig = Signature {
                name: format!("A{}", i % 7),
                email: format!("a{}@x.org", i % 7),
                time: 1_700_000_000 + i,
                offset_minutes: 0,
            };
            Commit {
                oid: id(i),
                tree: id(-1),
                parents: if i == 0 { Vec::new() } else { vec![id(i - 1)] },
                author: sig.clone(),
                committer: sig,
                subject: format!("c{i}"),
                body: String::new(),
                signature: None,
                trailers: None,
            }
        })
        .collect()
}

// --- the graph service -------------------------------------------------------------------------

/// A commit-graph probe whose answer the test sets (TS `FakeMaintenance`).
#[derive(Debug)]
pub struct FakeMaintenance {
    state: Mutex<Result<CommitGraphState>>,
    calls: AtomicUsize,
}

impl Default for FakeMaintenance {
    fn default() -> Self {
        Self {
            state: Mutex::new(Ok(CommitGraphState::Present)),
            calls: AtomicUsize::new(0),
        }
    }
}

impl FakeMaintenance {
    /// Sets the answer of later probes.
    pub fn set(&self, state: Result<CommitGraphState>) {
        *lock(&self.state) = state;
    }

    /// Number of probes so far.
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl CommitGraphProbe for FakeMaintenance {
    fn ensure<'a>(
        &'a self,
        _session: &'a SessionCore,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphState>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = if opts.cancel.is_cancelled() {
            Err(AppError::cancelled())
        } else {
            lock(&self.state).clone()
        };
        Box::pin(std::future::ready(answer))
    }
}

/// The graph service of `s` with a fake probe (TS `graphOf`); `over` adjusts the deps. The
/// logger records what the service logs once installed (`let _log = logger.install()`).
pub fn graph_of(
    s: &QueryTestSession,
    over: impl FnOnce(&mut CommitGraphServiceDeps),
) -> (CommitGraphService, Arc<FakeMaintenance>, RecordingLogger) {
    let maintenance = Arc::new(FakeMaintenance::default());
    let clock: Arc<dyn TimerSource> = Arc::new(s.clock.clone());
    let mut deps = CommitGraphServiceDeps::new(
        DomainGraphLayout::factory(Arc::clone(&clock)),
        Arc::clone(&maintenance) as Arc<dyn CommitGraphProbe>,
        clock,
    );
    over(&mut deps);
    (
        CommitGraphService::new(deps),
        maintenance,
        RecordingLogger::new(),
    )
}

/// Default open options (TS `openOpts`): 2000 commits, no filters, `Auto` order, no compaction.
#[expect(
    clippy::default_trait_access,
    reason = "GraphFilters is the graph crate's, which this crate does not depend on"
)]
pub fn open_opts(over: impl FnOnce(&mut GraphOpenOptions)) -> GraphOpenOptions {
    let mut opts = GraphOpenOptions {
        initial_limit: 2000,
        filters: Default::default(),
        order: GraphOpenOrder::Auto,
        layout: gitaverse_ports::LaneLayoutOptions::default(),
    };
    over(&mut opts);
    opts
}

/// The graph queries the engine received, in order (TS `graphQueries`).
pub fn graph_queries(s: &QueryTestSession) -> Vec<GraphQuery> {
    s.calls_of("graph.stream")
        .into_iter()
        .filter_map(|c| c.args.first().cloned())
        .map(|v| serde_json::from_value(v).unwrap())
        .collect()
}

// --- real repositories (port of `queries/__fixtures__/real-repo.ts`) ---------------------------

/// A write engine pool registry with nothing to dispose: the read engine owns its `cat-file`
/// pools and disposes them with the session (a commit-graph write does not need them closed).
struct NoPools;

impl gitaverse_git_engine::PoolRegistry for NoPools {
    fn dispose_for<'a>(&'a self, _repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The real git CLI engine (read and write ports) for repositories of a fixture environment:
/// git located once, the fixture environment (temporary `HOME`, pinned config) for every
/// command, the real OS ports of `gitaverse_git_fixtures::real_os`. Predates the root
/// `real_git_engine_factory` of this crate.
struct RealEngineFactory {
    installation: gitaverse_git_exec::GitInstallation,
    executor: gitaverse_git_exec::GitExecutor,
    fs: Arc<dyn gitaverse_ports::FileSystemPort>,
    clock: Arc<dyn gitaverse_ports::ClockPort>,
}

impl RealEngineFactory {
    async fn new(repo: &gitaverse_git_fixtures::Repo) -> Self {
        use gitaverse_git_exec::{
            ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, GitLocator,
            GitLocatorDeps, ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
        };
        use gitaverse_git_fixtures::real_os::{
            RealClock, RealEnv, RealFileSystem, RealProcessSpawner,
        };
        let clock = RealClock::new();
        let spawner: Arc<dyn gitaverse_ports::ProcessSpawnerPort> =
            Arc::new(RealProcessSpawner::with_clock(&clock));
        let clock: Arc<dyn gitaverse_ports::ClockPort> = Arc::new(clock);
        let fs: Arc<dyn gitaverse_ports::FileSystemPort> = Arc::new(RealFileSystem);
        let env: Arc<dyn gitaverse_ports::EnvPort> = Arc::new(RealEnv::new(repo.env().clone()));
        let program = std::path::PathBuf::from(repo.git_executable());
        let preferred = program
            .is_absolute()
            .then(|| program.to_string_lossy().into_owned());
        let locator = GitLocator::new(GitLocatorDeps {
            env,
            fs: Arc::clone(&fs),
            spawner: Arc::clone(&spawner),
            env_policy: EnvPolicy::default(),
        });
        let located = locator
            .locate(preferred.as_deref(), &CallOptions::default())
            .await
            .unwrap_or_else(|e| panic!("real_session: locate git: {}", e.message().fallback));
        let installation = GitInstallation {
            env: repo.env().clone(),
            ..located
        };
        let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
            max_concurrent: 6,
            reserved_interactive: 1,
            per_repo_max: 6,
            clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
            metrics: Arc::new(gitaverse_kernel::NoopMetrics),
            aging: None,
            class_max: ClassMax::default(),
        })
        .unwrap();
        let executor = GitExecutor::new(GitExecutorDeps {
            spawner,
            scheduler,
            clock: Arc::clone(&clock),
            metrics: Arc::new(gitaverse_kernel::NoopMetrics),
            classifier: Arc::new(StderrClassifier::new()),
            index_lock_retry_delay: Some(Duration::from_millis(20)),
            exit_grace: None,
        });
        Self {
            installation,
            executor,
            fs,
            clock,
        }
    }

    fn engine(&self) -> GitEngine {
        use gitaverse_git_exec::{CatFileBatchPool, CatFileBatchPoolOptions, GitRunner};
        let executor: Arc<dyn GitRunner> = Arc::new(self.executor.clone());
        let pool_runner = Arc::clone(&executor);
        let installation = self.installation.clone();
        let clock = Arc::clone(&self.clock);
        let read = gitaverse_git_engine::create_git_cli_read_engine(
            gitaverse_git_engine::GitCliReadEngineDeps {
                installation: self.installation.clone(),
                executor: Arc::clone(&executor),
                pool: Arc::new(move |repo: &RepositoryInfo| {
                    Arc::new(
                        CatFileBatchPool::new(
                            Arc::clone(&pool_runner),
                            repo,
                            CatFileBatchPoolOptions {
                                max: 2,
                                idle: Duration::from_secs(10),
                                inline_max_bytes: 1024 * 1024,
                                installation: installation.clone(),
                                clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
                                max_body_bytes: None,
                            },
                        )
                        .unwrap(),
                    ) as Arc<dyn gitaverse_git_engine::read::ObjectPool>
                }),
                fs: Arc::clone(&self.fs),
                clock: Arc::clone(&self.clock),
                capabilities_override: gitaverse_git_engine::read::CapabilitiesOverride::default(),
                graph_batch_size: None,
            },
        );
        let write = gitaverse_git_engine::create_git_cli_write_engine(
            gitaverse_git_engine::GitCliWriteEngineDeps {
                installation: self.installation.clone(),
                executor,
                fs: Arc::clone(&self.fs),
                clock: Arc::clone(&self.clock),
                pools: Arc::new(NoPools),
            },
        );
        GitEngine::new(read.read_engine(), read.disposer()).with_write(write)
    }
}

/// A session over a real fixture repository on the real git CLI engine (read and write ports,
/// commit-graph maintenance included), with every read port call recorded and the lock's
/// `writeStart` areas collected (TS `realSession` with `recorded.events.ofType
/// ('lock.writeStart')`). Dereferences to the `RepositorySession`.
pub struct RealQuerySession {
    /// The session.
    pub session: Arc<RepositorySession>,
    /// The registry that opened it.
    pub registry: Arc<RepositoryRegistry>,
    /// The fake clock of the registry, lock and refresh (the engine uses the real one).
    pub clock: FakeClock,
    /// The recorded engine calls.
    pub recorder: Arc<Recorder>,
    write_starts: Arc<Mutex<Vec<Vec<ChangeArea>>>>,
    _lock_events: gitaverse_kernel::Release,
}

impl std::fmt::Debug for RealQuerySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealQuerySession")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Deref for RealQuerySession {
    type Target = RepositorySession;

    fn deref(&self) -> &RepositorySession {
        &self.session
    }
}

impl RealQuerySession {
    /// The areas of every `writeStart` of the session's lock so far.
    pub fn write_starts(&self) -> Vec<Vec<ChangeArea>> {
        lock(&self.write_starts).clone()
    }

    /// Disposes the session and its registry (the engine's `cat-file` pools with it).
    pub async fn dispose(&self) {
        self.session.dispose().await;
        self.registry.dispose().await;
    }
}

/// A session over `repo` on the real git CLI engine (TS `realSession`); the test reports its
/// own edits with [`changed`] (TS `sync`).
pub async fn real_session(repo: &gitaverse_git_fixtures::Repo) -> RealQuerySession {
    let factory = RealEngineFactory::new(repo).await;
    let recorder = Arc::new(Recorder::default());
    let engine = record_engine(factory.engine(), &recorder);
    let info = engine
        .discovery
        .discover(repo.path(), &CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("real_session: discover: {}", e.message().fallback));
    let clock = FakeClock::new();
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_secs(60),
        },
        Arc::new(clock.clone()),
    ));
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(FixedFactory {
            info: info.clone(),
            engine,
        }),
        watcher: Arc::new(FakeFileWatcher::new()),
        fs: Arc::new(gitaverse_git_fixtures::real_os::RealFileSystem),
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
        governor,
        refresh: gitaverse_app_session::RefreshSchedulerOptions::default(),
    }));
    let session = registry
        .open(repo.path(), OpenOptions::default(), &CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("real_session: open: {}", e.message().fallback));
    let write_starts: Arc<Mutex<Vec<Vec<ChangeArea>>>> = Arc::default();
    let sink = Arc::clone(&write_starts);
    let lock_events = session.lock.events.on(move |e| {
        if let gitaverse_app_session::RepoLockEvent::WriteStart { touches } = e {
            lock(&sink).push(touches.clone());
        }
    });
    RealQuerySession {
        session,
        registry,
        clock,
        recorder,
        write_starts,
        _lock_events: lock_events,
    }
}
