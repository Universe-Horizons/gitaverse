//! Real-OS test doubles and fixtures for the real-git suites (port of
//! `src/__fixtures__/real-spawner.ts`, `real-os.ts` and `int-stack.ts`). The real OS ports and
//! the repository builder come from `gitaverse-git-fixtures` (`real_os`, `RepoFixture`), the
//! shared homes of rust-port-plan.md §4; this module adds the executor stack and a thin
//! [`Repo`] wrapper whose helpers panic on failure, as the TS suites' `repo.git` does.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_git_exec::{
    ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, GitLocator, GitLocatorDeps,
    ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
};
pub use gitaverse_git_fixtures::real_os::{
    RealClock, RealEnv, RealFileSystem as RealFs, RealProcessSpawner,
};
use gitaverse_git_fixtures::{CommitOptions, InitOptions, RepoFixtureBuilder};
use gitaverse_git_fixtures::{GitCallOptions, RepoFixture};
use gitaverse_kernel::{CallOptions, NoopMetrics};
use gitaverse_test_support::git_env::{GitRun, IsolatedGitEnv};

/// Whether process `pid` is still alive.
#[cfg(unix)]
pub fn is_alive(pid: i32) -> bool {
    u32::try_from(pid).is_ok_and(gitaverse_git_fixtures::real_os::is_alive)
}

/// Polls `check` every 20 ms until it holds or `timeout` passes.
pub fn eventually(timeout: Duration, mut check: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if check() {
            return true;
        }
        if start.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---- IntStack ----

/// The real-git stack: a located installation and an executor around it.
pub struct IntStack {
    pub installation: GitInstallation,
    pub locator: GitLocator,
    pub executor: GitExecutor,
    pub scheduler: ProcessScheduler,
    pub spawner: RealProcessSpawner,
    pub clock: RealClock,
}

pub fn locator_for(vars: BTreeMap<String, String>, policy: EnvPolicy) -> GitLocator {
    let clock = RealClock::new();
    GitLocator::new(GitLocatorDeps {
        env: Arc::new(RealEnv::new(vars)),
        fs: Arc::new(RealFs),
        spawner: Arc::new(RealProcessSpawner::with_clock(&clock)),
        env_policy: policy,
    })
}

/// The fixture environment's git program, when it is an absolute path.
pub fn preferred_git(env: &IsolatedGitEnv) -> Option<String> {
    let git = PathBuf::from(env.git_program());
    git.is_absolute()
        .then(|| git.to_string_lossy().into_owned())
}

/// Locates the fixture environment's git and wires a real executor around it.
pub fn int_stack(env: &IsolatedGitEnv, extra_vars: &[(&str, &str)]) -> IntStack {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let mut vars = env.env().clone();
    for (k, v) in extra_vars {
        vars.insert((*k).to_owned(), (*v).to_owned());
    }
    let locator = GitLocator::new(GitLocatorDeps {
        env: Arc::new(RealEnv::new(vars)),
        fs: Arc::new(RealFs),
        spawner: Arc::new(spawner.clone()),
        env_policy: EnvPolicy::default(),
    });
    let preferred = preferred_git(env);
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
        scheduler: scheduler.clone(),
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(NoopMetrics),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::from_millis(20)),
        exit_grace: None,
    });
    IntStack {
        installation,
        locator,
        executor,
        scheduler,
        spawner,
        clock,
    }
}

// ---- Repo fixtures ----

/// A `RepoFixture` repository with panicking helpers (the TS suites' `repo.git`).
pub struct Repo {
    pub inner: gitaverse_git_fixtures::Repo,
}

/// Files of one commit, as `CommitOptions`.
pub fn files(entries: &[(&str, &[u8])]) -> CommitOptions {
    entries
        .iter()
        .fold(CommitOptions::default(), |o, (path, content)| {
            o.file(*path, *content)
        })
}

impl Repo {
    /// Builds `recipe` on a fresh SHA-1 repository in `env`.
    pub fn build(
        env: &IsolatedGitEnv,
        recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
    ) -> Self {
        Self {
            inner: recipe(RepoFixture::in_env(env))
                .build()
                .expect("the fixture builds"),
        }
    }

    /// Builds `recipe` on a fresh repository of `format`.
    pub fn build_with_format(
        env: &IsolatedGitEnv,
        format: ObjectFormat,
        recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
    ) -> Self {
        Self::build(env, |b| {
            recipe(b.init(InitOptions {
                object_format: Some(format),
                ..InitOptions::default()
            }))
        })
    }

    /// The worktree.
    pub fn path(&self) -> &Path {
        self.inner.path()
    }

    /// The git directory.
    pub fn git_dir(&self) -> PathBuf {
        self.inner.git_dir().to_path_buf()
    }

    /// The object format.
    pub fn object_format(&self) -> ObjectFormat {
        self.inner.object_format()
    }

    /// Runs git in the repository; panics when it fails.
    pub fn git(&self, args: &[&str]) -> GitRun {
        self.inner.git(args).expect("fixture git")
    }

    /// Runs git in the repository; any exit status is returned.
    pub fn git_any(&self, args: &[&str]) -> GitRun {
        self.inner
            .git_with(args, &GitCallOptions::expect_fail())
            .expect("fixture git spawns")
    }

    /// Writes a worktree file (not staged).
    pub fn write(&self, rel: &str, content: impl AsRef<[u8]>) -> &Self {
        self.inner.write_file(rel, content).expect("fixture file");
        self
    }

    /// The commit labelled `label`.
    pub fn oid(&self, label: &str) -> String {
        self.inner.oid(label).to_owned()
    }

    /// The bare repository behind remote `name`.
    pub fn remote(&self, name: &str) -> PathBuf {
        self.inner.remotes()[name].clone()
    }

    /// `RepositoryInfo` of the repository (non-bare, its own common directory).
    pub fn info(&self, id: &str) -> RepositoryInfo {
        let git_dir = self.git_dir().to_string_lossy().into_owned();
        RepositoryInfo {
            id: RepoId::parse(id).expect("repo id"),
            worktree: Some(RepoPath::parse(&self.path().to_string_lossy()).expect("worktree")),
            git_dir: RepoPath::parse(&git_dir).expect("git dir"),
            common_dir: RepoPath::parse(&git_dir).expect("common dir"),
            is_bare: false,
            is_shallow: false,
            object_format: self.object_format(),
        }
    }
}
