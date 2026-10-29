//! `create_test_session`: a real `RepositorySession` (registry-built: real lock, caches,
//! generations and refresh scheduler) over fakes or a real engine, with everything recorded
//! (port of `test-session.ts`).
//!
//! Differences from TypeScript:
//!
//! - TS adds properties to the registry's session object; Rust returns a [`TestSession`] that
//!   owns the session (`Arc<RepositorySession>`, also reachable through `Deref`) next to the
//!   fakes and recordings.
//! - TS rejects on setup defects; Rust returns `Err` (`InvalidArgument` for missing options,
//!   the engine's code for a failed discovery, the state's error when the initial state cannot
//!   be read), its fallback text starting with `createTestSession:` as the TS message does.
//! - TS `repo` is any object with `path` and `state()`; Rust takes a [`SessionRepo`] (a fixture
//!   `Repo`, or a stand-in implementing the trait).
//! - Background work (debounced refreshes, status reloads) runs on the registry's
//!   `BackgroundTasks`; [`TestSession::emit_change`] drives it while it lets the debounce
//!   elapse. Nothing else drives it, so work started by other calls waits for the next
//!   `emit_change` (or `s.registry.tasks()`).
//! - The logger is not installed as the thread's default subscriber (that would tie the session
//!   to its thread); tests that read logs call `s.logger.install()`.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use futures_lite::future::yield_now;
use gitaverse_app_session::{
    EngineFactory, OpenOptions, PartialEngine, RefreshSchedulerOptions, RepoEvent, RepoLockEvent,
    RepositoryRegistry, RepositoryRegistryDeps, RepositorySession, ResourceGovernor,
    ResourceGovernorOptions, SessionVisibility,
};
use gitaverse_domain::{ChangeArea, RepositoryInfo};
use gitaverse_git_fixtures::{ObservableState, Repo};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result, TimerSource, deferred,
};
use gitaverse_ports::{FileSystemPort, GitEngine, NoopDisposer, ProcessSpawnerPort};
use gitaverse_testing::process::FakeProcessSpawner;
use gitaverse_testing::read_model::{
    InMemoryReadModel, ScenarioBuilder, ScenarioBuilderOptions, ScenarioData, files,
};
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem,
    InMemoryFileSystemOptions, RecordingLogger, WatchKind,
};

