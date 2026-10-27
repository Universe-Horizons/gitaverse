//! Unit-test harness: a real session (lock, caches, generations, refresh) over fakes (port of
//! `session/__fixtures__/harness.ts`).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::yield_now;
use gitaverse_domain::{
    ObjectFormat, RepoId, RepoPath, RepoRelativePath, RepositoryInfo, StatusCode, StatusEntry,
    StatusModes, WorkingTreeStatus,
};
use gitaverse_kernel::{
    BoxFuture, ByteBudget, CallOptions, CancellationToken, Release, Result, TimerSource, deferred,
};
use gitaverse_ports::{
    DirEntry, EngineDisposer, FileStat, FileSystemPort, GitEngine, MaintenancePort, RefUpdatePort,
    RemoveOptions, StatusOptions, StatusPort,
};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, ScenarioData, files};
use gitaverse_testing::{
    FakeClock, FakeMetrics, InMemoryFileSystem, InMemoryFileSystemOptions, RecordingLogger,
};
use smol::LocalExecutor;
use tracing::subscriber::DefaultGuard;

use crate::generation_clock::GenerationClock;
use crate::refresh_scheduler::{RefreshScheduler, RefreshSchedulerDeps, RefreshSchedulerOptions};
use crate::repo_lock::{RepoLock, RepoLockDeps};
use crate::repository_session::{RepositorySession, SessionCore, SessionCoreInit};
use crate::session_caches::{SessionCaches, SessionCachesOptions};
use crate::session_types::{RepoChanged, RepoEvent, SessionVisibility};
use crate::tasks::BackgroundTasks;

/// Milliseconds.
pub(crate) const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Runs `body` on a single-threaded executor whose tasks (the harness's background runner)
/// progress whenever the body yields.
pub(crate) fn run_local<F: Future<Output = ()>>(
    body: impl FnOnce(&'static LocalExecutor<'static>) -> F,
) {
    let ex: &'static LocalExecutor<'static> = Box::leak(Box::new(LocalExecutor::new()));
    smol::block_on(ex.run(body(ex)));
}

/// Options of [`make_info`].
#[derive(Debug, Clone, Default)]
pub(crate) struct InfoOptions {
    pub(crate) root: Option<&'static str>,
    pub(crate) id: Option<&'static str>,
    pub(crate) git_dir: Option<&'static str>,
    pub(crate) common_dir: Option<&'static str>,
    pub(crate) bare: bool,
    pub(crate) shallow: bool,
}

/// `RepositoryInfo` for a POSIX test repository at `root`.
pub(crate) fn make_info(o: &InfoOptions) -> RepositoryInfo {
    let root = o.root.unwrap_or("/repo");
    let common_dir = o
        .common_dir
        .map_or_else(|| format!("{root}/.git"), str::to_owned);
    RepositoryInfo {
        id: RepoId::parse(o.id.unwrap_or("scenario-repo")).unwrap(),
        worktree: (!o.bare).then(|| RepoPath::parse(root).unwrap()),
        git_dir: RepoPath::parse(o.git_dir.unwrap_or(&common_dir)).unwrap(),
        common_dir: RepoPath::parse(&common_dir).unwrap(),
        is_bare: o.bare,
        is_shallow: o.shallow,
        object_format: ObjectFormat::Sha1,
    }
}

/// Seeds a minimal git dir layout into `fs`.
pub(crate) fn seed_git_dir(fs: &InMemoryFileSystem, git_dir: &str) {
    fs.seed([
        (
            format!("{git_dir}/HEAD"),
            "ref: refs/heads/main\n".to_owned(),
        ),
        (format!("{git_dir}/index"), "DIRC-index-v1".to_owned()),
        (
            format!("{git_dir}/refs/heads/main"),
            format!("{}\n", "a".repeat(40)),
        ),
        (format!("{git_dir}/config"), "[core]\n".to_owned()),
    ]);
}

/// An untracked status entry.
pub(crate) fn untracked(path: &str) -> StatusEntry {
    StatusEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        orig_path: None,
        index: StatusCode::Untracked,
        worktree: StatusCode::Untracked,
        submodule: None,
        modes: StatusModes {
            head: "000000".to_owned(),
            index: "000000".to_owned(),
            worktree: "100644".to_owned(),
        },
        conflict: None,
        path_lossy: false,
    }
}

/// Counts `dispose` calls.
#[derive(Debug, Default)]
pub(crate) struct CountingDisposer(pub(crate) AtomicUsize);

impl EngineDisposer for CountingDisposer {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(()))
    }
}

