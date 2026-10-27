//! [`create_core`]: the composition root (Facade) that wires the headless core (port of
//! `core.ts`): locator, scheduler and executor, read and write engines (one composite per
//! repository), registry and governor, query services and app state, the command pipeline
//! (local handlers, signing, undo journal), the Round 2 features (remote, rewrite, hosting,
//! productivity and maintenance; see [`crate::features`]) and an `ApiServer` with its method
//! groups plus an in-process `ApiClient`.
//!
//! The executor belongs to the embedder (rust-coding-standards.md §14.8): `create_core` takes
//! one [`Spawner`], wraps it so every task runs with the core's logging dispatcher, and passes
//! it to the server, the client, the remote engine, the askpass bridge and every long-running
//! `run(cancel)` loop of the application layer (each with a child of the core's cancellation
//! token, cancelled by [`Core::dispose`]).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_lite::FutureExt as _;
use gitaverse_adapter_git_bundled::{BundledGitOptions, BundledGitStrategy, LocateOptions};
use gitaverse_adapter_gpg::{GpgCli, GpgCliOptions};
use gitaverse_adapter_os::{
    ConsoleLogSink, JsonFileDocumentStore, OsEnv, OsFileSystem, OsFileWatcher, OsHttpClient,
    OsHttpClientOptions, OsProcessSpawner, RingBufferSink, Stderr, SystemClock,
};
use gitaverse_api::{
    ApiClient, ApiClientOptions, ApiServer, ApiServerDeps, AppStateDeps, DoctorFn,
    InProcessTransport, LogEventSink, MethodGroup, ReadDefaults, ReadDeps, ReadServices, Spawner,
    app_state_methods, read_methods,
};
use gitaverse_api_local::{LocalDeps, LocalJournal, LocalSessions, local_methods};
use gitaverse_application::{
    AppStateService, AvatarProvider, AvatarService, BlobService, CommandExecutor,
    CommandExecutorDeps, CommandRegistry, CommitDetailsService, CommitDetailsServiceDeps,
    CommitGraphMaintenance, CommitGraphService, CommitGraphServiceDeps, CommitSearchService,
    DiagnosticSession, DiagnosticsCheck, DiagnosticsDeps, DiagnosticsService, DiffService,
    DomainGraphLayout, EngineFactory, FileHistoryService, GravatarOptions, GravatarProvider,
    LocalHandlerDeps, LocalInitDeps, LocalServices, LocalServicesDeps, QueryServiceDeps,
    RefsService, RepositoryRegistry, RepositoryRegistryDeps, ResourceGovernor,
    ResourceGovernorOptions, SigningService, SigningServiceDeps, SnapshotStore,
    SnapshotStoreOptions, StatusService, UndoBackupStrategy, UndoJournal, create_local_services,
    local_handlers, signing_handlers,
};
use gitaverse_domain::RepositoryInfo;
use gitaverse_git_engine::read::{CapabilitiesOverride, GitCliReadEngine, ObjectPool, PoolFactory};
use gitaverse_git_engine::{
    GitCliReadEngineDeps, GitCliWriteEngineDeps, PoolRegistry, create_git_cli_read_engine,
    create_git_cli_write_engine,
};
use gitaverse_git_exec::{
    CatFileBatchPool, CatFileBatchPoolOptions, EnvPolicy, GitExecutor, GitExecutorDeps,
    GitInstallation, GitLocator, GitLocatorDeps, GitRunner, LoggingGitExecutor, ObjectContent,
    ObjectInfo, ObjectReadOptions, ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
    TimingGitExecutor,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, LogLevel, LogOptions, LogSink,
    Message, Metrics, NoopMetrics, RedactingSubscriber, Result, TimerSource, deferred, redact,
};
use gitaverse_ports::{
    ClockPort, DocumentStorePort, EngineDisposer, EnvPort, FileSystemPort, FileWatcherPort,
    GitEngine, HttpClientPort, ProcessSpawnerPort,
};
use serde_json::{Map, Value, json};
use tracing::Dispatch;
use tracing::instrument::WithSubscriber as _;

use crate::config::{
    APP_NAME, ConfigInput, CoreConfig, CoreLimits, CoreLimitsInput, LogThreshold,
    resolve_core_config,
};
use crate::doctor::{DoctorInputs, doctor_checks, platform_name};
use crate::features::{
    CoreFeatures, DisposePools, FeatureCleanups, FeatureDeps, FeatureOptions, FeatureOverrides,
    create_features, panic_text, spawn_loop,
};
use crate::logging::{CoreSink, with_dispatch};
use crate::maintenance_methods::{MaintenanceMethodsDeps, maintenance_methods};

/// Name and version reported by `app.version` (TS `coreVersion`).
pub const CORE_VERSION: &str = "0.1.0";

/// Steps of [`Core::dispose`], in order (logged as `core.dispose.step`; TS `disposeSteps`).
pub const DISPOSE_STEPS: [&str; 6] = [
    "server",
    "registry",
    "pools",
    "scheduler",
    "services",
    "sinks",
];

const LOG_RING_CAPACITY: NonZeroUsize = match NonZeroUsize::new(500) {
    Some(n) => n,
    None => NonZeroUsize::MIN,
};
const DRAIN_POLL: Duration = Duration::from_millis(10);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The query services the read group uses (TS `QueryServices`, the API's `ReadServices`).
#[derive(Clone)]
pub struct QueryServices {
    /// The commit graph.
    pub graph: Arc<CommitGraphService>,
    /// Refs.
    pub refs: Arc<RefsService>,
    /// Status.
    pub status: Arc<StatusService>,
    /// Diffs.
    pub diff: Arc<DiffService>,
    /// Commit details.
    pub details: Arc<CommitDetailsService>,
    /// Commit search.
    pub search: Arc<CommitSearchService>,
    /// File history.
    pub history: Arc<FileHistoryService>,
    /// Blobs.
    pub blob: Arc<BlobService>,
}

impl std::fmt::Debug for QueryServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryServices").finish_non_exhaustive()
    }
}

impl QueryServices {
    fn to_read(&self) -> ReadServices {
        ReadServices {
            graph: Some(Arc::clone(&self.graph)),
            refs: Some(Arc::clone(&self.refs)),
            status: Some(Arc::clone(&self.status)),
            diff: Some(Arc::clone(&self.diff)),
            details: Some(Arc::clone(&self.details)),
            search: Some(Arc::clone(&self.search)),
            history: Some(Arc::clone(&self.history)),
            blob: Some(Arc::clone(&self.blob)),
        }
    }
}

