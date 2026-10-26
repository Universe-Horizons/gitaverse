//! Real-git stack and conflict scenarios of the rewrite engine's integration tests (port of
//! `rewrite/__fixtures__/int-stack.ts` and `conflict-scenarios.ts`). Every test builds its own
//! isolated environment and engine.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_domain::{Oid, RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_exec::{
    CatFileBatchPool, CatFileBatchPoolOptions, ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps,
    GitInstallation, GitLocator, GitLocatorDeps, GitRunner, ProcessScheduler,
    ProcessSchedulerOptions, StderrClassifier,
};
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, GitCallOptions, IsolatedGitEnv, Repo,
    RepoFixture, RepoFixtureBuilder,
};
use gitaverse_git_read::{ObjectPool, PoolFactory};
use gitaverse_git_rewrite::{
    GitCliRewriteEngineDeps, RewriteEngine, create_git_cli_rewrite_engine,
};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, NoopMetrics, Result, TimerSource};

/// The real rewrite engine and the real OS ports around it (TS `RewriteIntStack`).
pub struct IntStack {
    pub installation: GitInstallation,
    pub executor: GitExecutor,
    pub spawner: RealProcessSpawner,
    pub clock: RealClock,
    pub engine: RewriteEngine,
    /// Pools created so far (one per worktree).
    pub pools: Arc<Mutex<Vec<Arc<CatFileBatchPool>>>>,
}

impl Drop for IntStack {
    fn drop(&mut self) {
        smol::block_on(self.engine.dispose());
    }
}

/// A pool factory over `executor` (TS `new CatFileBatchPool(executor, repo, {...})`).
pub fn pool_factory(
    executor: &GitExecutor,
    installation: &GitInstallation,
    clock: &RealClock,
    pools: &Arc<Mutex<Vec<Arc<CatFileBatchPool>>>>,
    max: usize,
    idle: Duration,
    inline_max_bytes: u64,
) -> PoolFactory {
    let runner: Arc<dyn GitRunner> = Arc::new(executor.clone());
    let installation = installation.clone();
    let clock: Arc<dyn TimerSource> = Arc::new(clock.clone());
    let pools = Arc::clone(pools);
    Arc::new(move |repo: &RepositoryInfo| {
        let pool = Arc::new(
            CatFileBatchPool::new(
                Arc::clone(&runner),
                repo,
                CatFileBatchPoolOptions {
                    max,
                    idle,
                    inline_max_bytes,
                    installation: installation.clone(),
                    clock: Arc::clone(&clock),
                    max_body_bytes: None,
                },
            )
            .expect("valid pool options"),
        );
        pools.lock().unwrap().push(Arc::clone(&pool));
        pool as Arc<dyn ObjectPool>
    })
}

/// Locates the fixture environment's git and wires a real rewrite engine around it, with the
/// real spawner for merge tools.
pub fn int_stack(env: &IsolatedGitEnv) -> IntStack {
    int_stack_with(env, true)
}

/// [`int_stack`], optionally without a merge-tool spawner.
pub fn int_stack_with(env: &IsolatedGitEnv, with_spawner: bool) -> IntStack {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let vars: BTreeMap<String, String> = env.env().clone();
    let locator = GitLocator::new(GitLocatorDeps {
        env: Arc::new(RealEnv::new(vars)),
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
        max_concurrent: 6,
        reserved_interactive: 1,
        per_repo_max: 6,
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
    let pools = Arc::new(Mutex::new(Vec::new()));
    let engine = create_git_cli_rewrite_engine(GitCliRewriteEngineDeps {
        installation: installation.clone(),
        executor: Arc::new(executor.clone()),
        fs: Arc::new(RealFileSystem),
        clock: Arc::new(clock.clone()),
        pool: pool_factory(
            &executor,
            &installation,
            &clock,
            &pools,
            2,
            Duration::from_millis(200),
            1 << 20,
        ),
        spawner: with_spawner.then(|| Arc::new(spawner.clone()) as _),
    });
    IntStack {
        installation,
        executor,
        spawner,
        clock,
        engine,
        pools,
    }
}

/// `RepositoryInfo` of a fixture repository (TS `infoOf`).
pub fn info_of(repo: &Repo, id: &str) -> RepositoryInfo {
    let id: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    gitaverse_git_write::test_support::repo_info(
        &id,
        (!repo.is_bare()).then(|| repo.path()),
        repo.git_dir(),
        repo.common_dir(),
        repo.object_format(),
    )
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
            assert_eq!(e.code(), code, "{:?} {:?}", e.message(), e.details());
            e
        }
    }
}

/// `"ok"` or the error code's name.
pub fn code<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.code().as_str().to_owned(),
    }
}

/// `details.reason` of an error (`""` when absent).
pub fn reason(e: &AppError) -> String {
    e.details()
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned()
}

/// Trimmed stdout of a fixture git call (TS `gitText`).
pub fn git_text(repo: &Repo, args: &[&str]) -> String {
    String::from_utf8_lossy(&repo.git(args).expect("fixture git").stdout)
        .trim()
        .to_owned()
}

/// A fixture git call that is expected to fail (or may).
pub fn git_fail(repo: &Repo, args: &[&str]) {
    repo.git_with(args, &GitCallOptions::expect_fail())
        .expect("fixture git spawns");
}

/// Default call options.
pub fn o() -> CallOptions {
    CallOptions::default()
}

/// Runs a future on this thread.
pub fn run<F: Future>(f: F) -> F::Output {
    smol::block_on(f)
}

pub fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