use crate::command_runner::{CommandResult, CommandRunner, CommandSpec, no_command_runner};
use crate::local_stack::real_clock;
use crate::model_state::observable_state_of_scenario;
use crate::node_fs::node_file_system;
use crate::recorder::{
    RecordedCall, RecordedEvents, Recorder, Sequence, SessionEvent, record_engine, subscribe_all,
};
use crate::repo_model::read_model_of_repo;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a test session needs from a repository (TS: the `Repo` members `createTestSession`
/// reads): where it is and its observable state. A fixture [`Repo`] is one; tests implement it
/// for stand-ins (a path with a scripted state).
pub trait SessionRepo: Send + Sync {
    /// The worktree (or bare directory).
    fn path(&self) -> &Path;

    /// The observable state.
    ///
    /// # Errors
    ///
    /// The repository's error (a git failure).
    fn state(&self) -> Result<ObservableState>;

    /// The fixture repository, when this is one (its snapshot feeds the default read model).
    fn fixture(&self) -> Option<&Repo> {
        None
    }
}

impl SessionRepo for Repo {
    fn path(&self) -> &Path {
        Repo::path(self)
    }

    fn state(&self) -> Result<ObservableState> {
        Repo::state(self)
    }

    fn fixture(&self) -> Option<&Repo> {
        Some(self)
    }
}

/// The read side of a session served from memory: a model the test keeps (and may mutate), or
/// plain scenario data (TS `InMemoryReadModel | ScenarioData`).
#[derive(Debug, Clone)]
pub enum ReadModelSource {
    /// A model the test owns.
    Model(Arc<InMemoryReadModel>),
    /// Scenario data; the session builds the model.
    Data(Box<ScenarioData>),
}

impl From<ScenarioData> for ReadModelSource {
    fn from(data: ScenarioData) -> Self {
        Self::Data(Box::new(data))
    }
}

impl From<Arc<InMemoryReadModel>> for ReadModelSource {
    fn from(model: Arc<InMemoryReadModel>) -> Self {
        Self::Model(model)
    }
}

impl From<InMemoryReadModel> for ReadModelSource {
    fn from(model: InMemoryReadModel) -> Self {
        Self::Model(Arc::new(model))
    }
}

/// Builds the command runner of a session from the finished session (TS `commands`).
pub type CommandRunnerFactory =
    Box<dyn FnOnce(&TestSession) -> Arc<dyn CommandRunner> + Send + Sync>;

/// Runs once, after the session and the registry are disposed (TS `onDispose`).
pub type DisposeHook = Box<dyn FnOnce() -> Result<()> + Send + Sync>;

/// Options of [`create_test_session`] (TS `TestSessionOptions`).
#[derive(Default)]
pub struct TestSessionOptions {
    /// Read side served from memory (a model, or plain scenario data).
    pub read_model: Option<ReadModelSource>,
    /// Write ports to install (typically scripted stubs); merged over the base engine (TS
    /// `Partial<WriteEngine>`: only the write members of the partial engine are used).
    pub write: Option<PartialEngine>,
    /// Process spawner for engines built on the session (default a `FakeProcessSpawner`).
    pub spawner: Option<Arc<dyn ProcessSpawnerPort>>,
    /// The fake clock (default a new one).
    pub clock: Option<FakeClock>,
    /// The fake watcher (default a new one).
    pub watcher: Option<Arc<FakeFileWatcher>>,
    /// The document store (default a new one).
    pub store: Option<Arc<InMemoryDocumentStore>>,
    /// A real temporary repository: supplies the data (when no model is given) and real paths.
    pub repo: Option<Arc<dyn SessionRepo>>,
    /// A ready engine (with `repo`, which supplies the path to discover).
    pub engine: Option<GitEngine>,
    /// An engine factory such as [`RealGitEngineFactory`](crate::RealGitEngineFactory) (needs
    /// `repo`).
    pub engine_factory: Option<Arc<dyn EngineFactory>>,
    /// File system for the refresh fingerprint (default: real with a real engine, in memory
    /// otherwise).
    pub fs: Option<Arc<dyn FileSystemPort>>,
    /// The command pipeline bound to the session; default answers `Unsupported`.
    pub commands: Option<CommandRunnerFactory>,
    /// Runs once, after the session and the registry are disposed.
    pub on_dispose: Option<DisposeHook>,
}

impl std::fmt::Debug for TestSessionOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestSessionOptions")
            .field("read_model", &self.read_model.is_some())
            .field("repo", &self.repo.as_ref().map(|r| r.path().to_path_buf()))
            .field("engine", &self.engine.is_some())
            .field("engine_factory", &self.engine_factory.is_some())
            .finish_non_exhaustive()
    }
}

/// What a test session recorded (TS `recorded`): events and engine calls in one shared order.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// The session's `repo.*`/`refresh.failed` events and the lock's
    /// `lock.writeStart`/`lock.writeEnd`.
    pub events: RecordedEvents<SessionEvent>,
    /// Every engine port call (and the hooks that may answer read calls).
    pub recorder: Arc<Recorder>,
}

impl Recorded {
    /// Every engine port call so far, in order (TS `calls`).
    pub fn calls(&self) -> Vec<RecordedCall> {
        self.recorder.calls()
    }
}

/// Refresh options of a test session (TS `refreshOptions`).
const MIN_WAIT: Duration = Duration::from_millis(150);
const MAX_WAIT: Duration = Duration::from_millis(2000);

/// Settling of a refresh that does real file I/O: the longest wait, the quiet time after which
/// the refresh is taken as finished, and the poll interval (real time; TS `realSettle`).
const REAL_SETTLE_MAX: Duration = Duration::from_secs(5);
const REAL_SETTLE_QUIET: Duration = Duration::from_millis(50);
const REAL_SETTLE_POLL: Duration = Duration::from_millis(2);

const REPO_EVENTS: [&str; 4] = [
    "repo.changed",
    "repo.degraded",
    "refresh.failed",
    "repo.visibilityChanged",
];

type StateFn = Arc<dyn Fn() -> Result<ObservableState> + Send + Sync>;

