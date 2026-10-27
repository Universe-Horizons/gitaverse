//! Unit-test support (port of `maintenance/__fixtures__/unit.ts`): a recording
//! `MaintenancePort`, recording extras, a stepping clock and a command context over a session
//! whose engine has (or lacks) the maintenance port.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test fixtures shared by several test binaries: a broken fixture is a failed test"
)]

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_app_commands::{CommandContext, Progress, command_engine};
use gitaverse_app_session::{
    EngineFactory, OpenOptions, RefreshSchedulerOptions, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_application_testing::commands::FakeGit;
use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Metrics,
    Priority, Release, Result, TimerSource,
};
use gitaverse_ports::{
    ClockPort, CommitGraphInfo, CommitGraphWriteOptions, ExtraTaskOutcome, FileSystemPort,
    FileWatcherPort, GcOptions, GitEngine, MaintenanceExtrasPort, MaintenancePort,
};
use gitaverse_testing::{FakeClock, FakeFileWatcher, FakeMetrics};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs a future to completion on the test thread.
pub fn run<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

/// `AppError` with a given code (TS `appError`).
pub fn app_error(code: ErrorCode, fallback: &str) -> AppError {
    let key = match code {
        ErrorCode::Io => "fake.Io",
        ErrorCode::Cancelled => "fake.Cancelled",
        ErrorCode::Unsupported => "fake.Unsupported",
        _ => "fake.error",
    };
    AppError::new(code, Message::new(key, fallback.to_owned()))
}

/// One recorded port call.
#[derive(Debug, Clone)]
pub struct Call {
    /// `gc`, `writeCommitGraph` or `hasCommitGraph` (TS method names).
    pub method: &'static str,
    /// The `gc` options.
    pub gc: Option<GcOptions>,
    /// The commit-graph write options.
    pub write: Option<CommitGraphWriteOptions>,
    /// The call's priority.
    pub priority: Option<Priority>,
    /// The call's token.
    pub cancel: CancellationToken,
}

type Gate = Arc<dyn Fn() + Send + Sync>;

/// A scriptable `MaintenancePort` (TS `FakeMaintenance`): `failures[method]` makes that method
/// answer an error; `gate` runs inside `gc` and `writeCommitGraph` (to interleave
/// cancellation).
#[derive(Default)]
pub struct FakeMaintenance {
    calls: Mutex<Vec<Call>>,
    failures: Mutex<HashMap<&'static str, AppError>>,
    graph: Mutex<CommitGraphInfo>,
    gate: Mutex<Option<Gate>>,
}

impl FakeMaintenance {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            graph: Mutex::new(CommitGraphInfo {
                present: true,
                changed_paths: true,
            }),
            ..Self::default()
        })
    }

    pub fn fail(&self, method: &'static str, e: AppError) {
        lock(&self.failures).insert(method, e);
    }

    pub fn set_graph(&self, graph: CommitGraphInfo) {
        *lock(&self.graph) = graph;
    }

    pub fn set_gate(&self, gate: impl Fn() + Send + Sync + 'static) {
        *lock(&self.gate) = Some(Arc::new(gate));
    }

    pub fn calls(&self) -> Vec<Call> {
        lock(&self.calls).clone()
    }

    pub fn methods(&self) -> Vec<&'static str> {
        lock(&self.calls).iter().map(|c| c.method).collect()
    }

    fn call(
        &self,
        method: &'static str,
        gc: Option<GcOptions>,
        write: Option<CommitGraphWriteOptions>,
        o: &CallOptions,
    ) -> Result<()> {
        lock(&self.calls).push(Call {
            method,
            gc,
            write,
            priority: o.priority,
            cancel: o.cancel.clone(),
        });
        let gate = lock(&self.gate).clone();
        if let Some(g) = gate {
            g();
        }
        match lock(&self.failures).get(method) {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
}

impl MaintenancePort for FakeMaintenance {
    fn write_commit_graph<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        write: &'a CommitGraphWriteOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.call("writeCommitGraph", None, Some(*write), opts) })
    }

    fn has_commit_graph<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        Box::pin(async move {
            lock(&self.calls).push(Call {
                method: "hasCommitGraph",
                gc: None,
                write: None,
                priority: opts.priority,
                cancel: opts.cancel.clone(),
            });
            match lock(&self.failures).get("hasCommitGraph") {
                Some(e) => Err(e.clone()),
                None => Ok(*lock(&self.graph)),
            }
        })
    }

    fn gc<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        gc: &'a GcOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.call("gc", Some(gc.clone()), None, opts) })
    }
}

/// Extras recording calls (TS `FakeExtras`). Calls are recorded when the task runs (the
/// returned future is polled), not when `MaintenanceService::capabilities` probes the port.
#[derive(Default)]
pub struct FakeExtras {
    calls: Mutex<Vec<&'static str>>,
    failure: Mutex<Option<AppError>>,
}

