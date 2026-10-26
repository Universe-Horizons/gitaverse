//! The real-git stack of the remote engine's integration and contract tests (port of
//! `remote/__fixtures__/int-stack.ts`): the test-only real OS ports of `gitaverse-git-fixtures`
//! (no shell, process-group kill) under the fixture's isolated environment, plus the local
//! servers of `servers.ts`.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]

pub mod servers;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_exec::{
    ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, GitLocator, GitLocatorDeps,
    ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
};
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{GitCallOptions, IsolatedGitEnv, Repo};
use gitaverse_git_remote::{GitCliRemoteEngineDeps, TaskSpawner, create_git_cli_remote_engine};
use gitaverse_git_write::PoolRegistry;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, NoopMetrics, Result};
use gitaverse_ports::{NetworkOperation, ProgressEvent, RemotePort};
use gitaverse_testing::RecordingLogger;

/// Records which repositories had their pools closed.
#[derive(Debug, Clone, Default)]
pub struct RecordingPools {
    pub disposed: Arc<Mutex<Vec<String>>>,
}

impl RecordingPools {
    pub fn disposed(&self) -> Vec<String> {
        self.disposed.lock().unwrap().clone()
    }
}

impl PoolRegistry for RecordingPools {
    fn dispose_for<'a>(&'a self, repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        self.disposed
            .lock()
            .unwrap()
            .push(repo.id.as_str().to_owned());
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The real remote engine and the real OS ports around it.
pub struct IntStack {
    pub installation: GitInstallation,
    pub clock: RealClock,
    pub logger: RecordingLogger,
    pub pools: RecordingPools,
    pub remote: Arc<dyn RemotePort>,
}

/// Locates the fixture environment's git and wires a real remote engine around it.
pub fn int_stack(env: &IsolatedGitEnv) -> IntStack {
    int_stack_with(env, |_| {})
}

/// [`int_stack`] with dependencies edited by `edit`.
pub fn int_stack_with(
    env: &IsolatedGitEnv,
    edit: impl FnOnce(&mut GitCliRemoteEngineDeps),
) -> IntStack {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let locator = GitLocator::new(GitLocatorDeps {
        env: Arc::new(RealEnv::new(env.env().clone())),
        fs: Arc::new(RealFileSystem),
        spawner: Arc::new(spawner.clone()),
        env_policy: EnvPolicy::default(),
    });
    let git = Path::new(env.git_program());
    let preferred = git
        .is_absolute()
        .then(|| git.to_string_lossy().into_owned());
    let installation =
        smol::block_on(locator.locate(preferred.as_deref(), &CallOptions::default()))
            .expect("git located");
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: 4,
        reserved_interactive: 1,
        per_repo_max: 4,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(NoopMetrics),
        aging: None,
        class_max: ClassMax::default(),
    })
    .expect("valid scheduler options");
    let executor = GitExecutor::new(GitExecutorDeps {
        spawner: Arc::new(spawner),
        scheduler,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(NoopMetrics),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::from_millis(20)),
        exit_grace: None,
    });
    let pools = RecordingPools::default();
    let mut deps = GitCliRemoteEngineDeps::new(
        installation.clone(),
        Arc::new(executor),
        Arc::new(RealFileSystem),
        Arc::new(clock.clone()),
        Arc::new(pools.clone()),
    );
    edit(&mut deps);
    let engine = create_git_cli_remote_engine(deps);
    IntStack {
        installation,
        clock,
        logger: RecordingLogger::new(),
        pools,
        remote: engine.remote,
    }
}

/// `RepositoryInfo` of a fixture repository (TS `infoOf`).
pub fn info_of(repo: &Repo, id: &str) -> RepositoryInfo {
    info_at(
        repo.path(),
        repo.git_dir(),
        repo.common_dir(),
        repo,
        id,
        !repo.is_bare(),
    )
}

/// `RepositoryInfo` of another repository (a clone) with the fixture's object format.
pub fn info_of_clone(dest: &Path, repo: &Repo, id: &str) -> RepositoryInfo {
    let git_dir = dest.join(".git");
    info_at(dest, &git_dir, &git_dir, repo, id, true)
}

fn info_at(
    path: &Path,
    git_dir: &Path,
    common_dir: &Path,
    repo: &Repo,
    id: &str,
    worktree: bool,
) -> RepositoryInfo {
    let id: String = id
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    gitaverse_git_write::test_support::repo_info(
        &id,
        worktree.then_some(path),
        git_dir,
        common_dir,
        repo.object_format(),
    )
}

/// Trimmed stdout of a fixture git call (in `cwd` when given).
pub fn git_text(repo: &Repo, args: &[&str], cwd: Option<&Path>) -> String {
    let o = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
    let r = repo.git_with(args, &o).expect("fixture git");
    String::from_utf8_lossy(&r.stdout).trim().to_owned()
}

/// Runs a fixture git command that must succeed (in `cwd` when given).
pub fn git_ok(repo: &Repo, args: &[&str], cwd: Option<&Path>) {
    let o = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
    repo.git_with(args, &o).expect("fixture git");
}

/// The bare `origin` of a fixture repository.
pub fn origin_of(repo: &Repo) -> String {
    repo.remotes()
        .get("origin")
        .expect("an origin remote")
        .to_string_lossy()
        .into_owned()
}

/// `<repo path><suffix>` (a sibling of the fixture repository).
pub fn sibling(repo: &Repo, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", repo.path().display()))
}

/// The directory holding the fixture repository.
pub fn parent_of(repo: &Repo) -> PathBuf {
    repo.path().parent().expect("a parent").to_path_buf()
}

/// Runs a future to completion on this thread.
pub fn run<F: Future>(f: F) -> F::Output {
    smol::block_on(f)
}

/// Collects every event of an operation, then its result.
pub fn drain<R: Send + 'static>(op: NetworkOperation<R>) -> (Vec<ProgressEvent>, Result<R>) {
    use futures_lite::StreamExt;
    let NetworkOperation { progress, result } = op;
    run(async move {
        let events: Vec<ProgressEvent> = progress.collect().await;
        (events, result.await)
    })
}

/// Unwraps an `Ok` or fails the test with the error.
pub fn unwrap<T>(r: Result<T>) -> T {
    gitaverse_git_write::test_support::unwrap(r)
}

/// Asserts an `Err` with `code` and returns the error.
pub fn expect_err<T>(r: Result<T>, code: ErrorCode) -> AppError {
    match r {
        Ok(_) => panic!("expected Err {code:?}, got Ok"),
        Err(e) => {
            assert_eq!(
                e.code(),
                code,
                "{:?} {:?}",
                e.message().fallback,
                e.details()
            );
            e
        }
    }
}

/// `details.reason` of an error.
pub fn reason(e: &AppError) -> Option<String> {
    e.details()
        .get("reason")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

pub fn o() -> CallOptions {
    CallOptions::default()
}

/// Runs each spawned future on its own thread (with `logger` as its log subscriber).
pub fn thread_spawner(logger: &RecordingLogger) -> TaskSpawner {
    let subscriber = logger.subscriber();
    Arc::new(move |f| {
        let subscriber = subscriber.clone();
        std::thread::spawn(move || {
            tracing::subscriber::with_default(subscriber, || futures_lite::future::block_on(f));
        });
    })
}

/// Environment variables as a map.
pub fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// Makes a file executable (POSIX) — a no-op elsewhere.
pub fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(path).expect("metadata").permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(path, perm).expect("chmod");
    }
    #[cfg(not(unix))]
    let _ = path;
}