/// A repository session plus the fakes it runs on and what it recorded (TS `TestSession`).
/// Dereferences to the `RepositorySession`.
pub struct TestSession {
    /// The session (pass `&s.session` where an `Arc<RepositorySession>` is expected).
    pub session: Arc<RepositorySession>,
    /// The registry that opened it (disposed with the session).
    pub registry: Arc<RepositoryRegistry>,
    /// The fake clock of the registry, lock and refresh.
    pub clock: FakeClock,
    /// The fake file watcher.
    pub watcher: Arc<FakeFileWatcher>,
    /// The document store.
    pub store: Arc<InMemoryDocumentStore>,
    /// Events and engine calls.
    pub recorded: Recorded,
    /// The observable state when the session was opened.
    pub state_before: ObservableState,
    /// The process spawner for engines built on the session.
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    /// The file system of the refresh fingerprint.
    pub fs: Arc<dyn FileSystemPort>,
    /// The logs (see the module docs).
    pub logger: RecordingLogger,
    /// The metrics of the registry and lock.
    pub metrics: Arc<FakeMetrics>,
    /// The in-memory read side, when the session is served from memory.
    pub read_model: Option<Arc<InMemoryReadModel>>,
    /// The repository the session was opened on, when one was given.
    pub repo: Option<Arc<dyn SessionRepo>>,
    memory_fs: Option<Arc<InMemoryFileSystem>>,
    state: StateFn,
    commands_factory: Mutex<Option<CommandRunnerFactory>>,
    runner: OnceLock<Arc<dyn CommandRunner>>,
    on_dispose: Mutex<Option<DisposeHook>>,
    disposed: async_lock::OnceCell<()>,
    change_counter: AtomicUsize,
    subscriptions: Mutex<Vec<Release>>,
}

impl std::fmt::Debug for TestSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestSession")
            .field("id", &self.session.id)
            .field("info", &self.session.info)
            .finish_non_exhaustive()
    }
}

impl std::ops::Deref for TestSession {
    type Target = RepositorySession;

    fn deref(&self) -> &RepositorySession {
        &self.session
    }
}