/// The command pipeline and the services over it, served by the `api-local` group (TS
/// `CoreCommands`).
#[derive(Clone)]
pub struct CoreCommands {
    /// The executor (lock, snapshot, journal, refresh).
    pub executor: Arc<CommandExecutor>,
    /// The one command registry (local, signing and Round 2 handlers).
    pub registry: Arc<CommandRegistry>,
    /// The undo journal.
    pub journal: Arc<UndoJournal>,
    /// The local facades.
    pub services: LocalServices,
    /// Signing.
    pub signing: Arc<SigningService>,
}

impl std::fmt::Debug for CoreCommands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreCommands").finish_non_exhaustive()
    }
}

/// Everything the method groups of later waves need; extra groups receive it (TS
/// `CoreDeps`).
#[derive(Clone)]
pub struct CoreDeps {
    /// The located git.
    pub installation: GitInstallation,
    /// The git executor (TS `executor`).
    pub executor: GitExecutor,
    /// The decorated executor (timing, logging) the engines use. Rust addition.
    pub runner: Arc<dyn GitRunner>,
    /// The process budget.
    pub scheduler: ProcessScheduler,
    /// The repository registry.
    pub registry: Arc<RepositoryRegistry>,
    /// Byte budgets and `cat-file` tokens.
    pub governor: Arc<ResourceGovernor>,
    /// The query services.
    pub queries: QueryServices,
    /// App state.
    pub app_state: Arc<AppStateService>,
    /// The document store.
    pub store: Arc<dyn DocumentStorePort>,
    /// The clock.
    pub clock: Arc<dyn ClockPort>,
    /// The core's logging dispatcher (TS `logger`): run code under it with
    /// `tracing::dispatcher::with_default` or [`Core::in_scope`].
    pub dispatch: Dispatch,
    /// Metrics.
    pub metrics: Arc<dyn Metrics>,
    /// The command pipeline.
    pub commands: CoreCommands,
    /// The Round 2 services.
    pub features: CoreFeatures,
    /// The embedder's spawner wrapped with the core's dispatcher. Rust addition.
    pub spawn: Spawner,
    /// Cancelled by [`Core::dispose`]; long-running loops take a child. Rust addition.
    pub cancel: CancellationToken,
}

impl std::fmt::Debug for CoreDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreDeps")
            .field("executable", &self.installation.executable)
            .finish_non_exhaustive()
    }
}

/// Replacements for the OS ports: test seams that production hosts leave out. Anything given is
/// used as is and is not disposed by the core (TS `CorePortOverrides`, which extends
/// `FeatureOverrides`).
#[derive(Clone, Default)]
pub struct CorePortOverrides {
    /// Files.
    pub fs: Option<Arc<dyn FileSystemPort>>,
    /// Processes.
    pub spawner: Option<Arc<dyn ProcessSpawnerPort>>,
    /// File watching.
    pub watcher: Option<Arc<dyn FileWatcherPort>>,
    /// Time.
    pub clock: Option<Arc<dyn ClockPort>>,
    /// Documents.
    pub store: Option<Arc<dyn DocumentStorePort>>,
    /// Metrics.
    pub metrics: Option<Arc<dyn Metrics>>,
    /// HTTP.
    pub http: Option<Arc<dyn HttpClientPort>>,
    /// The Round 2 seams (credential store, pty, randomness, askpass).
    pub features: FeatureOverrides,
}

impl std::fmt::Debug for CorePortOverrides {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CorePortOverrides")
            .field("fs", &self.fs.is_some())
            .field("spawner", &self.spawner.is_some())
            .field("watcher", &self.watcher.is_some())
            .field("clock", &self.clock.is_some())
            .field("store", &self.store.is_some())
            .field("metrics", &self.metrics.is_some())
            .field("http", &self.http.is_some())
            .field("features", &self.features)
            .finish()
    }
}

/// Builds a method group added after the built-in ones (TS `(deps: CoreDeps) => MethodGroup`).
/// An `Err` makes `create_core` fail with `Internal` (TS: the factory threw).
pub type GroupFactory = Box<dyn FnOnce(&Arc<CoreDeps>) -> Result<MethodGroup> + Send>;

/// Options of [`create_core`] (TS `CoreOptions`), built with [`CoreOptions::new`].
pub struct CoreOptions {
    /// The embedder's executor (required; rust-coding-standards.md §14.8).
    pub spawn: Spawner,
    /// Preferred git executable (an explicit choice never falls back to another git).
    pub git_path: Option<String>,
    /// Per-user data directory (default: the environment's, `~/.config/gitaverse`, ...).
    pub app_data_dir: Option<PathBuf>,
    /// Default: `GITAVERSE_LOG`, else `warn`.
    pub log_level: Option<LogThreshold>,
    /// Diagnostics opt-in: inherited `GIT_TRACE*` variables reach git, with
    /// `GIT_TRACE_REDACT=1` pinned (ADR-0002 amendment 2026-10-21). Default false.
    pub inherit_git_trace: bool,
    /// Log destinations (default: the console on stderr). Flushed by `dispose()`.
    pub sinks: Option<Vec<Arc<dyn CoreSink>>>,
    /// Method groups added after the built-in ones, in order.
    pub groups: Vec<GroupFactory>,
    /// Limit overrides.
    pub limits: CoreLimitsInput,
    /// Default: the process environment (`OsEnv` for `gitaverse`).
    pub env: Option<Arc<dyn EnvPort>>,
    /// Replacements for the OS ports.
    pub overrides: CorePortOverrides,
    /// Hosting providers, OAuth clients, terminal shell, network timeouts.
    pub features: FeatureOptions,
    /// The bundled git (F-155), tried before the system git when `git_path` is not given. Its
    /// root defaults to `GITAVERSE_BUNDLED_GIT`; without a root, or with a missing or unusable
    /// bundle, the system git is used.
    pub bundled_git: Option<BundledGitOptions>,
    /// The askpass helper program (default: `gitaverse-askpass` next to the current
    /// executable). Rust addition (TS ran its helper script with Node).
    pub askpass_helper: Option<PathBuf>,
    /// Arguments placed before the prompt when `askpass_helper` runs: empty for a dedicated
    /// helper binary, [`askpass_helper_args`](crate::askpass_helper_args) for a host
    /// executable that runs [`run_askpass_helper_mode`](crate::run_askpass_helper_mode).
    pub askpass_helper_args: Vec<String>,
}

