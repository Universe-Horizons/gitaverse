//! Unit-test stacks (port of `remote/__fixtures__/fake-stack.ts`): the remote engine over a
//! scripted `FakeProcessSpawner` or a `ControllableProcessSpawner`, an in-memory file system and
//! a manual clock.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::{or, poll_once};
use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_git_exec::{
    ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, ProcessScheduler,
    ProcessSchedulerOptions, StderrClassifier, capabilities_for, parse_git_version,
};
use gitaverse_git_write::test_support::{FakePools, fake_repo, sha, strip_argv_prefix};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, NoopMetrics, Result};
use gitaverse_ports::{
    AskpassSession, NetworkOperation, Platform, ProcessSpawnerPort, ProgressEvent, RemotePort,
};
use gitaverse_testing::process::{
    ControllableProcess, ControllableProcessSpawner, FakeProcessSpawner,
};
use gitaverse_testing::{
    FakeClock, InMemoryFileSystem, InMemoryFileSystemOptions, RecordingLogger,
};

use crate::{GitCliRemoteEngineDeps, create_git_cli_remote_engine};

pub(crate) fn oid_a() -> Oid {
    sha('a')
}

pub(crate) fn oid_b() -> Oid {
    sha('b')
}

pub(crate) fn oid_c() -> Oid {
    sha('c')
}

type DepsEdit = Box<dyn FnOnce(&mut GitCliRemoteEngineDeps)>;

/// Options of the stacks.
pub(crate) struct StackOptions {
    pub(crate) platform: Platform,
    pub(crate) bare: bool,
    pub(crate) version: &'static str,
    pub(crate) deps: Option<DepsEdit>,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            platform: Platform::Linux,
            bare: false,
            version: "2.43.0",
            deps: None,
        }
    }
}

impl StackOptions {
    pub(crate) fn platform(platform: Platform) -> Self {
        Self {
            platform,
            ..Self::default()
        }
    }

    pub(crate) fn deps(edit: impl FnOnce(&mut GitCliRemoteEngineDeps) + 'static) -> Self {
        Self {
            deps: Some(Box::new(edit)),
            ..Self::default()
        }
    }
}

/// The remote engine over spawner `S`, and the fakes for scripting and assertions.
pub(crate) struct Stack<S> {
    pub(crate) spawner: S,
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) logger: RecordingLogger,
    pub(crate) pools: FakePools,
    pub(crate) remote: Arc<dyn RemotePort>,
    pub(crate) repo: RepositoryInfo,
}

fn build<S: ProcessSpawnerPort + Clone + 'static>(
    o: StackOptions,
    make_spawner: impl FnOnce(Arc<FakeClock>) -> S,
) -> Stack<S> {
    let clock = Arc::new(FakeClock::new());
    let spawner = make_spawner(Arc::clone(&clock));
    let fs = Arc::new(InMemoryFileSystem::with_options(
        InMemoryFileSystemOptions {
            windows: o.platform == Platform::Win32,
            clock: Some(clock.clone()),
        },
    ));
    let logger = RecordingLogger::new();
    let pools = FakePools::new();
    let version = parse_git_version(&format!("git version {}", o.version)).expect("a version");
    let executable = PathBuf::from(if o.platform == Platform::Win32 {
        "C:\\Git\\cmd\\git.exe"
    } else {
        "/usr/bin/git"
    });
    let installation = GitInstallation {
        executable: executable.clone(),
        capabilities: capabilities_for(&version, executable, o.platform),
        version,
        env: BTreeMap::from([
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("HOME".to_owned(), "/home/test".to_owned()),
            ("GIT_ASKPASS".to_owned(), "/usr/bin/user-askpass".to_owned()),
        ]),
        platform: o.platform,
        env_policy: EnvPolicy::default(),
    };
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: 4,
        reserved_interactive: 1,
        per_repo_max: 4,
        clock: clock.clone(),
        metrics: Arc::new(NoopMetrics),
        aging: None,
        class_max: ClassMax::default(),
    })
    .expect("valid scheduler options");
    let executor = GitExecutor::new(GitExecutorDeps {
        spawner: Arc::new(spawner.clone()),
        scheduler,
        clock: clock.clone(),
        metrics: Arc::new(NoopMetrics),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::ZERO),
        exit_grace: Some(Duration::ZERO),
    });
    let mut deps = GitCliRemoteEngineDeps::new(
        installation,
        Arc::new(executor),
        fs.clone(),
        clock.clone(),
        Arc::new(pools.clone()),
    );
    if let Some(edit) = o.deps {
        edit(&mut deps);
    }
    let engine = create_git_cli_remote_engine(deps);
    let repo = fake_repo(o.platform, o.bare);
    fs.seed_dir(repo.git_dir.as_str());
    Stack {
        spawner,
        clock,
        fs,
        logger,
        pools,
        remote: engine.remote,
        repo,
    }
}