impl TestSession {
    /// The current observable state (the real repository, or derived from the in-memory
    /// scenario; TS `state()`).
    ///
    /// # Panics
    ///
    /// When the state cannot be read (TS rejects).
    #[allow(
        clippy::panic,
        reason = "a test helper fails the test as the TS promise rejects"
    )]
    pub fn state(&self) -> ObservableState {
        (self.state)()
            .unwrap_or_else(|e| panic!("TestSession::state: {} {}", e.code(), e.message().fallback))
    }

    /// The fixture repository, when the session was opened on one.
    pub fn fixture(&self) -> Option<&Repo> {
        self.repo.as_deref().and_then(SessionRepo::fixture)
    }

    /// The command runner (TS `commands`): built once, on first use, from the finished session
    /// by [`TestSessionOptions::commands`]; [`no_command_runner`] without one. The factory must
    /// not call `commands()` itself.
    pub fn commands(&self) -> Arc<dyn CommandRunner> {
        Arc::clone(self.runner.get_or_init(|| {
            let factory = lock(&self.commands_factory).take();
            factory.map_or_else(no_command_runner, |f| f(self))
        }))
    }

    /// Runs `spec` on the bound runner (TS scenario helper `run`).
    ///
    /// # Errors
    ///
    /// The runner's error (`Unsupported` without a pipeline).
    pub async fn run(&self, spec: &CommandSpec) -> Result<CommandResult> {
        self.commands().run(spec, &CallOptions::default()).await
    }

    /// Undoes on the bound runner (TS scenario helper `undo`).
    ///
    /// # Errors
    ///
    /// The runner's error (`Unsupported` without a pipeline).
    pub async fn undo(&self) -> Result<CommandResult> {
        self.commands().undo(&CallOptions::default()).await
    }

    /// Redoes on the bound runner (TS scenario helper `redo`).
    ///
    /// # Errors
    ///
    /// The runner's error (`Unsupported` without a pipeline).
    pub async fn redo(&self) -> Result<CommandResult> {
        self.commands().redo(&CallOptions::default()).await
    }

    /// Reports `paths` as changed on disk (absolute, or relative to the worktree; paths inside
    /// the git dir go to the git-dir watch, others to the worktree watch), lets the debounce
    /// elapse on the fake clock and waits for the refresh to settle, driving the registry's
    /// background tasks meanwhile (TS `emitChange`).
    pub async fn emit_change<P: AsRef<str>>(&self, paths: &[P]) {
        let info = &self.session.info;
        let root = info.worktree.as_ref().unwrap_or(&info.git_dir).as_str();
        let mut git_paths = Vec::new();
        let mut tree_paths = Vec::new();
        for raw in paths {
            let p = absolute(root, raw.as_ref());
            if is_inside(info.git_dir.as_str(), &p) || is_inside(info.common_dir.as_str(), &p) {
                git_paths.push(p);
            } else {
                tree_paths.push(p);
            }
        }
        if !git_paths.is_empty() {
            // The refresh scheduler drops a git-dir change whose files look unchanged (an echo
            // of our own write), so an in-memory git dir really changes the files it reports.
            if let Some(fs) = &self.memory_fs {
                let n = self.change_counter.fetch_add(1, Ordering::SeqCst) + 1;
                fs.seed(
                    git_paths
                        .iter()
                        .map(|p| (p.clone(), format!("changed {n}\n"))),
                );
            }
            self.watcher.emit_git_dir(&git_paths, false);
        }
        if !tree_paths.is_empty() {
            self.watcher.emit_worktree(&tree_paths, false);
        }
        let real = self.memory_fs.is_none();
        let tasks = self.registry.tasks().clone();
        tasks
            .drive_until(async {
                self.clock.advance_and_settle(MAX_WAIT).await;
                for _ in 0..2 {
                    self.clock.advance_and_settle(Duration::ZERO).await;
                    for _ in 0..20 {
                        yield_now().await;
                    }
                }
                if real {
                    self.settle_real_refresh().await;
                }
            })
            .await;
    }

    /// Lets the worktree watch that `open` started in the background come up, and the one
    /// worktree refresh it asks for once up settle, so tests start from a quiet, fully watched
    /// session. What that start leaves behind is undone, so a session starts as it did when the
    /// open waited for the watch: the engine calls made meanwhile (listing the ignored
    /// directories, the refresh's status reload) are dropped from the recording, and the status
    /// it cached is dropped (status reads reach the engine).
    async fn settle_worktree_watch(
        registry: &RepositoryRegistry,
        session: &RepositorySession,
        watcher: &FakeFileWatcher,
        clock: &FakeClock,
        recorder: &Recorder,
        real: bool,
    ) {
        let recorded = recorder.len();
        let watched = || {
            watcher
                .watches()
                .iter()
                .any(|w| w.kind == WatchKind::Worktree && w.active)
        };
        if session.info.worktree.is_none() || session.visibility() == SessionVisibility::Background
        {
            return;
        }
        let tasks = registry.tasks().clone();
        tasks
            .drive_until(async {
                let mut waited = Duration::ZERO;
                while !watched() && waited < REAL_SETTLE_MAX {
                    for _ in 0..20 {
                        yield_now().await;
                    }
                    if real {
                        real_sleep(REAL_SETTLE_POLL).await;
                        waited += REAL_SETTLE_POLL;
                    } else {
                        waited += REAL_SETTLE_POLL;
                    }
                }
                clock.advance_and_settle(MAX_WAIT).await;
                for _ in 0..2 {
                    clock.advance_and_settle(Duration::ZERO).await;
                    for _ in 0..20 {
                        yield_now().await;
                    }
                }
                if real {
                    let mut last = (recorder.len(), session.refresh.stats());
                    let mut quiet = 0;
                    let mut waited = Duration::ZERO;
                    let quiet_polls = REAL_SETTLE_QUIET.as_millis() / REAL_SETTLE_POLL.as_millis();
                    while waited < REAL_SETTLE_MAX && quiet < quiet_polls {
                        real_sleep(REAL_SETTLE_POLL).await;
                        clock.advance_and_settle(Duration::ZERO).await;
                        let now = (recorder.len(), session.refresh.stats());
                        quiet = if now == last { quiet + 1 } else { 0 };
                        last = now;
                        waited += REAL_SETTLE_POLL;
                    }
                }
            })
            .await;
        session.caches.invalidate(&[ChangeArea::Worktree]);
        recorder.truncate(recorded);
    }

    /// Real file system I/O completes in real time: waits until the refresh (events, engine
    /// calls, scheduler state) shows no activity for the quiet time.
    async fn settle_real_refresh(&self) {
        let activity = || {
            format!(
                "{}/{}/{:?}",
                self.recorded.events.len(),
                self.recorded.recorder.len(),
                self.session.refresh.stats()
            )
        };
        let quiet_polls = REAL_SETTLE_QUIET.as_millis() / REAL_SETTLE_POLL.as_millis();
        let mut last = activity();
        let mut quiet = 0;
        let mut waited = Duration::ZERO;
        while waited < REAL_SETTLE_MAX && quiet < quiet_polls {
            real_sleep(REAL_SETTLE_POLL).await;
            self.clock.advance_and_settle(Duration::ZERO).await;
            let now = activity();
            quiet = if now == last { quiet + 1 } else { 0 };
            last = now;
            waited += REAL_SETTLE_POLL;
        }
    }

    /// Disposes the session, then the registry, then runs `on_dispose`. Idempotent; concurrent
    /// calls wait for the same disposal.
    ///
    /// # Panics
    ///
    /// When `on_dispose` fails (TS rejects).
    #[allow(
        clippy::panic,
        reason = "a test helper fails the test as the TS promise rejects"
    )]
    pub async fn dispose(&self) {
        self.disposed
            .get_or_init(|| async {
                self.session.dispose().await;
                self.registry.dispose().await;
                lock(&self.subscriptions).clear();
                let hook = lock(&self.on_dispose).take();
                if let Some(hook) = hook
                    && let Err(e) = hook()
                {
                    panic!(
                        "TestSession::dispose: cleanup failed: {} {}",
                        e.code(),
                        e.message().fallback
                    );
                }
            })
            .await;
    }
}