impl CoreOptions {
    /// Options with every default, running the core's tasks on `spawn`.
    pub fn new(spawn: Spawner) -> Self {
        Self {
            spawn,
            git_path: None,
            app_data_dir: None,
            log_level: None,
            inherit_git_trace: false,
            sinks: None,
            groups: Vec::new(),
            limits: CoreLimitsInput::default(),
            env: None,
            overrides: CorePortOverrides::default(),
            features: FeatureOptions::default(),
            bundled_git: None,
            askpass_helper: None,
            askpass_helper_args: Vec::new(),
        }
    }
}

impl std::fmt::Debug for CoreOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreOptions")
            .field("git_path", &self.git_path)
            .field("app_data_dir", &self.app_data_dir)
            .field("log_level", &self.log_level)
            .field("inherit_git_trace", &self.inherit_git_trace)
            .field("sinks", &self.sinks.as_ref().map(Vec::len))
            .field("groups", &self.groups.len())
            .field("limits", &self.limits)
            .field("overrides", &self.overrides)
            .field("features", &self.features)
            .field("bundled_git", &self.bundled_git)
            .field("askpass_helper", &self.askpass_helper)
            .field("askpass_helper_args", &self.askpass_helper_args)
            .finish_non_exhaustive()
    }
}

/// `Internal` `error.host.startup` (TS `internal(e)`): a component failed to start.
fn startup_error(cause: &str) -> AppError {
    AppError::new(
        ErrorCode::Internal,
        Message::new("error.host.startup", "The core could not start."),
    )
    .with_detail("error", redact(cause).into_owned())
    .with_cause_message(cause)
}

/// The text of an error for `error.host.startup` details: code, key, fallback, parameters and
/// causes.
fn describe(e: &AppError) -> String {
    let m = e.message();
    let mut text = format!("{} {}: {}", e.code().as_str(), m.key, m.fallback);
    for (name, value) in &m.params {
        let _ = write!(text, " {name}={value:?}");
    }
    if let Some(cause) = e.cause() {
        for c in cause.chain() {
            text.push_str(" <- ");
            text.push_str(&c.message);
        }
    }
    text
}

/// A pool that only reports why the real one could not be built (never expected: the limits
/// are validated before).
struct BrokenPool(AppError);

impl ObjectPool for BrokenPool {
    fn info<'a>(
        &'a self,
        _spec: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectInfo>> {
        Box::pin(std::future::ready(Err(self.0.clone())))
    }

    fn read<'a>(
        &'a self,
        _spec: &'a str,
        _read: ObjectReadOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectContent>> {
        Box::pin(std::future::ready(Err(self.0.clone())))
    }

    fn dispose(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The `cat-file` pools of the read and rewrite engines, sized by the limits.
fn pool_factory(
    runner: &Arc<dyn GitRunner>,
    installation: &GitInstallation,
    limits: &CoreLimits,
    clock: &Arc<dyn ClockPort>,
) -> PoolFactory {
    let runner = Arc::clone(runner);
    let installation = installation.clone();
    let clock = Arc::clone(clock);
    let limits = *limits;
    Arc::new(move |repo: &RepositoryInfo| -> Arc<dyn ObjectPool> {
        let options = CatFileBatchPoolOptions {
            max: limits.cat_file_per_repo,
            idle: limits.cat_file_idle,
            inline_max_bytes: limits.cat_file_inline_max_bytes,
            installation: installation.clone(),
            clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
            max_body_bytes: None,
        };
        match CatFileBatchPool::new(Arc::clone(&runner), repo, options) {
            Ok(pool) => Arc::new(pool),
            Err(e) => Arc::new(BrokenPool(e)),
        }
    })
}

/// The read engines of the open repositories (by engine id) and of each repository id.
#[derive(Default)]
struct Engines {
    sessions: HashMap<u64, GitCliReadEngine>,
    by_repo: HashMap<String, (u64, GitCliReadEngine)>,
}

/// One read engine per repository (so closing a session stops only its `cat-file` pools)
/// composed with a write engine; a shared read engine serves discovery.
struct HostEngineFactory {
    installation: GitInstallation,
    runner: Arc<dyn GitRunner>,
    fs: Arc<dyn FileSystemPort>,
    clock: Arc<dyn ClockPort>,
    pool: PoolFactory,
    shared: GitCliReadEngine,
    engines: Arc<Mutex<Engines>>,
    next: AtomicU64,
}

impl HostEngineFactory {
    fn read_engine(&self) -> GitCliReadEngine {
        create_git_cli_read_engine(GitCliReadEngineDeps {
            installation: self.installation.clone(),
            executor: Arc::clone(&self.runner),
            pool: Arc::clone(&self.pool),
            fs: Arc::clone(&self.fs),
            clock: Arc::clone(&self.clock),
            capabilities_override: CapabilitiesOverride::default(),
            graph_batch_size: None,
        })
    }
}

/// The pools of a repository are its read engine's: stopping them before `gc` or
/// `commit-graph write` lets Windows delete pack files; they restart lazily.
struct ReadPools(GitCliReadEngine);

impl PoolRegistry for ReadPools {
    fn dispose_for<'a>(&'a self, _repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.0.dispose().await;
            Ok(())
        })
    }
}

/// Forgets the session's read engine, then disposes it.
struct SessionDisposer {
    id: u64,
    repo: String,
    read: GitCliReadEngine,
    engines: Arc<Mutex<Engines>>,
}

impl EngineDisposer for SessionDisposer {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        {
            let mut engines = lock(&self.engines);
            engines.sessions.remove(&self.id);
            if engines
                .by_repo
                .get(&self.repo)
                .is_some_and(|(id, _)| *id == self.id)
            {
                engines.by_repo.remove(&self.repo);
            }
        }
        Box::pin(async move { self.read.dispose().await })
    }
}

