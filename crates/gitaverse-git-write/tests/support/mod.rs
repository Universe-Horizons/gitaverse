//! Real-git stack and contract helpers of the write engine's integration and contract tests
//! (port of `write/__fixtures__/int-stack.ts` and `contract-support.ts`). Suites see only the
//! port under test, the repository info and the fixture repository (ground truth through real
//! git); nothing here knows the implementation.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_domain::{Oid, RefName, RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_exec::{
    ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, GitLocator, GitLocatorDeps,
    ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
};
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{FixtureEnv, GitCallOptions, IsolatedGitEnv, Repo, ScenarioName};
use gitaverse_git_write::{GitCliWriteEngineDeps, PoolRegistry, create_git_cli_write_engine};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, NoopMetrics, Result};
use gitaverse_ports::{Pathspec, WriteEngine};
use gitaverse_testing::contract::{ContractScenarioName, ContractSubject};

/// A pool registry that records which repositories were disposed.
#[derive(Debug, Clone, Default)]
pub struct RecordingPools {
    pub disposed: Arc<Mutex<Vec<String>>>,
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

/// The real write engine and the real OS ports around it.
pub struct IntStack {
    pub installation: GitInstallation,
    pub spawner: RealProcessSpawner,
    pub pools: RecordingPools,
    pub engine: WriteEngine,
}

/// Locates the fixture environment's git and wires a real write engine around it.
pub fn int_stack(env: &IsolatedGitEnv) -> IntStack {
    int_stack_with(env.env(), Path::new(env.git_program()))
}

/// [`int_stack`] from an environment's variables and git program.
pub fn int_stack_with(vars: &BTreeMap<String, String>, git: &Path) -> IntStack {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let locator = GitLocator::new(GitLocatorDeps {
        env: Arc::new(RealEnv::new(vars.clone())),
        fs: Arc::new(RealFileSystem),
        spawner: Arc::new(spawner.clone()),
        env_policy: EnvPolicy::default(),
    });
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
        spawner: Arc::new(spawner.clone()),
        scheduler,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(NoopMetrics),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::from_millis(20)),
        exit_grace: None,
    });
    let pools = RecordingPools::default();
    let engine = create_git_cli_write_engine(GitCliWriteEngineDeps {
        installation: installation.clone(),
        executor: Arc::new(executor),
        fs: Arc::new(RealFileSystem),
        clock: Arc::new(clock),
        pools: Arc::new(pools.clone()),
    });
    IntStack {
        installation,
        spawner,
        pools,
        engine,
    }
}

/// `RepositoryInfo` of a fixture repository.
pub fn info_of(repo: &Repo, id: &str) -> RepositoryInfo {
    let id: String = id
        .chars()
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .collect();
    gitaverse_git_write::test_support::repo_info(
        &id,
        (!repo.is_bare()).then(|| repo.path()),
        repo.git_dir(),
        repo.common_dir(),
        repo.object_format(),
    )
}

/// The scenario's ground truth: the fixture repository and the environment it lives in.
pub struct WriteFixture {
    pub repo: Repo,
    pub env: FixtureEnv,
}

impl std::fmt::Debug for WriteFixture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteFixture")
            .field("repo", &self.repo)
            .finish_non_exhaustive()
    }
}

/// What every write binding's factory returns (TS `WriteSubject<P>`).
pub type WriteSubject<P> = ContractSubject<Arc<P>, WriteFixture>;

type Factory<P> =
    Box<dyn Fn(ContractScenarioName) -> Pin<Box<dyn Future<Output = WriteSubject<P>>>>>;

/// A binding factory over a fresh isolated environment and real-git engine (one per test):
/// each subject is the scenario built in that environment, with the port `select` picks.
pub fn maker<P: ?Sized + 'static>(select: fn(&WriteEngine) -> Arc<P>) -> Factory<P> {
    let env = Rc::new(IsolatedGitEnv::new());
    let stack = Rc::new(int_stack(&env));
    Box::new(move |scenario| {
        let env = Rc::clone(&env);
        let port = select(&stack.engine);
        Box::pin(async move {
            let name = ScenarioName::from_str(scenario.as_str()).expect("a fixture scenario");
            let repo = name.build(&*env).expect("the scenario builds");
            let info = info_of(
                &repo,
                &format!("{}-{}", scenario.as_str(), repo.path().display()),
            );
            ContractSubject::new(
                port,
                info,
                WriteFixture {
                    repo,
                    env: FixtureEnv::from(&*env),
                },
            )
        })
    })
}

