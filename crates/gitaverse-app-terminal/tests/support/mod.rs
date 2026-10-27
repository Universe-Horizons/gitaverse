//! Test support of the terminal service: the in-memory pty (port of
//! `terminal/__fixtures__/fake-pty.ts`) and real repository sessions over the in-memory read
//! model (the part of `@gitaverse/application-testing`'s `createTestSession` these tests use).

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test support shared by the test files"
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use gitaverse_app_session::{
    EngineFactory, OpenOptions, RefreshSchedulerOptions, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Metrics, Release, Resolver, Result,
    deferred,
};
use gitaverse_ports::{
    EngineDisposer, FileSystemPort, FileWatcherPort, GitEngine, PtyDataListener, PtyExit,
    PtyExitListener, PtyHandle, PtyPort, PtySignal, PtySpawnOptions, ShellSpec,
};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, files};
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryFileSystem, InMemoryFileSystemOptions,
};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap()
}

// --- fake pty ---------------------------------------------------------------------------------

type DataListener = Arc<dyn Fn(&str) + Send + Sync>;

/// One fake pseudo-terminal process (TS `FakePty`).
pub(crate) struct FakePty {
    pub(crate) pid: u32,
    size: Mutex<(u16, u16)>,
    written: Mutex<Vec<String>>,
    kills: Mutex<Vec<PtySignal>>,
    /// When false, SIGHUP does not end the process (SIGKILL always does).
    ends_on_hup: AtomicBool,
    data: Mutex<Vec<(u64, DataListener)>>,
    exits: Mutex<Vec<(u64, PtyExitListener)>>,
    next: AtomicU64,
    exited: Mutex<Option<PtyExit>>,
    exit_waiters: Mutex<Vec<Resolver<PtyExit>>>,
}

impl FakePty {
    fn new(pid: u32, cols: u16, rows: u16, ends_on_hup: bool) -> Arc<Self> {
        Arc::new(Self {
            pid,
            size: Mutex::new((cols, rows)),
            written: Mutex::default(),
            kills: Mutex::default(),
            ends_on_hup: AtomicBool::new(ends_on_hup),
            data: Mutex::default(),
            exits: Mutex::default(),
            next: AtomicU64::new(0),
            exited: Mutex::default(),
            exit_waiters: Mutex::default(),
        })
    }

    pub(crate) fn cols(&self) -> u16 {
        lock(&self.size).0
    }

    pub(crate) fn written(&self) -> Vec<String> {
        lock(&self.written).clone()
    }

    /// The signals received, by their TS names.
    pub(crate) fn kills(&self) -> Vec<&'static str> {
        lock(&self.kills)
            .iter()
            .map(|s| match s {
                PtySignal::Term => "SIGTERM",
                PtySignal::Kill => "SIGKILL",
                PtySignal::Hup => "SIGHUP",
                PtySignal::Int => "SIGINT",
            })
            .collect()
    }

    pub(crate) fn set_ends_on_hup(&self, value: bool) {
        self.ends_on_hup.store(value, Ordering::SeqCst);
    }

    pub(crate) fn has_ended(&self) -> bool {
        lock(&self.exited).is_some()
    }

    /// Test driver: the process prints.
    pub(crate) fn emit(&self, chunk: &str) {
        let listeners: Vec<DataListener> = lock(&self.data)
            .iter()
            .map(|(_, l)| Arc::clone(l))
            .collect();
        for l in listeners {
            l(chunk);
        }
    }

    /// Test driver: the process ends (once).
    pub(crate) fn end(&self, exit: PtyExit) {
        {
            let mut exited = lock(&self.exited);
            if exited.is_some() {
                return;
            }
            *exited = Some(exit);
        }
        let listeners = std::mem::take(&mut *lock(&self.exits));
        for (_, l) in listeners {
            l(exit);
        }
        for waiter in std::mem::take(&mut *lock(&self.exit_waiters)) {
            waiter.resolve(exit);
        }
    }

    /// `end` with exit code 0 (TS default).
    pub(crate) fn end_ok(&self) {
        self.end(PtyExit {
            exit_code: 0,
            signal: None,
        });
    }
}

struct FakePtyHandle(Arc<FakePty>);