impl EngineFactory for HostEngineFactory {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(async move { self.shared.discovery.discover(path, opts).await })
    }

    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        let read = self.read_engine();
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let repo_id = repo.id.as_str().to_owned();
        {
            let mut engines = lock(&self.engines);
            engines.sessions.insert(id, read.clone());
            engines.by_repo.insert(repo_id.clone(), (id, read.clone()));
        }
        let write = create_git_cli_write_engine(GitCliWriteEngineDeps {
            installation: self.installation.clone(),
            executor: Arc::clone(&self.runner),
            fs: Arc::clone(&self.fs),
            clock: Arc::clone(&self.clock),
            pools: Arc::new(ReadPools(read.clone())),
        });
        let disposer = Arc::new(SessionDisposer {
            id,
            repo: repo_id,
            read: read.clone(),
            engines: Arc::clone(&self.engines),
        });
        let engine = GitEngine::new(read.read_engine(), disposer).with_write(write);
        Box::pin(std::future::ready(Ok(engine)))
    }
}

/// Resolves when the scheduler has no running or queued request (`true`), or after `grace`
/// (`false`), polling every 10 ms on `clock`.
async fn drain_scheduler(
    scheduler: &ProcessScheduler,
    clock: &Arc<dyn ClockPort>,
    grace: Duration,
) -> bool {
    let idle = || {
        let s = scheduler.stats();
        s.running == 0 && s.queued == 0
    };
    if idle() {
        return true;
    }
    let deadline = clock.monotonic() + grace;
    loop {
        if idle() {
            return true;
        }
        if clock.monotonic() >= deadline {
            return false;
        }
        let (resolve, fired) = deferred::<()>();
        let _timer = clock.set_timeout(
            DRAIN_POLL,
            Box::new(move || {
                let _ = resolve.resolve(());
            }),
        );
        let _ = fired.await;
    }
}

/// Flushes every sink that can; a failing flush is logged and ignored (logging is best effort).
async fn flush_sinks(sinks: &[Arc<dyn CoreSink>]) {
    for sink in sinks {
        let flushed = std::panic::AssertUnwindSafe(sink.flush())
            .catch_unwind()
            .await;
        let failure = match flushed {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(describe(&e)),
            Err(panic) => Some(panic_text(&*panic)),
        };
        if let Some(error) = failure {
            tracing::error!(error = %error, "core.sink.flushFailed");
        }
    }
}

/// Everything `dispose` stops, in order.
struct Shutdown {
    server: ApiServer,
    client: ApiClient,
    registry: Arc<RepositoryRegistry>,
    features: Arc<FeatureCleanups>,
    engines: Arc<Mutex<Engines>>,
    shared_read: GitCliReadEngine,
    scheduler: ProcessScheduler,
    clock: Arc<dyn ClockPort>,
    grace: Duration,
    graph: Arc<CommitGraphService>,
    app_state: Arc<AppStateService>,
    http: Option<Arc<OsHttpClient>>,
    cancel: CancellationToken,
    sinks: Vec<Arc<dyn CoreSink>>,
    once: async_lock::OnceCell<()>,
}

impl Shutdown {
    /// Runs one step; a panicking step is logged (`core.dispose.stepFailed`) and the others still
    /// run (TS: a failing step is logged, `dispose()` never rejects).
    async fn step<F>(name: &'static str, body: F)
    where
        F: Future<Output = ()>,
    {
        // Announced first: the last step flushes the sinks, so nothing may be logged after it.
        tracing::debug!(step = name, "core.dispose.step");
        if let Err(panic) = std::panic::AssertUnwindSafe(body).catch_unwind().await {
            tracing::error!(step = name, error = %panic_text(&*panic), "core.dispose.stepFailed");
        }
    }

    async fn run(&self) {
        Self::step("server", async {
            self.client.dispose();
            self.server.dispose().await;
        })
        .await;
        Self::step("registry", self.registry.dispose()).await;
        Self::step("pools", async {
            self.features.dispose().await;
            self.shared_read.dispose().await;
            let engines: Vec<GitCliReadEngine> =
                lock(&self.engines).sessions.values().cloned().collect();
            for engine in engines {
                engine.dispose().await;
            }
        })
        .await;
        Self::step("scheduler", async {
            let drained = drain_scheduler(&self.scheduler, &self.clock, self.grace).await;
            if !drained {
                let stats = self.scheduler.stats();
                tracing::warn!(
                    running = stats.running,
                    queued = stats.queued,
                    "core.dispose.schedulerNotDrained"
                );
            }
        })
        .await;
        Self::step("services", async {
            // The background loops stop here, after the sessions and pools they serve.
            self.cancel.cancel();
            self.graph.dispose();
            self.app_state.dispose();
            if let Some(http) = &self.http {
                http.dispose();
            }
        })
        .await;
        Self::step("sinks", flush_sinks(&self.sinks)).await;
    }
}

/// A running core (TS `Core`).
pub struct Core {
    /// The API server.
    pub server: ApiServer,
    /// A client connected to `server` in process.
    pub client: ApiClient,
    /// What extra groups and hosts need.
    pub deps: Arc<CoreDeps>,
    /// The effective limits.
    pub limits: CoreLimits,
    /// The in-memory log ring (last 500 records), read by diagnostics.
    pub recent_logs: Arc<RingBufferSink>,
    /// The resolved configuration (app data and state directories, log level). Rust addition.
    pub config: CoreConfig,
    shutdown: Arc<Shutdown>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("server", &self.server)
            .field("limits", &self.limits)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Drop for Core {
    /// Stops the background loops of a core that was dropped without [`Core::dispose`] (they
    /// hold the services; the executor would otherwise keep driving them).
    fn drop(&mut self) {
        self.deps.cancel.cancel();
    }
}

impl Core {
    /// Runs `f` with the core's logging dispatcher as the thread's default (TS `deps.logger`).
    pub fn in_scope<R>(&self, f: impl FnOnce() -> R) -> R {
        tracing::dispatcher::with_default(&self.deps.dispatch, f)
    }