/// The remote engine over a scripted `FakeProcessSpawner`.
pub(crate) type FakeStack = Stack<FakeProcessSpawner>;

pub(crate) fn fake_stack() -> FakeStack {
    fake_stack_with(StackOptions::default())
}

pub(crate) fn fake_stack_with(o: StackOptions) -> FakeStack {
    build(o, |clock| FakeProcessSpawner::with_clock(clock))
}

impl FakeStack {
    /// Argument lists after the fixed prefix, one per spawn.
    pub(crate) fn argvs(&self) -> Vec<Vec<String>> {
        self.spawner
            .argvs()
            .iter()
            .map(|a| strip_argv_prefix(a))
            .collect()
    }

    pub(crate) fn calls_len(&self) -> usize {
        self.spawner.calls().len()
    }

    /// Stdin of spawn `i` as text.
    pub(crate) fn stdin_of(&self, i: usize) -> String {
        let call = self.spawner.calls().get(i).cloned().expect("a spawn");
        String::from_utf8_lossy(&call.stdin()).into_owned()
    }

    /// Environment of spawn `i`.
    pub(crate) fn env_of(&self, i: usize) -> BTreeMap<String, String> {
        self.spawner
            .calls()
            .get(i)
            .expect("a spawn")
            .spec
            .env
            .clone()
    }

    /// Working directory of spawn `i`.
    pub(crate) fn cwd_of(&self, i: usize) -> Option<String> {
        self.spawner
            .calls()
            .get(i)
            .expect("a spawn")
            .spec
            .cwd
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    }
}

/// The remote engine over a `ControllableProcessSpawner` (races, kills, watchdog).
pub(crate) type ControllableStack = Stack<ControllableProcessSpawner>;

pub(crate) fn controllable_stack() -> ControllableStack {
    controllable_stack_with(StackOptions::default())
}

pub(crate) fn controllable_stack_with(o: StackOptions) -> ControllableStack {
    build(o, |_| ControllableProcessSpawner::exiting_on_kill())
}

impl ControllableStack {
    /// The next spawned process, driving `fut` (the operation) until it spawns one.
    pub(crate) fn next_process<T>(&self, fut: &mut BoxFuture<'static, T>) -> ControllableProcess {
        let next = self.spawner.next();
        run(or(next, async {
            fut.await;
            panic!("the operation finished before spawning another process");
        }))
    }
}

/// Runs a future to completion on this thread.
pub(crate) fn run<F: Future>(f: F) -> F::Output {
    smol::block_on(f)
}

/// Polls `fut` a few times without waiting (TS `flush()`: lets pending work advance).
pub(crate) fn flush<T>(fut: &mut BoxFuture<'static, T>) -> Option<T> {
    for _ in 0..20 {
        if let Some(out) = run(poll_once(&mut *fut)) {
            return Some(out);
        }
    }
    None
}

/// Unwraps an `Ok` or fails the test with the error.
pub(crate) fn unwrap<T>(r: Result<T>) -> T {
    gitaverse_git_write::test_support::unwrap(r)
}

/// Asserts an `Err` with `code` and returns the error.
pub(crate) fn expect_err<T>(r: Result<T>, code: ErrorCode) -> AppError {
    match r {
        Ok(_) => panic!("expected Err {code:?}, got Ok"),
        Err(e) => {
            assert_eq!(e.code(), code, "{:?}", e.details());
            e
        }
    }
}

/// `details.reason` (`None` when absent).
pub(crate) fn reason(e: &AppError) -> Option<String> {
    e.details()
        .get("reason")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// Collects every event of an operation, then its result.
pub(crate) fn drain<R: Send + 'static>(op: NetworkOperation<R>) -> (Vec<ProgressEvent>, Result<R>) {
    use futures_lite::StreamExt;
    let NetworkOperation { progress, result } = op;
    run(async move {
        let events: Vec<ProgressEvent> = progress.collect().await;
        (events, result.await)
    })
}

/// The argv of a controllable process after the fixed prefix.
pub(crate) fn tail(p: &ControllableProcess) -> Vec<String> {
    strip_argv_prefix(&p.spec().args)
}

/// An askpass session with a fixed environment and a settable pending count (the TS
/// `{ env, pending }` object literal).
#[derive(Debug, Default)]
pub(crate) struct FakeSession {
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) pending: Mutex<usize>,
}

impl FakeSession {
    pub(crate) fn new(env: &[(&str, &str)], pending: usize) -> Arc<Self> {
        Arc::new(Self {
            env: env
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            pending: Mutex::new(pending),
        })
    }

    pub(crate) fn set_pending(&self, n: usize) {
        *self.pending.lock().unwrap() = n;
    }
}

impl AskpassSession for FakeSession {
    fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    fn pending(&self) -> usize {
        *self.pending.lock().unwrap()
    }
}