/// Resolves after `delay` of real time.
async fn real_sleep(delay: Duration) {
    let (resolve, wait) = deferred::<()>();
    let _timer = TimerSource::set_timeout(
        &real_clock(),
        delay,
        Box::new(move || {
            resolve.resolve(());
        }),
    );
    let _ = wait.await;
}

fn has_drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

fn absolute(root: &str, path: &str) -> String {
    if path.starts_with('/') || has_drive(path) {
        return path.to_owned();
    }
    if root.contains('\\') && !root.contains('/') {
        return format!("{root}\\{}", path.replace('/', "\\"));
    }
    // A POSIX root (the in-memory sessions' `/repo`) keeps `/`, also on a Windows host.
    if root.starts_with('/') && !root.contains('\\') {
        return format!("{}/{path}", root.trim_end_matches('/'));
    }
    Path::new(root).join(path).to_string_lossy().into_owned()
}

fn is_inside(dir: &str, path: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_owned();
    let d = norm(dir);
    let p = norm(path);
    p == d || p.starts_with(&format!("{d}/"))
}

fn setup_error(code: ErrorCode, what: &str, e: &AppError) -> AppError {
    AppError::new(
        code,
        Message::new(
            "testing.session.setup",
            format!(
                "createTestSession: {what}: {} {}",
                e.code(),
                e.message().fallback
            ),
        ),
    )
}

fn need_repo(option: &str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "testing.session.needsRepo",
            format!("createTestSession: `{option}` needs `repo` to find the repository"),
        ),
    )
}

/// The engine of a model: its read ports, no write port, nothing to dispose.
fn engine_of(model: &InMemoryReadModel) -> GitEngine {
    GitEngine::new(model.engine(), Arc::new(NoopDisposer))
}

/// `engine` with the write members of `write` installed over it.
fn merge_write(mut engine: GitEngine, write: Option<&PartialEngine>) -> GitEngine {
    let Some(w) = write else {
        return engine;
    };
    macro_rules! over {
        ($($field:ident),*) => {
            $( if let Some(port) = &w.$field { engine.$field = Some(Arc::clone(port)); } )*
        };
    }
    over!(
        working_tree,
        commit,
        branch,
        tag,
        stash,
        reset,
        revert,
        ref_update,
        worktree,
        submodule,
        hooks,
        maintenance
    );
    engine
}

type Record = Arc<dyn Fn(GitEngine) -> GitEngine + Send + Sync>;

/// A factory answering with one repository and engine (recorded at every `create`).
struct FixedFactory {
    info: RepositoryInfo,
    engine: GitEngine,
    record: Record,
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
        Box::pin(std::future::ready(Ok((self.record)(self.engine.clone()))))
    }
}

/// A factory forwarding to another, recording the engines it creates.
struct RecordingFactory {
    inner: Arc<dyn EngineFactory>,
    record: Record,
}

impl EngineFactory for RecordingFactory {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.inner.discover(path, opts)
    }

    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        Box::pin(async move {
            let engine = self.inner.create(repo, opts).await?;
            Ok((self.record)(engine))
        })
    }
}