    /// Stops everything: cancels in-flight requests (killing their git processes), closes the
    /// repositories, stops the object pools, waits for the scheduler to drain (at most
    /// `limits.shutdown_grace`), stops the services and background loops and flushes the log
    /// sinks. Idempotent; concurrent calls share one run; never fails.
    pub async fn dispose(&self) {
        let shutdown = Arc::clone(&self.shutdown);
        let dispatch = self.deps.dispatch.clone();
        async move {
            shutdown.once.get_or_init(|| shutdown.run()).await;
        }
        .with_subscriber(dispatch)
        .await;
    }
}

/// What a failed start must stop, newest last.
type Undo = Vec<Box<dyn FnOnce() -> BoxFuture<'static, ()> + Send>>;

async fn rollback(undo: Undo) {
    for fn_ in undo.into_iter().rev() {
        let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(fn_));
        if let Ok(fut) = started {
            // Best effort: the original failure is what the caller needs.
            let _ = std::panic::AssertUnwindSafe(fut).catch_unwind().await;
        }
    }
}

/// Wires and starts the core (TS `createCore`).
///
/// # Errors
///
/// `GitNotFound` / `GitVersionUnsupported` when no usable git exists, `InvalidArgument` for an
/// invalid option (`error.host.invalidOption`), `Internal` (`error.host.startup`) when a
/// component fails to start (everything already created is stopped first).
pub async fn create_core(options: CoreOptions) -> Result<Core> {
    let env: Arc<dyn EnvPort> = match options.env.clone() {
        Some(env) => env,
        None => Arc::new(OsEnv::new(APP_NAME).map_err(|e| startup_error(&describe(&e)))?),
    };
    let config = resolve_core_config(
        &ConfigInput {
            app_data_dir: options.app_data_dir.clone(),
            log_level: options.log_level,
            limits: options.limits,
        },
        &*env,
    )?;
    let clock: Arc<dyn ClockPort> = options
        .overrides
        .clock
        .clone()
        .unwrap_or_else(|| Arc::new(SystemClock::new()));

    // Logging: the user's sinks, the ring buffer and the `log` event source, redacted.
    let ring = Arc::new(RingBufferSink::new(LOG_RING_CAPACITY));
    let log_events = Arc::new(LogEventSink::new(Some(LogLevel::Warn)));
    let level = config.log_level.level();
    let user_sinks: Vec<Arc<dyn CoreSink>> = options.sinks.clone().unwrap_or_else(|| {
        vec![Arc::new(ConsoleLogSink::new(Arc::new(Stderr), level)) as Arc<dyn CoreSink>]
    });
    let mut sinks: Vec<Arc<dyn LogSink>> = user_sinks
        .iter()
        .map(|s| Arc::clone(s) as Arc<dyn LogSink>)
        .collect();
    sinks.push(Arc::clone(&ring) as Arc<dyn LogSink>);
    sinks.push(Arc::clone(&log_events) as Arc<dyn LogSink>);
    let subscriber = RedactingSubscriber::new(
        &sinks,
        level,
        LogOptions {
            clock: Some(Arc::clone(&clock) as Arc<dyn TimerSource>),
        },
    );
    let dispatch = Dispatch::new(subscriber);
    let spawn = with_dispatch(Arc::clone(&options.spawn), dispatch.clone());

    let started = Start {
        options,
        env,
        config,
        clock,
        ring,
        log_events,
        user_sinks: user_sinks.clone(),
        dispatch: dispatch.clone(),
        spawn,
    };
    let mut undo: Undo = Vec::new();
    let result = std::panic::AssertUnwindSafe(started.run(&mut undo))
        .catch_unwind()
        .with_subscriber(dispatch.clone())
        .await;
    match result {
        Ok(Ok(core)) => Ok(core),
        Ok(Err(Failure::Plain(e))) => {
            flush_sinks(&user_sinks).with_subscriber(dispatch).await;
            Err(e)
        }
        Ok(Err(Failure::Startup(e))) => {
            async {
                rollback(undo).await;
                flush_sinks(&user_sinks).await;
            }
            .with_subscriber(dispatch)
            .await;
            Err(e)
        }
        Err(panic) => {
            let e = startup_error(&panic_text(&*panic));
            async {
                rollback(undo).await;
                flush_sinks(&user_sinks).await;
            }
            .with_subscriber(dispatch)
            .await;
            Err(e)
        }
    }
}

/// Why a start failed: an expected error returned as it is (git not found), or a component
/// that could not start (rolled back, `Internal`).
enum Failure {
    Plain(AppError),
    Startup(AppError),
}

fn startup(e: &AppError) -> Failure {
    Failure::Startup(startup_error(&describe(e)))
}

/// The resolved inputs of a start.
struct Start {
    options: CoreOptions,
    env: Arc<dyn EnvPort>,
    config: CoreConfig,
    clock: Arc<dyn ClockPort>,
    ring: Arc<RingBufferSink>,
    log_events: Arc<LogEventSink>,
    user_sinks: Vec<Arc<dyn CoreSink>>,
    dispatch: Dispatch,
    spawn: Spawner,
}

impl Start {
    #[allow(
        clippy::too_many_lines,
        reason = "one composition root: the order of the wiring is the documentation"
    )]
    async fn run(self, undo: &mut Undo) -> std::result::Result<Core, Failure> {
        let Self {
            mut options,
            env,
            config,
            clock,
            ring,
            log_events,
            user_sinks,
            dispatch,
            spawn,
        } = self;
        let limits = config.limits;
        let ov = options.overrides.clone();
        let metrics: Arc<dyn Metrics> = ov.metrics.clone().unwrap_or_else(|| Arc::new(NoopMetrics));
        let fs: Arc<dyn FileSystemPort> = ov
            .fs
            .clone()
            .unwrap_or_else(|| Arc::new(OsFileSystem::new()));
        let spawner: Arc<dyn ProcessSpawnerPort> = ov
            .spawner
            .clone()
            .unwrap_or_else(|| Arc::new(OsProcessSpawner::new()));
        let call = CallOptions::default();
        let locator_deps = || GitLocatorDeps {
            env: Arc::clone(&env),
            fs: Arc::clone(&fs),
            spawner: Arc::clone(&spawner),
            env_policy: EnvPolicy {
                inherit_trace: options.inherit_git_trace,
            },
        };

        // An explicit `git_path` never falls back; otherwise a usable bundled git comes first.
        let bundled = if options.git_path.is_none() {
            BundledGitStrategy::new(
                locator_deps(),
                options.bundled_git.clone().unwrap_or_default(),
            )
            .locate(LocateOptions::default(), &call)
            .await
            .map_err(Failure::Plain)?
        } else {
            None
        };
        let installation = match bundled {
            Some(found) => found,
            None => GitLocator::new(locator_deps())
                .locate(options.git_path.as_deref(), &call)
                .await
                .map_err(Failure::Plain)?,
        };

        let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
            max_concurrent: limits.max_concurrent_git,
            reserved_interactive: limits.reserved_interactive,
            per_repo_max: limits.per_repo_max,
            clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
            metrics: Arc::clone(&metrics),
            aging: None,
            class_max: gitaverse_git_exec::ClassMax::default(),
        })
        .map_err(|e| startup(&e))?;
        let executor = GitExecutor::new(GitExecutorDeps {
            spawner: Arc::clone(&spawner),
            scheduler: scheduler.clone(),
            clock: Arc::clone(&clock),
            metrics: Arc::clone(&metrics),
            classifier: Arc::new(StderrClassifier::new()),
            index_lock_retry_delay: None,
            exit_grace: None,
        });
        let runner: Arc<dyn GitRunner> =
            Arc::new(LoggingGitExecutor::new(Arc::new(TimingGitExecutor::new(
                Arc::new(executor.clone()),
                Arc::clone(&clock),
                Arc::clone(&metrics),
            ))));
        let pool = pool_factory(&runner, &installation, &limits, &clock);

        // Discovery and the repository-less `config.list` use one engine without sessions.
        let shared_read = create_git_cli_read_engine(GitCliReadEngineDeps {
            installation: installation.clone(),
            executor: Arc::clone(&runner),
            pool: Arc::clone(&pool),
            fs: Arc::clone(&fs),
            clock: Arc::clone(&clock),
            capabilities_override: CapabilitiesOverride::default(),
            graph_batch_size: None,
        });
        {
            let shared = shared_read.clone();
            undo.push(Box::new(move || {
                Box::pin(async move { shared.dispose().await })
            }));
        }
        let engines: Arc<Mutex<Engines>> = Arc::default();
        let engine_factory = Arc::new(HostEngineFactory {
            installation: installation.clone(),
            runner: Arc::clone(&runner),
            fs: Arc::clone(&fs),
            clock: Arc::clone(&clock),
            pool: Arc::clone(&pool),
            shared: shared_read.clone(),
            engines: Arc::clone(&engines),
            next: AtomicU64::new(0),
        });

        let watcher: Arc<dyn FileWatcherPort> = ov
            .watcher
            .clone()
            .unwrap_or_else(|| Arc::new(OsFileWatcher::new()));
        let store: Arc<dyn DocumentStorePort> = ov.store.clone().unwrap_or_else(|| {
            Arc::new(JsonFileDocumentStore::new(
                config.state_dir.clone(),
                Arc::clone(&fs),
                Some(Arc::clone(&watcher)),
            ))
        });
        let governor = Arc::new(ResourceGovernor::new(
            ResourceGovernorOptions {
                total_bytes: limits.cache_bytes,
                max_cat_file_processes: limits.max_cat_file_processes,
                background_after: limits.background_after,
            },
            Arc::clone(&clock) as Arc<dyn TimerSource>,
        ));
        let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
            engine_factory: engine_factory as Arc<dyn EngineFactory>,
            watcher: Arc::clone(&watcher),
            fs: Arc::clone(&fs),
            clock: Arc::clone(&clock),
            metrics: Arc::clone(&metrics),
            governor: Arc::clone(&governor),
            refresh: gitaverse_application::RefreshSchedulerOptions::default(),
        }));
        {
            let registry = Arc::clone(&registry);
            undo.push(Box::new(move || {
                Box::pin(async move { registry.dispose().await })
            }));
        }
        let cancel = CancellationToken::new();
        {
            let cancel = cancel.clone();
            undo.push(Box::new(move || {
                cancel.cancel();
                Box::pin(std::future::ready(()))
            }));
        }
        {
            let registry = Arc::clone(&registry);
            spawn_loop(
                &spawn,
                &cancel,
                move |c| async move { registry.run(c).await },
            );
        }

        let base = QueryServiceDeps {
            clock: Some(Arc::clone(&clock) as Arc<dyn TimerSource>),
        };
        let refs = Arc::new(RefsService::new(base.clone()));
        let status = Arc::new(StatusService::new(base.clone()));
        let diff = Arc::new(DiffService::new(base.clone()));
        let graph_maintenance = Arc::new(CommitGraphMaintenance::new());
        let mut graph_deps = CommitGraphServiceDeps::new(
            DomainGraphLayout::factory(Arc::clone(&clock) as Arc<dyn TimerSource>),
            Arc::clone(&graph_maintenance) as _,
            Arc::clone(&clock) as Arc<dyn TimerSource>,
        );
        graph_deps.refs = Some(Arc::clone(&refs));
        graph_deps.status = Some(Arc::clone(&status));
        let graph = Arc::new(CommitGraphService::new(graph_deps));
        let queries = QueryServices {
            graph: Arc::clone(&graph),
            refs: Arc::clone(&refs),
            status: Arc::clone(&status),
            diff: Arc::clone(&diff),
            details: Arc::new(CommitDetailsService::new(CommitDetailsServiceDeps {
                base: base.clone(),
                refs: Some(Arc::clone(&refs)),
                diffs: Some(Arc::clone(&diff)),
                diff_options: None,
            })),
            search: Arc::new(CommitSearchService::new(base.clone())),
            history: Arc::new(FileHistoryService::new(base.clone())),
            blob: Arc::new(BlobService::new(base)),
        };
        {
            let disposed = Arc::clone(&graph);
            undo.push(Box::new(move || {
                disposed.dispose();
                Box::pin(std::future::ready(()))
            }));
            let g = Arc::clone(&graph);
            spawn_loop(&spawn, &cancel, move |c| async move { g.run(c).await });
            let m = Arc::clone(&graph_maintenance);
            spawn_loop(&spawn, &cancel, move |c| async move { m.run(c).await });
        }

        let app_state = Arc::new(AppStateService::new(Arc::clone(&store), Arc::clone(&clock)));
        {
            let app_state = Arc::clone(&app_state);
            undo.push(Box::new(move || {
                app_state.dispose();
                Box::pin(std::future::ready(()))
            }));
        }
        if let Err(e) = app_state.load(&call).await {
            // Unusable documents leave the other keys working (the service reports why).
            tracing::warn!(code = e.code().as_str(), "core.appState.loadFailed");
        }
        {
            let app_state = Arc::clone(&app_state);
            spawn_loop(
                &spawn,
                &cancel,
                move |c| async move { app_state.run(c).await },
            );
        }

        // Only a client the core created is the core's to close.
        let (http, owned_http): (Arc<dyn HttpClientPort>, Option<Arc<OsHttpClient>>) =
            if let Some(http) = ov.http.clone() {
                (http, None)
            } else {
                let mut o = OsHttpClientOptions::new(format!("gitaverse/{CORE_VERSION}"));
                o.clock = Some(Arc::clone(&clock) as Arc<dyn TimerSource>);
                let owned = Arc::new(OsHttpClient::new(o));
                (Arc::clone(&owned) as Arc<dyn HttpClientPort>, Some(owned))
            };
        if let Some(owned) = owned_http.clone() {
            undo.push(Box::new(move || {
                owned.dispose();
                Box::pin(std::future::ready(()))
            }));
        }
        // Gravatar is wired but disabled (no setting exists in 0.1): the core makes no request.
        let gravatar = GravatarProvider::new(GravatarOptions {
            enabled: Arc::new(|| false),
            size: None,
            clock: Some(Arc::clone(&clock)),
            ttl: None,
        });
        let avatars = Arc::new(AvatarService::new(
            vec![Arc::new(gravatar) as Arc<dyn AvatarProvider>],
            Arc::clone(&store),
            Some(Arc::clone(&http)),
        ));

        // The command pipeline: one registry, journal and executor serve every session.
        let command_registry = Arc::new(CommandRegistry::new());
        for h in local_handlers(&LocalHandlerDeps::new(Arc::clone(&fs))) {
            command_registry
                .register(h)
                .map_err(|e| startup(&e))?
                .detach();
        }
        for h in signing_handlers() {
            command_registry
                .register(h)
                .map_err(|e| startup(&e))?
                .detach();
        }
        let journal = Arc::new(UndoJournal::new(
            Arc::clone(&store),
            Arc::clone(&clock),
            Arc::clone(&fs),
        ));
        let command_executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
            registry: Arc::clone(&command_registry),
            journal: Arc::clone(&journal),
            snapshots: Arc::new(SnapshotStore::new(
                Arc::clone(&clock),
                SnapshotStoreOptions {
                    backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)))),
                    max_backup_bytes: None,
                    max_walk: None,
                },
            )),
            clock: Arc::clone(&clock),
            metrics: Arc::clone(&metrics),
            fs: Arc::clone(&fs),
        }));
        let local_services = create_local_services(&LocalServicesDeps {
            executor: Arc::clone(&command_executor),
            fs: Arc::clone(&fs),
            env: Some(Arc::clone(&env)),
            init: LocalInitDeps {
                discovery: Arc::clone(&shared_read.discovery),
                clock: Arc::clone(&clock),
            },
        });
        let signing = Arc::new(SigningService::new(SigningServiceDeps {
            gpg: Arc::new(GpgCli::new(
                Arc::clone(&spawner),
                Arc::clone(&env),
                GpgCliOptions {
                    clock: Some(Arc::clone(&clock) as Arc<dyn TimerSource>),
                    ..GpgCliOptions::default()
                },
            )),
            fs: Arc::clone(&fs),
            env: Arc::clone(&env),
            executor: Some(Arc::clone(&command_executor)),
        }));
        let commands = CoreCommands {
            executor: Arc::clone(&command_executor),
            registry: Arc::clone(&command_registry),
            journal: Arc::clone(&journal),
            services: local_services.clone(),
            signing: Arc::clone(&signing),
        };

        let dispose_pools: DisposePools = {
            let engines = Arc::clone(&engines);
            Arc::new(move |repo: &RepositoryInfo| -> BoxFuture<'static, ()> {
                let read = lock(&engines)
                    .by_repo
                    .get(repo.id.as_str())
                    .map(|(_, r)| r.clone());
                Box::pin(async move {
                    if let Some(read) = read {
                        read.dispose().await;
                    }
                })
            })
        };
        let feature_stack = create_features(FeatureDeps {
            installation: installation.clone(),
            runner: Arc::clone(&runner),
            env: Arc::clone(&env),
            fs: Arc::clone(&fs),
            spawner: Arc::clone(&spawner),
            clock: Arc::clone(&clock),
            store: Arc::clone(&store),
            http: Arc::clone(&http),
            limits,
            registry: Arc::clone(&registry),
            command_registry: Arc::clone(&command_registry),
            executor: Arc::clone(&command_executor),
            journal: Arc::clone(&journal),
            local: local_services.clone(),
            app_state: Arc::clone(&app_state),
            refs: Arc::clone(&refs),
            dispose_pools,
            pool: Arc::clone(&pool),
            options: options.features.clone(),
            overrides: ov.features.clone(),
            askpass_helper: options.askpass_helper.clone(),
            askpass_helper_args: options.askpass_helper_args.clone(),
            spawn: Arc::clone(&spawn),
            cancel: cancel.clone(),
        })
        .await
        .map_err(|e| startup(&e))?;
        let (features, feature_groups, feature_cleanups) = feature_stack.split();
        let feature_cleanups = Arc::new(feature_cleanups);
        {
            let cleanups = Arc::clone(&feature_cleanups);
            undo.push(Box::new(move || {
                Box::pin(async move { cleanups.dispose().await })
            }));
        }

        let deps = Arc::new(CoreDeps {
            installation: installation.clone(),
            executor,
            runner: Arc::clone(&runner),
            scheduler: scheduler.clone(),
            registry: Arc::clone(&registry),
            governor: Arc::clone(&governor),
            queries: queries.clone(),
            app_state: Arc::clone(&app_state),
            store: Arc::clone(&store),
            clock: Arc::clone(&clock),
            dispatch: dispatch.clone(),
            metrics: Arc::clone(&metrics),
            commands: commands.clone(),
            features: features.clone(),
            spawn: Arc::clone(&spawn),
            cancel: cancel.clone(),
        });

        let doctor_inputs = DoctorInputs {
            installation: installation.clone(),
            limits,
            watcher: Arc::clone(&watcher),
            env: Arc::clone(&env),
            fs: Arc::clone(&fs),
            app_data_dir: config.app_data_dir.clone(),
        };
        let doctor: DoctorFn = {
            let inputs = doctor_inputs.clone();
            Arc::new(move |o: CallOptions| {
                let inputs = inputs.clone();
                Box::pin(async move { doctor_checks(&inputs, &o).await })
            })
        };
        let diagnostics = Arc::new(DiagnosticsService::new(diagnostics_deps(
            &clock, &ring, &doctor, &scheduler, &governor, &registry, &env,
        )));

        let mut groups: Vec<MethodGroup> = vec![
            read_methods(ReadDeps {
                registry: Arc::clone(&registry) as _,
                clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
                app_name: Some(APP_NAME.to_owned()),
                app_version: CORE_VERSION.to_owned(),
                services: queries.to_read(),
                avatars: Some(avatars as _),
                config: Some(Arc::new(SharedConfig(shared_read.clone())) as _),
                doctor: Some(doctor),
                logs: Some(Arc::clone(&log_events) as _),
                defaults: ReadDefaults::default(),
            }),
            app_state_methods(AppStateDeps {
                app_state: Arc::clone(&app_state),
            }),
            local_methods(LocalDeps {
                executor: Arc::clone(&command_executor),
                registry: Arc::clone(&command_registry),
                journal: Arc::clone(&journal) as Arc<dyn LocalJournal>,
                services: local_services,
                signing,
                sessions: Arc::clone(&registry) as Arc<dyn LocalSessions>,
            }),
        ];
        groups.extend(feature_groups);
        groups.push(maintenance_methods(MaintenanceMethodsDeps {
            maintenance: Arc::clone(&features.maintenance.maintenance) as _,
            diagnostics: diagnostics as _,
            sessions: Arc::clone(&registry) as _,
        }));
        for make in std::mem::take(&mut options.groups) {
            groups.push(make(&deps).map_err(|e| startup(&e))?);
        }
        let server = ApiServer::new(ApiServerDeps {
            groups,
            clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
            limits: limits.api,
            spawn: Arc::clone(&spawn),
        })
        .map_err(|e| startup(&e))?;
        let (client_end, server_end) = InProcessTransport::pair();
        let attachment = server.attach(server_end);
        // The connection lives as long as the server (disposed by `Core::dispose`).
        attachment.detach();
        let client = ApiClient::new(
            client_end,
            ApiClientOptions {
                id_prefix: None,
                clock: Some(Arc::clone(&clock) as Arc<dyn TimerSource>),
                spawn: Arc::clone(&spawn),
            },
        );

        let shutdown = Arc::new(Shutdown {
            server: server.clone(),
            client: client.clone(),
            registry,
            features: feature_cleanups,
            engines,
            shared_read,
            scheduler,
            clock,
            grace: limits.shutdown_grace,
            graph,
            app_state,
            http: owned_http,
            cancel,
            sinks: user_sinks,
            once: async_lock::OnceCell::new(),
        });
        Ok(Core {
            server,
            client,
            deps,
            limits,
            recent_logs: ring,
            config,
            shutdown,
        })
    }
}

