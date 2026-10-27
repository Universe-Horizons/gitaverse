//! The real git engine for integration tests (port of `git-engine.ts`): the production read and
//! write git CLI engines over the production executor and OS adapters, composed like the host
//! does, but running git in a fixture's isolated environment (temporary `HOME`, pinned global
//! config, no system config, no credential helper or agent of the developer).
//!
//! This is the one shared git engine of the application-level tests: `application-testing` may
//! use `gitaverse-git-exec`, `gitaverse-git-engine` and `gitaverse-adapter-os` for this purpose
//! only.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use gitaverse_adapter_os::{OsEnv, OsFileSystem, OsProcessSpawner, ProcessFacts, SystemClock};
use gitaverse_app_session::EngineFactory;
use gitaverse_domain::RepositoryInfo;
use gitaverse_git_engine::read::{GitCliReadEngine, ObjectPool, PoolFactory};
use gitaverse_git_engine::{
    GitCliReadEngineDeps, GitCliWriteEngineDeps, PoolRegistry, create_git_cli_read_engine,
    create_git_cli_write_engine,
};
use gitaverse_git_exec::{
    CatFileBatchPool, CatFileBatchPoolOptions, ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps,
    GitInstallation, GitLocator, GitLocatorDeps, GitRunner, ProcessScheduler,
    ProcessSchedulerOptions, StderrClassifier,
};
use gitaverse_git_fixtures::{FixtureEnv, IsolatedGitEnv, Repo};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, NoopMetrics, Result, TimerSource,
};
use gitaverse_ports::{ClockPort, EngineDisposer, FileSystemPort, GitEngine, ProcessSpawnerPort};
use gitaverse_testing::RecordingLogger;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The engines a factory handed out and not disposed yet, by id.
type OpenEngines = Mutex<Vec<(u64, Arc<dyn EngineDisposer>)>>;

/// Where the engine's git runs: a fixture repository or isolated environment (TS
/// `GitEnvSource`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitEnvSource {
    /// The complete child environment (the fixture's isolated one).
    pub env: BTreeMap<String, String>,
    /// The git executable (absolute, or a name resolved on `env["PATH"]`).
    pub git_executable: OsString,
}

impl From<&Repo> for GitEnvSource {
    fn from(repo: &Repo) -> Self {
        Self {
            env: repo.env().clone(),
            git_executable: repo.git_executable().to_owned(),
        }
    }
}

impl From<&FixtureEnv> for GitEnvSource {
    fn from(env: &FixtureEnv) -> Self {
        Self {
            env: env.env().clone(),
            git_executable: env.git().to_owned(),
        }
    }
}

impl From<&IsolatedGitEnv> for GitEnvSource {
    fn from(env: &IsolatedGitEnv) -> Self {
        Self::from(&FixtureEnv::from(env))
    }
}

/// Options of [`real_git_engine_factory`] (TS `RealGitEngineOptions`).
#[derive(Debug, Clone, Default)]
pub struct RealGitEngineOptions {
    /// Logger of the stack (default: a fresh `RecordingLogger`). The Rust engines log through
    /// `tracing`; install it (`logger.install()`) to capture their records.
    pub logger: Option<RecordingLogger>,
}

/// A write engine pool registry that closes nothing: every engine's read side owns and disposes
/// its `cat-file` pools.
struct NoPools;

impl PoolRegistry for NoPools {
    fn dispose_for<'a>(&'a self, _repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// An `EngineFactory` (for `RepositoryRegistry` or `TestSessionOptions::engine_factory`) over
/// the real git CLI engine, plus what tests need besides (TS `RealGitEngineFactory`).
pub struct RealGitEngineFactory {
    /// The located git, with the source's environment.
    pub installation: GitInstallation,
    /// The shared executor (process scheduling, retries).
    pub executor: Arc<dyn GitRunner>,
    /// The real file system.
    pub fs: Arc<dyn FileSystemPort>,
    /// The system clock.
    pub clock: Arc<dyn ClockPort>,
    /// The logger of the stack.
    pub logger: RecordingLogger,
    /// The process spawner of the executor.
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    shared: GitCliReadEngine,
    open: Arc<OpenEngines>,
    next_id: AtomicU64,
}

impl std::fmt::Debug for RealGitEngineFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealGitEngineFactory")
            .field("executable", &self.installation.executable)
            .field("open", &lock(&self.open).len())
            .finish_non_exhaustive()
    }
}