/// The engine, its repository and how to observe its state, as resolved from the options.
struct Resolved {
    factory: Arc<dyn EngineFactory>,
    info: RepositoryInfo,
    model: Option<Arc<InMemoryReadModel>>,
    state: StateFn,
    /// A real engine without an in-memory model: the refresh fingerprint reads the real files.
    real: bool,
}

fn repo_state(repo: &Arc<dyn SessionRepo>) -> StateFn {
    let repo = Arc::clone(repo);
    Arc::new(move || repo.state())
}

fn model_state(model: &Arc<InMemoryReadModel>) -> StateFn {
    let model = Arc::clone(model);
    Arc::new(move || Ok(observable_state_of_scenario(&model.data())))
}

/// The default data: one commit at `/repo`.
fn default_data() -> ScenarioData {
    ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some("/repo".to_owned()),
        ..ScenarioBuilderOptions::default()
    })
    .commit("a", files(&[("a.txt", "a\n")]))
    .build()
}

async fn resolve_engine(opts: &mut TestSessionOptions, record: Record) -> Result<Resolved> {
    let given = opts.read_model.take().map(|source| match source {
        ReadModelSource::Model(model) => model,
        ReadModelSource::Data(data) => Arc::new(InMemoryReadModel::new(&data)),
    });
    if let Some(inner) = opts.engine_factory.take() {
        let Some(repo) = opts.repo.clone() else {
            return Err(need_repo("engineFactory"));
        };
        let info = inner
            .discover(repo.path(), &CallOptions::default())
            .await
            .map_err(|e| setup_error(e.code(), "discover", &e))?;
        let real = given.is_none();
        return Ok(Resolved {
            factory: Arc::new(RecordingFactory { inner, record }),
            info,
            model: given,
            state: repo_state(&repo),
            real,
        });
    }
    if let Some(engine) = opts.engine.take() {
        let Some(repo) = opts.repo.clone() else {
            return Err(need_repo("engine"));
        };
        let info = engine
            .discovery
            .discover(repo.path(), &CallOptions::default())
            .await
            .map_err(|e| setup_error(e.code(), "discover", &e))?;
        let real = given.is_none();
        return Ok(Resolved {
            factory: Arc::new(FixedFactory {
                info: info.clone(),
                engine,
                record,
            }),
            info,
            model: given,
            state: repo_state(&repo),
            real,
        });
    }
    let model = match given {
        Some(model) => model,
        None => match opts.repo.as_ref() {
            None => Arc::new(InMemoryReadModel::new(&default_data())),
            Some(repo) => {
                let Some(fixture) = repo.fixture() else {
                    return Err(AppError::new(
                        ErrorCode::InvalidArgument,
                        Message::new(
                            "testing.session.needsFixture",
                            "createTestSession: a `repo` without a model or engine must be a \
                             fixture repository",
                        ),
                    ));
                };
                Arc::new(
                    read_model_of_repo(fixture)
                        .map_err(|e| setup_error(e.code(), "read model", &e))?,
                )
            }
        },
    };
    let info = model.data().repo;
    Ok(Resolved {
        factory: Arc::new(FixedFactory {
            info: info.clone(),
            engine: engine_of(&model),
            record,
        }),
        info,
        state: model_state(&model),
        model: Some(model),
        real: false,
    })
}