pub fn rel(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

pub fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

// --- conflict scenarios (TS `__fixtures__/conflict-scenarios.ts`) -----------------------------

/// The conflict types the engine must handle (implementation-plan.md M-29). Every recipe
/// leaves `main` checked out, with labels `base`, `ours` and `theirs` (except `submodule`,
/// whose commits are made with plumbing).
pub const CONFLICT_SCENARIOS: [&str; 9] = [
    "content",
    "add-add",
    "delete-modify",
    "modify-delete",
    "rename-rename",
    "rename-delete",
    "binary",
    "submodule",
    "unicode-path",
];

/// The gitlink commits of the `submodule` scenario (base, ours, theirs).
pub const GITLINK_BASE: &str = "1111111111111111111111111111111111111111";
pub const GITLINK_OURS: &str = "2222222222222222222222222222222222222222";
pub const GITLINK_THEIRS: &str = "3333333333333333333333333333333333333333";

pub const TEXT: &str = "line 1\nline 2\nline 3\nline 4\nline 5\n";

fn binary(seed: usize) -> Vec<u8> {
    let mut out: Vec<u8> = (0..64)
        .map(|i| u8::try_from((i * 31 + seed) % 256).unwrap())
        .collect();
    out[3] = 0; // a NUL byte makes git treat it as binary
    out
}

fn files(list: &[(&str, &[u8])]) -> CommitOptions {
    CommitOptions::with_files(list.iter().map(|(p, c)| ((*p).to_owned(), c.to_vec())))
}

fn gitlink_commit(b: RepoFixtureBuilder, oid: &str, message: &str) -> RepoFixtureBuilder {
    b.exec([
        "update-index".to_owned(),
        "--add".to_owned(),
        "--cacheinfo".to_owned(),
        format!("160000,{oid},sub"),
    ])
    .exec(["commit", "-q", "-m", message])
}

/// Base commit, `theirs` branch, ours change on `main`, theirs change on `theirs`.
fn diverge(
    b: RepoFixtureBuilder,
    base: CommitOptions,
    ours: CommitOptions,
    theirs: CommitOptions,
) -> RepoFixtureBuilder {
    b.commit("root", files(&[("README.md", b"readme\n")]))
        .commit("base", base)
        .branch("theirs", BranchOptions::default())
        .commit("ours", ours)
        .checkout("theirs", CheckoutOptions::default())
        .commit("theirs", theirs)
        .checkout("main", CheckoutOptions::default())
}

/// Applies the conflict scenario `name` to `b`.
pub fn conflict_scenario(b: RepoFixtureBuilder, name: &str) -> RepoFixtureBuilder {
    let text = TEXT.as_bytes();
    let ours3 = TEXT.replace("line 3", "ours 3");
    let theirs3 = TEXT.replace("line 3", "theirs 3");
    let with_ours = format!("{TEXT}ours\n");
    let with_theirs = format!("{TEXT}theirs\n");
    match name {
        "content" => diverge(
            b,
            files(&[("f.txt", text)]),
            files(&[("f.txt", ours3.as_bytes())]),
            files(&[("f.txt", theirs3.as_bytes())]),
        ),
        "add-add" => diverge(
            b,
            files(&[("other.txt", b"o\n")]),
            files(&[("new.txt", b"ours\n")]),
            files(&[("new.txt", b"theirs\n")]),
        ),
        "delete-modify" => diverge(
            b,
            files(&[("f.txt", text)]),
            CommitOptions::default().remove("f.txt"),
            files(&[("f.txt", with_theirs.as_bytes())]),
        ),
        "modify-delete" => diverge(
            b,
            files(&[("f.txt", text)]),
            files(&[("f.txt", with_ours.as_bytes())]),
            CommitOptions::default().remove("f.txt"),
        ),
        "rename-rename" => diverge(
            b,
            files(&[("f.txt", text)]),
            files(&[("ours.txt", text)]).remove("f.txt"),
            files(&[("theirs.txt", text)]).remove("f.txt"),
        ),
        "rename-delete" => diverge(
            b,
            files(&[("f.txt", text)]),
            files(&[("moved.txt", text)]).remove("f.txt"),
            CommitOptions::default().remove("f.txt"),
        ),
        "binary" => diverge(
            b,
            files(&[("img.bin", &binary(1))]),
            files(&[("img.bin", &binary(2))]),
            files(&[("img.bin", &binary(3))]),
        ),
        "submodule" => {
            let with_root = b.commit("root", files(&[("README.md", b"readme\n")]));
            let base = gitlink_commit(with_root, GITLINK_BASE, "base")
                .branch("theirs", BranchOptions::default());
            let ours = gitlink_commit(base, GITLINK_OURS, "ours")
                .checkout("theirs", CheckoutOptions::default());
            gitlink_commit(ours, GITLINK_THEIRS, "theirs")
                .checkout("main", CheckoutOptions::default())
        }
        "unicode-path" => {
            let p = "dír/ñame with space.txt";
            diverge(
                b,
                files(&[(p, text)]),
                files(&[(p, TEXT.replace("line 2", "ours ✓").as_bytes())]),
                files(&[(p, TEXT.replace("line 2", "theirs ✗").as_bytes())]),
            )
        }
        other => panic!("unknown conflict scenario {other}"),
    }
}

/// Builds the conflict scenario `name` in `env`.
pub fn build_scenario(env: &IsolatedGitEnv, name: &str) -> Repo {
    conflict_scenario(RepoFixture::in_env(env), name)
        .build()
        .expect("the scenario builds")
}

/// Builds `recipe` in `env`.
pub fn build(
    env: &IsolatedGitEnv,
    recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> Repo {
    recipe(RepoFixture::in_env(env))
        .build()
        .expect("the fixture builds")
}