fn fake_error(code: ErrorCode, key: &'static str) -> AppError {
    AppError::new(code, Message::new(key, key))
}

impl PtyHandle for FakePtyHandle {
    fn pid(&self) -> u32 {
        self.0.pid
    }

    fn cols(&self) -> u16 {
        lock(&self.0.size).0
    }

    fn rows(&self) -> u16 {
        lock(&self.0.size).1
    }

    fn on_data(&self, listener: PtyDataListener) -> Release {
        let id = self.0.next.fetch_add(1, Ordering::SeqCst);
        lock(&self.0.data).push((id, Arc::from(listener)));
        let weak = Arc::downgrade(&self.0);
        Release::new(move || {
            if let Some(pty) = weak.upgrade() {
                lock(&pty.data).retain(|(i, _)| *i != id);
            }
        })
    }

    fn on_exit(&self, listener: PtyExitListener) -> Release {
        // As the TS fake: a listener added after the exit is never called.
        let id = self.0.next.fetch_add(1, Ordering::SeqCst);
        lock(&self.0.exits).push((id, listener));
        let weak = Arc::downgrade(&self.0);
        Release::new(move || {
            if let Some(pty) = weak.upgrade() {
                let removed: Vec<_> = {
                    let mut exits = lock(&pty.exits);
                    let (removed, kept) = std::mem::take(&mut *exits)
                        .into_iter()
                        .partition(|(i, _)| *i == id);
                    *exits = kept;
                    removed
                };
                drop(removed);
            }
        })
    }

    fn exit(&self) -> BoxFuture<'static, PtyExit> {
        if let Some(exit) = *lock(&self.0.exited) {
            return Box::pin(std::future::ready(exit));
        }
        let (resolve, wait) = deferred::<PtyExit>();
        lock(&self.0.exit_waiters).push(resolve);
        Box::pin(async move {
            wait.await.unwrap_or(PtyExit {
                exit_code: -1,
                signal: None,
            })
        })
    }

    fn write(&self, data: &str) -> Result<()> {
        if self.0.has_ended() {
            return Err(fake_error(
                ErrorCode::PreconditionFailed,
                "terminal.pty.exited",
            ));
        }
        lock(&self.0.written).push(data.to_owned());
        Ok(())
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        if cols > 1000 || rows > 1000 {
            return Err(fake_error(ErrorCode::InvalidArgument, "terminal.pty.size"));
        }
        *lock(&self.0.size) = (cols, rows);
        Ok(())
    }

    fn kill(&self, signal: PtySignal) {
        lock(&self.0.kills).push(signal);
        if signal == PtySignal::Kill || self.0.ends_on_hup.load(Ordering::SeqCst) {
            self.0.end(PtyExit {
                exit_code: 0,
                signal: Some(1),
            });
        }
    }
}

/// One `spawn` call.
#[derive(Clone)]
pub(crate) struct Spawned {
    pub(crate) shell: ShellSpec,
    pub(crate) cwd: PathBuf,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) pty: Arc<FakePty>,
}

/// In-memory `PtyPort` (TS `FakePtyPort`).
#[derive(Default)]
pub(crate) struct FakePtyPort {
    spawned: Mutex<Vec<Spawned>>,
    pub(crate) fail_with: Mutex<Option<AppError>>,
    /// Ends-on-SIGHUP of the next spawned ptys (default true).
    pub(crate) keeps_running_on_hup: AtomicBool,
    pid: AtomicU32,
}

impl FakePtyPort {
    pub(crate) fn new() -> Arc<Self> {
        let port = Self::default();
        port.pid.store(100, Ordering::SeqCst);
        Arc::new(port)
    }

    pub(crate) fn spawned(&self) -> Vec<Spawned> {
        lock(&self.spawned).clone()
    }

    pub(crate) fn last(&self) -> Arc<FakePty> {
        Arc::clone(&lock(&self.spawned).last().expect("nothing spawned").pty)
    }
}