impl FakeExtras {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn calls(&self) -> Vec<&'static str> {
        lock(&self.calls).clone()
    }

    pub fn set_failure(&self, e: AppError) {
        *lock(&self.failure) = Some(e);
    }

    fn answer(&self, name: &'static str, details: ExtraTaskOutcome) -> Result<ExtraTaskOutcome> {
        lock(&self.calls).push(name);
        match lock(&self.failure).clone() {
            Some(e) => Err(e),
            None => Ok(details),
        }
    }
}

impl MaintenanceExtrasPort for FakeExtras {
    fn run_maintenance<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> Option<BoxFuture<'a, Result<ExtraTaskOutcome>>> {
        Some(Box::pin(async move {
            self.answer("runMaintenance", ExtraTaskOutcome::default())
        }))
    }

    fn lfs_prune<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> Option<BoxFuture<'a, Result<ExtraTaskOutcome>>> {
        Some(Box::pin(async move {
            self.answer(
                "lfsPrune",
                ExtraTaskOutcome {
                    details: BTreeMap::from([("pruned".to_owned(), DetailValue::Int(3))]),
                },
            )
        }))
    }
}

/// A deterministic monotonic clock advancing 10 ms per read (TS `steppingClock`).
#[derive(Default)]
pub struct SteppingClock {
    reads: AtomicU64,
}

impl SteppingClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

impl TimerSource for SteppingClock {
    fn now(&self) -> Duration {
        Duration::ZERO
    }

    fn set_timeout(&self, _delay: Duration, _callback: Box<dyn FnOnce() + Send>) -> Release {
        Release::noop()
    }
}

impl ClockPort for SteppingClock {
    fn monotonic(&self) -> Duration {
        let n = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        Duration::from_millis(10 * n)
    }

    fn set_interval(&self, _period: Duration, _callback: Box<dyn Fn() + Send + Sync>) -> Release {
        Release::noop()
    }
}

/// Discovery and engine of one [`FakeGit`], with the maintenance port replaced and the
/// repository optionally shallow.
struct Factory {
    fake: FakeGit,
    port: Option<Arc<FakeMaintenance>>,
    shallow: bool,
}

impl EngineFactory for Factory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let mut info = self.fake.info().clone();
        info.is_shallow = self.shallow;
        Box::pin(std::future::ready(Ok(info)))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        let mut engine = self.fake.engine();
        engine.maintenance = self
            .port
            .as_ref()
            .map(|p| Arc::clone(p) as Arc<dyn MaintenancePort>);
        Box::pin(std::future::ready(Ok(engine)))
    }
}

/// Options of [`maintenance_context`].
#[derive(Default)]
pub struct ContextOptions {
    pub cancel: Option<CancellationToken>,
    pub shallow: bool,
}

/// A session over a fake repository whose engine's maintenance port is `port` (or absent), and
/// a command context over it (TS `maintenanceContext`). Like the executor's `command_engine`,
/// `ctx.engine` has every write port, a missing one answering `Err(Unsupported)`; only the
/// session engine shows it is absent.
pub struct MaintenanceContext {
    pub ctx: CommandContext,
    pub session: Arc<RepositorySession>,
    pub registry: Arc<RepositoryRegistry>,
    pub progress: Arc<Mutex<Vec<Progress>>>,
    pub fake: FakeGit,
}

impl MaintenanceContext {
    pub async fn dispose(&self) {
        self.registry.dispose().await;
    }

    pub fn progress(&self) -> Vec<(String, Option<u64>, Option<u64>)> {
        lock(&self.progress)
            .iter()
            .map(|p| (p.phase.to_string(), p.done, p.total))
            .collect()
    }
}

pub async fn maintenance_context(
    port: Option<Arc<FakeMaintenance>>,
    o: ContextOptions,
) -> MaintenanceContext {
    let fake = FakeGit::new();
    fake.commit_files(&[("a.txt", "a\n")], "a");
    let clock = FakeClock::new();
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 64 * 1024 * 1024,
            max_cat_file_processes: 4,
            background_after: Duration::from_secs(600),
        },
        Arc::new(clock.clone()),
    ));
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(Factory {
            fake: fake.clone(),
            port,
            shallow: o.shallow,
        }),
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::clone(fake.fs()) as Arc<dyn FileSystemPort>,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        governor,
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(false),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let session = registry
        .open(
            Path::new("/repo"),
            OpenOptions::default(),
            &CallOptions::default(),
        )
        .await
        .expect("open the fake session");
    let progress: Arc<Mutex<Vec<Progress>>> = Arc::default();
    let sink = Arc::clone(&progress);
    let ctx = CommandContext::new(
        Arc::clone(&session),
        command_engine(&session.engine),
        o.cancel.unwrap_or_default(),
        |_chunk| {},
        move |p: &Progress| lock(&sink).push(p.clone()),
    );
    MaintenanceContext {
        ctx,
        session,
        registry,
        progress,
        fake,
    }
}
