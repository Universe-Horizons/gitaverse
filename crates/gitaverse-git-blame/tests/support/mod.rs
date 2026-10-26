//! Shared support of the real-git tests: the real-git stack (TS `intStack` of
//! `read/__fixtures__/int-stack.ts`, through `gitaverse_git_read::test_support::IntStack`), the
//! blame port over it and the per-test harness (port of `blame/__fixtures__/int.ts`).
//!
//! Every test builds its repositories in its own isolated environment (TypeScript shares one
//! environment per test file): Rust tests run on parallel threads.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "shared by several test binaries, each using a part; helpers panic like assertions"
)]

use std::path::PathBuf;
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_git_blame::{GitCliBlame, GitCliBlameDeps, create_git_cli_blame};
use gitaverse_git_exec::GitRunner;
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{
    IsolatedGitEnv, Repo, RepoFixture, RepoFixtureBuilder, RepoFixtureOptions,
};
use gitaverse_git_read::CapabilitiesOverride;
use gitaverse_git_read::test_support::{IntStack, StackPorts, repository_info};
use gitaverse_kernel::{Result, ResultStream, StreamSummary};

/// The real OS ports and a located installation for `env` (TS `intStack`).
pub fn int_stack(env: &IsolatedGitEnv) -> IntStack {
    let clock = RealClock::new();
    let spawner = RealProcessSpawner::with_clock(&clock);
    let ports = StackPorts {
        env: Arc::new(RealEnv::new(env.env().clone())),
        fs: Arc::new(RealFileSystem),
        spawner: Arc::new(spawner),
        clock: Arc::new(clock),
    };
    let git = PathBuf::from(env.git_program());
    let preferred = git
        .is_absolute()
        .then(|| git.to_string_lossy().into_owned());
    smol::block_on(IntStack::locate(ports, preferred.as_deref(), env.env()))
}

/// Blame deps over the real executor of `stack` (TS `blameDeps`).
pub fn blame_deps(stack: &IntStack, cache_max_bytes: Option<usize>) -> GitCliBlameDeps {
    GitCliBlameDeps {
        installation: stack.installation.clone(),
        executor: Arc::new(stack.executor.clone()) as Arc<dyn GitRunner>,
        fs: Arc::clone(&stack.ports.fs),
        clock: Arc::clone(&stack.ports.clock),
        capabilities_override: CapabilitiesOverride::default(),
        cache_max_bytes,
    }
}

/// A blame port over real git for `stack` (TS `realBlame`); `None` keeps the default cache.
pub fn real_blame(stack: &IntStack, cache_max_bytes: Option<usize>) -> GitCliBlame {
    create_git_cli_blame(blame_deps(stack, cache_max_bytes))
}

/// The repository record of a fixture repository, as discovery reports it (TS `infoOf`).
pub fn info_of(repo: &Repo) -> RepositoryInfo {
    repository_info(
        "fixture",
        (!repo.is_bare()).then(|| repo.path()),
        repo.git_dir(),
        repo.common_dir(),
        repo.object_format(),
    )
}

/// One test's environment and real stack (TS `useIntHarness`). Repositories it builds are
/// removed when they are dropped, before the environment (declare them after the harness).
pub struct Harness {
    pub env: IsolatedGitEnv,
    pub stack: IntStack,
}

impl Harness {
    pub fn new() -> Self {
        let env = IsolatedGitEnv::new();
        let stack = int_stack(&env);
        Self { env, stack }
    }

    /// Builds a repository from a recipe.
    pub fn build(
        &self,
        name: &str,
        recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
    ) -> Repo {
        recipe(RepoFixture::with_options(
            &self.env,
            RepoFixtureOptions::named(name),
        ))
        .build()
        .unwrap_or_else(|e| panic!("fixture {name} failed to build: {e:?}"))
    }
}

/// Every item of a stream plus its completion.
pub async fn collect<T>(mut s: ResultStream<T>) -> (Vec<T>, Result<StreamSummary>) {
    let mut items = Vec::new();
    while let Some(x) = s.next().await {
        items.push(x);
    }
    let done = s.completion().await;
    (items, done)
}

/// The object id of a fixture label.
pub fn oid(repo: &Repo, label: &str) -> Oid {
    Oid::parse(repo.oid(label)).unwrap()
}