impl CountingDisposer {
    pub(crate) fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// Wraps a read model as a full `GitEngine` (dispose counted).
pub(crate) fn engine_of(model: &InMemoryReadModel) -> (GitEngine, Arc<CountingDisposer>) {
    let disposer = Arc::new(CountingDisposer::default());
    let engine = GitEngine::new(
        model.engine(),
        Arc::clone(&disposer) as Arc<dyn EngineDisposer>,
    );
    (engine, disposer)
}

/// Resolves after `delay` of `clock` time.
pub(crate) fn sleep(
    clock: &FakeClock,
    delay: Duration,
) -> impl Future<Output = ()> + Send + 'static {
    let (resolve, wait) = deferred::<()>();
    let timer: Release = TimerSource::set_timeout(
        clock,
        delay,
        Box::new(move || {
            resolve.resolve(());
        }),
    );
    async move {
        let _timer = timer;
        let _ = wait.await;
    }
}

/// A status port that counts calls and optionally takes fake time.
struct DelayedStatus {
    inner: Arc<dyn StatusPort>,
    clock: FakeClock,
    delay: Option<Duration>,
    calls: Arc<AtomicUsize>,
}

impl StatusPort for DelayedStatus {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(delay) = self.delay.filter(|d| !d.is_zero()) {
                sleep(&self.clock, delay).await;
            }
            self.inner.status(repo, status, opts).await
        })
    }
}

/// A file system that counts `stat` calls (TS `vi.spyOn(fs, 'stat')`).
pub(crate) struct CountingFs {
    pub(crate) inner: Arc<InMemoryFileSystem>,
    pub(crate) stats: AtomicUsize,
}

impl FileSystemPort for CountingFs {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.inner.read_file(path, opts)
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        self.stats.fetch_add(1, Ordering::SeqCst);
        self.inner.stat(path, opts)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        self.inner.read_dir(path, opts)
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

/// Options of [`Harness::new`].
#[derive(Clone)]
pub(crate) struct HarnessOptions {
    pub(crate) visibility: SessionVisibility,
    pub(crate) refresh: RefreshSchedulerOptions,
    /// Fake-clock time every status read takes.
    pub(crate) status_delay: Option<Duration>,
    pub(crate) ref_update: Option<Arc<dyn RefUpdatePort>>,
    pub(crate) maintenance: Option<Arc<dyn MaintenancePort>>,
    pub(crate) info: Option<RepositoryInfo>,
    pub(crate) start: bool,
    /// Run the background tasks on the executor (default true).
    pub(crate) runner: bool,
}

impl Default for HarnessOptions {
    fn default() -> Self {
        Self {
            visibility: SessionVisibility::Visible,
            refresh: RefreshSchedulerOptions {
                idle_refresh_index: Some(Duration::ZERO),
                ..RefreshSchedulerOptions::default()
            },
            status_delay: None,
            ref_update: None,
            maintenance: None,
            info: None,
            start: true,
            runner: true,
        }
    }
}

/// A session with every collaborator faked, events recorded.
pub(crate) struct Harness {
    pub(crate) clock: FakeClock,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) counting_fs: Arc<CountingFs>,
    pub(crate) info: RepositoryInfo,
    pub(crate) logger: RecordingLogger,
    pub(crate) _metrics: Arc<FakeMetrics>,
    pub(crate) model: Arc<InMemoryReadModel>,
    pub(crate) engine: GitEngine,
    pub(crate) disposer: Arc<CountingDisposer>,
    pub(crate) generations: Arc<GenerationClock>,
    pub(crate) caches: Arc<SessionCaches>,
    pub(crate) lock: Arc<RepoLock>,
    pub(crate) core: SessionCore,
    pub(crate) session: Arc<RepositorySession>,
    pub(crate) refresh: RefreshScheduler,
    pub(crate) tasks: BackgroundTasks,
    pub(crate) events: Arc<Mutex<Vec<RepoEvent>>>,
    status_calls: Arc<AtomicUsize>,
    dispose_hooks: Arc<AtomicUsize>,
    pub(crate) _runner: CancellationToken,
    _subscriptions: Vec<Release>,
    _log: DefaultGuard,
}

pub(crate) fn scenario() -> ScenarioData {
    ScenarioBuilder::new()
        .commit("a", files(&[("a.txt", "a\n")]))
        .build()
}