/// Unwraps an `Ok` or fails the test with the error.
pub fn unwrap<T>(r: Result<T>) -> T {
    gitaverse_git_write::test_support::unwrap(r)
}

/// Asserts an `Err` with `code` and returns the error.
pub fn expect_err<T: std::fmt::Debug>(r: Result<T>, code: ErrorCode) -> AppError {
    match r {
        Ok(v) => panic!("expected Err {code:?}, got Ok {v:?}"),
        Err(e) => {
            assert_eq!(e.code(), code, "{:?}", e.details());
            e
        }
    }
}

/// Trimmed stdout of a fixture git call.
pub fn git(repo: &Repo, args: &[&str]) -> String {
    git_raw(repo, args).trim().to_owned()
}

/// Raw stdout of a fixture git call (not trimmed).
pub fn git_raw(repo: &Repo, args: &[&str]) -> String {
    String::from_utf8_lossy(&repo.git(args).expect("fixture git").stdout).into_owned()
}

/// A fixture git call that may fail.
pub fn git_maybe(repo: &Repo, args: &[&str]) -> gitaverse_git_fixtures::GitCallResult {
    repo.git_with(args, &GitCallOptions::expect_fail())
        .expect("fixture git spawns")
}

fn nul_list(out: &str) -> Vec<String> {
    out.split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `git status --porcelain=v1 -z` entries as `XY path`.
pub fn status(repo: &Repo) -> Vec<String> {
    nul_list(&git_raw(
        repo,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    ))
}

/// Paths in the index that differ from HEAD.
pub fn staged_paths(repo: &Repo) -> Vec<String> {
    nul_list(&git_raw(repo, &["diff", "--cached", "--name-only", "-z"]))
}

/// Paths whose worktree content differs from the index.
pub fn unstaged_paths(repo: &Repo) -> Vec<String> {
    nul_list(&git_raw(repo, &["diff", "--name-only", "-z"]))
}

/// Reads a worktree file as text (`None` when missing).
pub fn read_worktree(repo: &Repo, rel: &str) -> Option<String> {
    std::fs::read(repo.path().join(rel))
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Value of a ref, or `None`.
pub fn ref_value(repo: &Repo, name: &str) -> Option<String> {
    let r = git_maybe(repo, &["rev-parse", "-q", "--verify", name]);
    (r.code == 0).then(|| String::from_utf8_lossy(&r.stdout).trim().to_owned())
}

/// Writes a worktree file.
pub fn write(repo: &Repo, rel: &str, content: &str) {
    repo.write_file(rel, content)
        .expect("write a worktree file");
}

/// Runs a fixture git command that must succeed.
pub fn run_git(repo: &Repo, args: &[&str]) {
    repo.git(args).expect("fixture git");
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

/// Sets the permission bits of a file (POSIX) — a no-op elsewhere.
pub fn chmod(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(path).expect("metadata").permissions();
        perm.set_mode(mode);
        std::fs::set_permissions(path, perm).expect("chmod");
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

pub fn r(s: &str) -> RefName {
    RefName::parse(s).expect("a ref name")
}

pub fn rev(s: &str) -> Revspec {
    Revspec::parse(s).expect("a revision")
}

pub fn oid(s: &str) -> Oid {
    Oid::parse(s).expect("an object id")
}

pub fn spec(path: &str) -> Pathspec {
    Pathspec::new(path)
}

pub fn rel(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).expect("a relative path")
}

pub fn o() -> CallOptions {
    CallOptions::default()
}

/// Joins path parts like Node's `join` for the test host.
pub fn join(base: &Path, parts: &[&str]) -> PathBuf {
    parts
        .iter()
        .fold(base.to_path_buf(), |p, part| p.join(part))
}