/// Builds a session over fakes or a real engine (TS `createTestSession`).
///
/// - Data: `read_model`, else `repo`'s snapshot (with the file contents of its commits), else a
///   one-commit scenario at `/repo`.
/// - The session comes from a real `RepositoryRegistry` (so lock, caches, generations and
///   refresh are the production ones) running on the fake clock, fake watcher and a fake or
///   real file system.
/// - `recorded.events` holds `repo.*`/`refresh.failed` events and the lock's
///   `lock.writeStart`/`lock.writeEnd`; `recorded.calls()` every engine port call, in one shared
///   order.
///
/// # Errors
///
/// Setup defects: `InvalidArgument` when `engine` or `engine_factory` comes without `repo`;
/// the engine's error (`NotARepository`, ...) when discovery fails; the open's error; the
/// repository's error when the initial state cannot be read (the registry is disposed first).
pub async fn create_test_session(mut opts: TestSessionOptions) -> Result<TestSession> {
    let clock = opts.clock.take().unwrap_or_default();
    let watcher = opts.watcher.take().unwrap_or_default();
    let store = opts.store.take().unwrap_or_default();
    let spawner: Arc<dyn ProcessSpawnerPort> = opts
        .spawner
        .take()
        .unwrap_or_else(|| Arc::new(FakeProcessSpawner::with_clock(Arc::new(clock.clone()))));
    let next = Sequence::new();
    let recorder = Arc::new(Recorder::with_sequence(next.clone()));
    let events = RecordedEvents::new(next);
    let logger = RecordingLogger::new();
    let metrics = Arc::new(FakeMetrics::new());

    let write = opts.write.take();
    let rec = Arc::clone(&recorder);
    let record: Record =
        Arc::new(move |engine| record_engine(merge_write(engine, write.as_ref()), &rec));
    let Resolved {
        factory,
        info,
        model,
        state,
        real,
    } = resolve_engine(&mut opts, record).await?;

    let mut memory_fs = None;
    let fs: Arc<dyn FileSystemPort> = match opts.fs.take() {
        Some(fs) => fs,
        None if real => node_file_system(),
        None => {
            let mem = Arc::new(InMemoryFileSystem::with_options(
                InMemoryFileSystemOptions {
                    windows: has_drive(info.git_dir.as_str()),
                    clock: Some(Arc::new(clock.clone())),
                },
            ));
            seed_git_dir(&mem, &info);
            memory_fs = Some(Arc::clone(&mem));
            mem
        }
    };

    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_secs(60),
        },
        Arc::new(clock.clone()),
    ));
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: factory,
        watcher: Arc::clone(&watcher) as Arc<_>,
        fs: Arc::clone(&fs),
        clock: Arc::new(clock.clone()),
        metrics: Arc::clone(&metrics) as Arc<_>,
        governor,
        refresh: RefreshSchedulerOptions {
            min_wait: MIN_WAIT,
            max_wait: MAX_WAIT,
            idle_refresh_index: Some(Duration::ZERO),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let root = info.worktree.as_ref().unwrap_or(&info.git_dir).as_str();
    let session = match registry
        .open(
            Path::new(root),
            OpenOptions::default(),
            &CallOptions::default(),
        )
        .await
    {
        Ok(session) => session,
        Err(e) => {
            registry.dispose().await;
            return Err(setup_error(e.code(), "open", &e));
        }
    };

    TestSession::settle_worktree_watch(&registry, &session, &watcher, &clock, &recorder, real)
        .await;

    let state_before = match state() {
        Ok(s) => s,
        Err(e) => {
            registry.dispose().await;
            return Err(setup_error(e.code(), "state", &e));
        }
    };

    let sink = events.clone();
    let repo_events = subscribe_all(
        &session.events,
        &REPO_EVENTS,
        RepoEvent::name,
        move |t, e| {
            sink.record(t, SessionEvent::Repo(e.clone()));
        },
    );
    let sink = events.clone();
    let lock_events = session.lock.events.on(move |e: &RepoLockEvent| {
        let event = SessionEvent::Lock(e.clone());
        sink.record(event.name(), event);
    });

    Ok(TestSession {
        session,
        registry,
        clock,
        watcher,
        store,
        recorded: Recorded { events, recorder },
        state_before,
        spawner,
        fs,
        logger,
        metrics,
        read_model: model,
        repo: opts.repo.take(),
        memory_fs,
        state,
        commands_factory: Mutex::new(opts.commands.take()),
        runner: OnceLock::new(),
        on_dispose: Mutex::new(opts.on_dispose.take()),
        disposed: async_lock::OnceCell::new(),
        change_counter: AtomicUsize::new(0),
        subscriptions: Mutex::new(vec![repo_events, lock_events]),
    })
}

/// Seeds a minimal git dir layout (the refresh scheduler fingerprints it).
fn seed_git_dir(fs: &InMemoryFileSystem, info: &RepositoryInfo) {
    let at = |rel: &str| absolute(info.git_dir.as_str(), rel);
    fs.seed([
        (at("HEAD"), "ref: refs/heads/main\n".to_owned()),
        (at("index"), "DIRC-index-v1".to_owned()),
        (at("refs/heads/main"), format!("{}\n", "a".repeat(40))),
        (at("config"), "[core]\n".to_owned()),
    ]);
}