/// Removes an engine from the factory's open list when the engine is disposed.
struct TrackedDisposer {
    id: u64,
    inner: Arc<dyn EngineDisposer>,
    open: std::sync::Weak<OpenEngines>,
}

impl EngineDisposer for TrackedDisposer {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        if let Some(open) = self.open.upgrade() {
            lock(&open).retain(|(id, _)| *id != self.id);
        }
        self.inner.dispose()
    }
}

impl RealGitEngineFactory {
    /// The `cat-file` pool factory of the engines (2 processes, 10 s idle, 1 MiB inline).
    pub fn pool_factory(&self) -> PoolFactory {
        make_pool_factory(&self.installation, &self.executor, &self.clock)
    }

    fn read_engine(&self) -> GitCliReadEngine {
        create_git_cli_read_engine(GitCliReadEngineDeps {
            installation: self.installation.clone(),
            executor: Arc::clone(&self.executor),
            pool: self.pool_factory(),
            fs: Arc::clone(&self.fs),
            clock: Arc::clone(&self.clock),
            capabilities_override: gitaverse_git_engine::read::CapabilitiesOverride::default(),
            graph_batch_size: None,
        })
    }

    /// A standalone engine with every read and write port (TS `engine()`); the caller disposes
    /// it, or [`dispose`](Self::dispose) does.
    pub fn engine(&self) -> GitEngine {
        let read = self.read_engine();
        let write = create_git_cli_write_engine(GitCliWriteEngineDeps {
            installation: self.installation.clone(),
            executor: Arc::clone(&self.executor),
            fs: Arc::clone(&self.fs),
            clock: Arc::clone(&self.clock),
            pools: Arc::new(NoPools),
        });
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let inner = read.disposer();
        lock(&self.open).push((id, Arc::clone(&inner)));
        let disposer = Arc::new(TrackedDisposer {
            id,
            inner,
            open: Arc::downgrade(&self.open),
        });
        GitEngine::new(read.read_engine(), disposer).with_write(write)
    }

    /// The number of engines handed out and not disposed yet.
    pub fn open_engines(&self) -> usize {
        lock(&self.open).len()
    }

    /// Disposes the shared discovery engine and every engine still open.
    pub async fn dispose(&self) {
        let open: Vec<Arc<dyn EngineDisposer>> =
            lock(&self.open).drain(..).map(|(_, d)| d).collect();
        for disposer in open {
            disposer.dispose().await;
        }
        self.shared.dispose().await;
    }
}

impl EngineFactory for RealGitEngineFactory {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(async move {
            let discovery = self.shared.read_engine().discovery;
            discovery.discover(path, opts).await
        })
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        Box::pin(std::future::ready(Ok(self.engine())))
    }
}

/// Located installations by executable and `PATH` (git is located once per executable).
fn installations() -> &'static Mutex<HashMap<String, GitInstallation>> {
    static CACHE: OnceLock<Mutex<HashMap<String, GitInstallation>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

async fn locate(
    source: &GitEnvSource,
    fs: &Arc<dyn FileSystemPort>,
    spawner: &Arc<dyn ProcessSpawnerPort>,
) -> Result<GitInstallation> {
    let key = format!(
        "{}\0{}",
        source.git_executable.to_string_lossy(),
        source.env.get("PATH").map_or("", String::as_str)
    );
    if let Some(found) = lock(installations()).get(&key) {
        return Ok(found.clone());
    }
    let facts = ProcessFacts {
        platform: std::env::consts::OS.to_owned(),
        env: source
            .env
            .iter()
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect(),
        home_dir: source.env.get("HOME").cloned().unwrap_or_default(),
        tmp_dir: source.env.get("TMPDIR").cloned().unwrap_or_default(),
        cpu_count: 4,
    };
    let env = Arc::new(OsEnv::from_facts("gitaverse-test", facts)?);
    let locator = GitLocator::new(GitLocatorDeps {
        env,
        fs: Arc::clone(fs),
        spawner: Arc::clone(spawner),
        env_policy: EnvPolicy::default(),
    });
    let program = PathBuf::from(&source.git_executable);
    let preferred = program
        .is_absolute()
        .then(|| program.to_string_lossy().into_owned());
    let found = locator
        .locate(preferred.as_deref(), &CallOptions::default())
        .await
        .map_err(|e| {
            AppError::new(
                e.code(),
                Message::new(
                    "testing.realGitEngine.locate",
                    format!("realGitEngine: {} {}", e.code(), e.message().fallback),
                ),
            )
        })?;
    lock(installations()).insert(key, found.clone());
    Ok(found)
}