impl PtyPort for FakePtyPort {
    fn spawn(
        &self,
        shell: &ShellSpec,
        options: &PtySpawnOptions,
        _opts: &CallOptions,
    ) -> Result<Box<dyn PtyHandle>> {
        if let Some(e) = lock(&self.fail_with).clone() {
            return Err(e);
        }
        let pid = self.pid.fetch_add(1, Ordering::SeqCst) + 1;
        let pty = FakePty::new(
            pid,
            options.cols,
            options.rows,
            !self.keeps_running_on_hup.load(Ordering::SeqCst),
        );
        lock(&self.spawned).push(Spawned {
            shell: shell.clone(),
            cwd: options.cwd.clone(),
            env: options.env.clone(),
            pty: Arc::clone(&pty),
        });
        Ok(Box::new(FakePtyHandle(pty)))
    }
}

// --- sessions ---------------------------------------------------------------------------------

struct NoopDisposer;

impl EngineDisposer for NoopDisposer {
    fn dispose(&self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Discovers the repositories at the given roots (each its own id, as TS `scenarioBuilder({
/// path, id: path })`) over one in-memory read model with a single commit.
struct Factory {
    infos: Vec<RepositoryInfo>,
    model: InMemoryReadModel,
}

fn info(root: &str) -> RepositoryInfo {
    let git_dir = format!("{root}/.git");
    RepositoryInfo {
        id: RepoId::parse(root).unwrap(),
        worktree: Some(RepoPath::parse(root).unwrap()),
        git_dir: RepoPath::parse(&git_dir).unwrap(),
        common_dir: RepoPath::parse(&git_dir).unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

impl EngineFactory for Factory {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let path = path.to_string_lossy().into_owned();
        let found = self
            .infos
            .iter()
            .find(|i| i.worktree.as_ref().is_some_and(|w| w.as_str() == path))
            .cloned()
            .ok_or_else(|| fake_error(ErrorCode::NotARepository, "test.notARepository"));
        Box::pin(std::future::ready(found))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        let engine = GitEngine::new(self.model.engine(), Arc::new(NoopDisposer));
        Box::pin(std::future::ready(Ok(engine)))
    }
}

/// A repository registry over fakes whose sessions are real (TS `createTestSession`).
pub(crate) struct Repos {
    pub(crate) registry: Arc<RepositoryRegistry>,
}

impl Repos {
    /// Repositories rooted at `roots`.
    pub(crate) fn new(roots: &[&str]) -> Self {
        let clock = FakeClock::new();
        let fs = Arc::new(InMemoryFileSystem::with_options(
            InMemoryFileSystemOptions {
                windows: false,
                clock: Some(Arc::new(clock.clone())),
            },
        ));
        for root in roots {
            fs.seed([
                (
                    format!("{root}/.git/HEAD"),
                    "ref: refs/heads/main\n".to_owned(),
                ),
                (format!("{root}/.git/config"), "[core]\n".to_owned()),
                (
                    format!("{root}/.git/refs/heads/main"),
                    format!("{}\n", "a".repeat(40)),
                ),
            ]);
        }
        let data = ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "a\n")]))
            .build();
        let factory = Arc::new(Factory {
            infos: roots.iter().map(|r| info(r)).collect(),
            model: InMemoryReadModel::new(&data),
        });
        let governor = Arc::new(ResourceGovernor::new(
            ResourceGovernorOptions {
                total_bytes: 1_000_000,
                max_cat_file_processes: 4,
                background_after: Duration::from_secs(60),
            },
            Arc::new(clock.clone()),
        ));
        let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
            engine_factory: factory as Arc<dyn EngineFactory>,
            watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
            fs: fs as Arc<dyn FileSystemPort>,
            clock: Arc::new(clock),
            metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
            governor,
            refresh: RefreshSchedulerOptions {
                idle_refresh_index: Some(Duration::ZERO),
                ..RefreshSchedulerOptions::default()
            },
        }));
        Self { registry }
    }

    /// Opens the repository at `root`.
    pub(crate) async fn open(&self, root: &str) -> Arc<RepositorySession> {
        self.registry
            .open(
                Path::new(root),
                OpenOptions::default(),
                &CallOptions::default(),
            )
            .await
            .unwrap_or_else(|e| panic!("open {root} failed: {:?}", e.code()))
    }
}

/// Runs a test body to completion on this thread.
pub(crate) fn run<F: Future<Output = ()>>(body: F) {
    smol::block_on(body);
}