/// `config.list` without a repository: the shared read engine's config port.
struct SharedConfig(GitCliReadEngine);

impl gitaverse_api::ReadConfig for SharedConfig {
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<gitaverse_domain::ConfigEntry>>> {
        self.0.config.list(repo, opts)
    }
}

/// The diagnostics sources: the log ring, the doctor, the scheduler and governor statistics,
/// the open sessions and the app facts.
fn diagnostics_deps(
    clock: &Arc<dyn ClockPort>,
    ring: &Arc<RingBufferSink>,
    doctor: &DoctorFn,
    scheduler: &ProcessScheduler,
    governor: &Arc<ResourceGovernor>,
    registry: &Arc<RepositoryRegistry>,
    env: &Arc<dyn EnvPort>,
) -> DiagnosticsDeps {
    let mut deps = DiagnosticsDeps::new(Arc::clone(clock) as Arc<dyn TimerSource>);
    let ring = Arc::clone(ring);
    deps.logs = Some(Arc::new(move || Ok(ring.snapshot())));
    let doctor = Arc::clone(doctor);
    deps.doctor = Some(Arc::new(move |o: CallOptions| {
        let running = doctor(o);
        Box::pin(async move {
            let checks = running.await?;
            Ok(checks
                .into_iter()
                .map(|c| DiagnosticsCheck {
                    id: c.id,
                    ok: c.ok,
                    message: serde_json::to_value(&c.message).ok(),
                    details: c.details.map(Value::Object),
                })
                .collect())
        })
    }));
    let scheduler = scheduler.clone();
    deps.scheduler = Some(Arc::new(move || {
        serde_json::to_value(scheduler.stats())
            .map_err(|e| AppError::internal(format!("scheduler stats: {e}")))
    }));
    let governor = Arc::clone(governor);
    deps.governor = Some(Arc::new(move || {
        let s = governor.stats();
        let sessions: Vec<Value> = s
            .sessions
            .iter()
            .map(|g| {
                json!({
                    "id": g.id,
                    "visibility": serde_json::to_value(g.visibility).unwrap_or(Value::Null),
                    "weight": g.weight,
                    "limitBytes": g.limit_bytes,
                    "usedBytes": g.used_bytes,
                    "catFileInUse": g.cat_file_in_use,
                })
            })
            .collect();
        Ok(json!({
            "totalBytes": s.total_bytes,
            "usedBytes": s.used_bytes,
            "catFile": { "inUse": s.cat_file.in_use, "max": s.cat_file.max },
            "sessions": sessions,
        }))
    }));
    let registry = Arc::clone(registry);
    deps.sessions = Some(Arc::new(move || {
        Ok(registry
            .list()
            .iter()
            .filter_map(|s| registry.get(&s.id))
            .map(|s| DiagnosticSession::of(&s))
            .collect())
    }));
    let mut app = Map::new();
    app.insert("name".to_owned(), Value::from(APP_NAME));
    app.insert("version".to_owned(), Value::from(CORE_VERSION));
    app.insert(
        "platform".to_owned(),
        Value::from(platform_name(env.platform())),
    );
    deps.app = Some(app);
    deps.home_dir = Some(env.home_dir().to_string_lossy().into_owned());
    deps
}