/// Builds the real engine stack for git in `source`'s isolated environment (TS
/// `realGitEngineFactory`). The installation is located once per executable; its environment
/// is always `source.env`, so git never sees the developer's configuration.
///
/// # Errors
///
/// `GitNotFound` (and the locator's other errors) when git cannot be located; TS throws.
pub async fn real_git_engine_factory(
    source: impl Into<GitEnvSource>,
    o: RealGitEngineOptions,
) -> Result<RealGitEngineFactory> {
    let source = source.into();
    let logger = o.logger.unwrap_or_default();
    let fs: Arc<dyn FileSystemPort> = Arc::new(OsFileSystem::new());
    let system_clock = SystemClock::new();
    let clock: Arc<dyn ClockPort> = Arc::new(system_clock.clone());
    let spawner: Arc<dyn ProcessSpawnerPort> = Arc::new(OsProcessSpawner::new());
    let base = locate(&source, &fs, &spawner).await?;
    let installation = GitInstallation {
        env: source.env.clone(),
        ..base
    };
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: 6,
        reserved_interactive: 1,
        per_repo_max: 6,
        clock: Arc::new(system_clock) as Arc<dyn TimerSource>,
        metrics: Arc::new(NoopMetrics),
        aging: None,
        class_max: ClassMax::default(),
    })
    .map_err(|e| {
        AppError::new(
            ErrorCode::Internal,
            Message::new(
                "testing.realGitEngine.scheduler",
                format!("realGitEngine: scheduler: {}", e.message().fallback),
            ),
        )
    })?;
    let executor: Arc<dyn GitRunner> = Arc::new(GitExecutor::new(GitExecutorDeps {
        spawner: Arc::clone(&spawner),
        scheduler,
        clock: Arc::clone(&clock),
        metrics: Arc::new(NoopMetrics),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::from_millis(20)),
        exit_grace: None,
    }));
    let shared = create_git_cli_read_engine(GitCliReadEngineDeps {
        installation: installation.clone(),
        executor: Arc::clone(&executor),
        pool: make_pool_factory(&installation, &executor, &clock),
        fs: Arc::clone(&fs),
        clock: Arc::clone(&clock),
        capabilities_override: gitaverse_git_engine::read::CapabilitiesOverride::default(),
        graph_batch_size: None,
    });
    Ok(RealGitEngineFactory {
        installation,
        executor,
        fs,
        clock,
        logger,
        spawner,
        shared,
        open: Arc::default(),
        next_id: AtomicU64::new(0),
    })
}

/// The `cat-file` pool factory of the engines.
///
/// # Panics
///
/// The pools it makes panic when `CatFileBatchPool` refuses the fixed options (a defect of this
/// helper; the factory signature has no error channel).
#[allow(
    clippy::panic,
    reason = "the pool factory cannot fail; a refused option set is a defect of this test helper"
)]
fn make_pool_factory(
    installation: &GitInstallation,
    executor: &Arc<dyn GitRunner>,
    clock: &Arc<dyn ClockPort>,
) -> PoolFactory {
    let runner = Arc::clone(executor);
    let installation = installation.clone();
    let clock = Arc::clone(clock);
    Arc::new(move |repo: &RepositoryInfo| -> Arc<dyn ObjectPool> {
        let options = CatFileBatchPoolOptions {
            max: 2,
            idle: Duration::from_secs(10),
            inline_max_bytes: 1024 * 1024,
            installation: installation.clone(),
            clock: Arc::clone(&clock) as Arc<dyn TimerSource>,
            max_body_bytes: None,
        };
        match CatFileBatchPool::new(Arc::clone(&runner), repo, options) {
            Ok(pool) => Arc::new(pool),
            // The options above are valid; a refusal is a defect of this helper.
            Err(e) => panic!("real git engine: cat-file pool: {}", e.message().fallback),
        }
    })
}
