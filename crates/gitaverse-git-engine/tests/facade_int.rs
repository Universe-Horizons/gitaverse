//! Real-git smoke tests through the facade (Rust-only: `packages/git-cli-engine/src/index.ts`
//! has no tests). A host builds the engines from the facade's root items alone; these tests do
//! that on git-fixtures scenarios:
//!
//! - the shared read-engine smoke contract of `gitaverse-testing` (TS binds it to the in-memory
//!   read model only) runs against the real read engine, so the fake and real git agree on the
//!   `basic` scenario through the facade too;
//! - the write, blame, remote and rewrite factories at the facade root produce working engines.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_domain::{RefName, RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_engine as engine;
use gitaverse_git_engine::read::test_support::{
    IntEngineOptions, IntStack, ScriptedPool, StackPorts,
};
use gitaverse_git_engine::write::test_support::FakePools;
use gitaverse_git_fixtures::real_os::{RealClock, RealEnv, RealFileSystem, RealProcessSpawner};
use gitaverse_git_fixtures::{Repo, SCENARIO_NAMES, ScenarioName};
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{BranchCreateOptions, RefListOptions};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::contract::{ContractScenarioName, ContractSubject};

fn o() -> CallOptions {
    CallOptions::default()
}

/// The real-git stack of the read engine's tests, on the test-only real OS ports.
fn int_stack(env: &IsolatedGitEnv) -> IntStack {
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

/// A scenario repository, its stack and a read engine built by the facade.
struct Case {
    stack: IntStack,
    read: engine::GitCliReadEngine,
    info: RepositoryInfo,
    repo: Repo,
    env: IsolatedGitEnv,
}

fn case(name: ScenarioName) -> Case {
    let env = IsolatedGitEnv::new();
    let repo = name.build(&env).unwrap();
    let stack = int_stack(&env);
    let read: engine::GitCliReadEngine = stack.engine(IntEngineOptions::default());
    let info = smol::block_on(read.discovery.discover(repo.path(), &o())).unwrap();
    Case {
        stack,
        read,
        info,
        repo,
        env,
    }
}

gitaverse_testing::read_engine_smoke_contract!(
    #[ignore = "real-git"]
    git_cli_read_engine_through_the_facade,
    |scenario: ContractScenarioName| async move {
        let name = SCENARIO_NAMES
            .into_iter()
            .find(|n| n.as_str() == scenario.as_str())
            .unwrap();
        let c = case(name);
        let port = c.read.read_engine();
        let info = c.info.clone();
        ContractSubject::new(port, info, ()).with_dispose(move || async move {
            c.read.dispose().await;
            drop((c.stack, c.repo, c.env));
        })
    }
);

#[test]
#[ignore = "real-git"]
fn the_root_write_and_blame_factories_build_working_engines() {
    let c = case(ScenarioName::Basic);
    let ports = &c.stack.ports;
    let write = engine::create_git_cli_write_engine(engine::GitCliWriteEngineDeps {
        installation: c.stack.installation.clone(),
        executor: Arc::new(c.stack.executor.clone()),
        fs: Arc::clone(&ports.fs),
        clock: Arc::clone(&ports.clock),
        pools: Arc::new(FakePools::new()),
    });
    let topic = RefName::parse("refs/heads/topic").unwrap();
    let created = smol::block_on(write.branch.create(
        &c.info,
        &BranchCreateOptions {
            name: topic.clone(),
            start_point: Some(Revspec::parse("feature").unwrap()),
            checkout: false,
            track: Some(false),
            force: false,
        },
        &o(),
    ))
    .unwrap();
    assert_eq!(created.oid.as_str(), c.repo.oid("b"));
    let refs = smol::block_on(c.read.refs.list(&c.info, &RefListOptions::default(), &o())).unwrap();
    assert!(refs.iter().any(|r| r.name == topic));

    let blame = engine::create_git_cli_blame(engine::GitCliBlameDeps {
        installation: c.stack.installation.clone(),
        executor: Arc::new(c.stack.executor.clone()),
        fs: Arc::clone(&ports.fs),
        clock: Arc::clone(&ports.clock),
        capabilities_override: engine::read::CapabilitiesOverride::default(),
        cache_max_bytes: None,
    });
    let port: &dyn engine::BlamePort = &blame;
    let stream = port.blame(
        &c.info,
        &Revspec::parse("HEAD").unwrap(),
        &RepoRelativePath::parse("README.md").unwrap(),
        &engine::BlameOptions::default(),
        &o(),
    );
    let completion = stream.completion();
    let hunks: Vec<engine::BlameHunk> = smol::block_on(stream.collect());
    smol::block_on(completion).unwrap();
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0].lines, vec!["hello world".to_owned()]);
    assert_eq!(hunks[0].oid.as_str(), c.repo.oid("b"));
    smol::block_on(c.read.dispose());
}

#[test]
#[ignore = "real-git"]
fn the_root_remote_and_rewrite_factories_build_working_engines() {
    let c = case(ScenarioName::TrackedBranch);
    let ports = &c.stack.ports;
    let remote = engine::create_git_cli_remote_engine(engine::GitCliRemoteEngineDeps::new(
        c.stack.installation.clone(),
        Arc::new(c.stack.executor.clone()),
        Arc::clone(&ports.fs),
        Arc::clone(&ports.clock),
        Arc::new(FakePools::new()),
    ));
    let remotes = smol::block_on(remote.remote.list(&c.info, &o())).unwrap();
    assert_eq!(
        remotes.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["origin"]
    );

    let rewrite = engine::create_git_cli_rewrite_engine(engine::GitCliRewriteEngineDeps {
        installation: c.stack.installation.clone(),
        executor: Arc::new(c.stack.executor.clone()),
        fs: Arc::clone(&ports.fs),
        clock: Arc::clone(&ports.clock),
        // A merge-tree preview reads no object through the pool.
        pool: Arc::new(|_: &RepositoryInfo| {
            Arc::new(ScriptedPool::new()) as Arc<dyn engine::read::ObjectPool>
        }),
        spawner: None,
    });
    let head = Revspec::parse("HEAD").unwrap();
    let preview = smol::block_on(rewrite.merge.preview(&c.info, None, &head, &head, &o())).unwrap();
    assert!(preview.clean);
    assert_eq!(preview.conflicts.len(), 0);
    smol::block_on(c.read.dispose());
}