impl Harness {
    pub(crate) async fn new(ex: &'static LocalExecutor<'static>, o: HarnessOptions) -> Self {
        let clock = FakeClock::new();
        let fs = Arc::new(InMemoryFileSystem::with_options(
            InMemoryFileSystemOptions {
                windows: false,
                clock: Some(Arc::new(clock.clone())),
            },
        ));
        let info = o
            .info
            .clone()
            .unwrap_or_else(|| make_info(&InfoOptions::default()));
        seed_git_dir(&fs, info.git_dir.as_str());
        let logger = RecordingLogger::new();
        let log = logger.install();
        let metrics = Arc::new(FakeMetrics::new());
        let model = Arc::new(InMemoryReadModel::new(&scenario()));
        let status_calls = Arc::new(AtomicUsize::new(0));
        let (mut engine, disposer) = engine_of(&model);
        engine.status = Arc::new(DelayedStatus {
            inner: Arc::clone(&model.status),
            clock: clock.clone(),
            delay: o.status_delay,
            calls: Arc::clone(&status_calls),
        });
        engine.ref_update = o.ref_update.clone();
        engine.maintenance = o.maintenance.clone();
        let generations = Arc::new(GenerationClock::new());
        let budget = ByteBudget::new(1_000_000);
        let caches = Arc::new(SessionCaches::new(
            Arc::clone(&generations),
            &budget.reserve("s", 1),
            SessionCachesOptions::default(),
        ));
        let lock = Arc::new(RepoLock::new(RepoLockDeps {
            clock: Arc::new(clock.clone()),
            metrics: Arc::clone(&metrics) as Arc<_>,
        }));
        let core = SessionCore::new(SessionCoreInit {
            id: info.id.clone(),
            info: info.clone(),
            engine: engine.clone(),
            lock: Arc::clone(&lock),
            caches: Arc::clone(&caches),
            generations: Arc::clone(&generations),
            visibility: o.visibility,
        });
        let tasks = BackgroundTasks::new();
        let counting_fs = Arc::new(CountingFs {
            inner: Arc::clone(&fs),
            stats: AtomicUsize::new(0),
        });
        let refresh = RefreshScheduler::new(
            core.clone(),
            RefreshSchedulerDeps {
                clock: Arc::new(clock.clone()),
                fs: Arc::clone(&counting_fs) as Arc<_>,
                tasks: tasks.clone(),
            },
            &o.refresh,
        );
        let dispose_hooks = Arc::new(AtomicUsize::new(0));
        let hooks = Arc::clone(&dispose_hooks);
        let session = Arc::new(RepositorySession::new(
            core.clone(),
            refresh.clone(),
            Box::new(move || {
                hooks.fetch_add(1, Ordering::SeqCst);
                Box::pin(std::future::ready(Ok(())))
            }),
        ));
        let events: Arc<Mutex<Vec<RepoEvent>>> = Arc::default();
        let recorded = Arc::clone(&events);
        let subscription = core
            .events
            .on(move |e| recorded.lock().unwrap().push(e.clone()));
        let runner = CancellationToken::new();
        if o.runner {
            let tasks = tasks.clone();
            let token = runner.clone();
            ex.spawn(async move { tasks.run(token).await }).detach();
        }
        if o.start {
            refresh.start().await.unwrap();
        }
        Self {
            clock,
            fs,
            counting_fs,
            info,
            logger,
            _metrics: metrics,
            model,
            engine,
            disposer,
            generations,
            caches,
            lock,
            core,
            session,
            refresh,
            tasks,
            events,
            status_calls,
            dispose_hooks,
            _runner: runner,
            _subscriptions: vec![subscription],
            _log: log,
        }
    }

    /// The `repo.changed` payloads so far.
    pub(crate) fn changed(&self) -> Vec<RepoChanged> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                RepoEvent::Changed(c) => Some(c.clone()),
                _ => None,
            })
            .collect()
    }

    /// The areas of every `repo.changed` so far.
    pub(crate) fn changed_areas(&self) -> Vec<Vec<gitaverse_domain::ChangeArea>> {
        self.changed().into_iter().map(|c| c.areas).collect()
    }

    /// Recorded events with the given TS name.
    pub(crate) fn events_named(&self, name: &str) -> Vec<RepoEvent> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.name() == name)
            .cloned()
            .collect()
    }

    pub(crate) fn stat_calls(&self) -> usize {
        self.counting_fs.stats.load(Ordering::SeqCst)
    }

    pub(crate) fn status_calls(&self) -> usize {
        self.status_calls.load(Ordering::SeqCst)
    }

    pub(crate) fn dispose_hooks(&self) -> usize {
        self.dispose_hooks.load(Ordering::SeqCst)
    }

    /// Advances fake time, letting tasks woken by each timer run (TS `clock.advance`).
    pub(crate) async fn advance(&self, n: u64) {
        self.clock.advance_and_settle(ms(n)).await;
    }

    /// Lets pending work (fs fakes, the refresh queue) settle without moving time.
    pub(crate) async fn settle(&self) {
        settle(&self.clock).await;
    }

    /// Fires every pending timer and settles, until quiet (TS `quiesce`).
    pub(crate) async fn quiesce(&self) {
        for _ in 0..5 {
            while self.clock.pending_timers() > 0 {
                let Some(at) = self.clock.next_timer_at() else {
                    break;
                };
                let now = self.clock.elapsed();
                self.clock.advance_and_settle(at.saturating_sub(now)).await;
            }
            self.settle().await;
        }
    }

    /// Seeds `path` with `content`.
    pub(crate) fn seed(&self, path: &str, content: impl AsRef<[u8]>) {
        self.fs.seed_file(path, content);
    }
}

/// Lets the executor run woken tasks without moving time.
pub(crate) async fn settle(clock: &FakeClock) {
    for _ in 0..3 {
        clock.advance_and_settle(Duration::ZERO).await;
        for _ in 0..64 {
            yield_now().await;
        }
    }
}
