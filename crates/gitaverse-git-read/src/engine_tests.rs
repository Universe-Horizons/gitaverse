//! Port of `read/engine.test.ts`.

use std::sync::{Arc, Mutex};

use gitaverse_domain::{RepoPath, RepoRelativePath, RepositoryInfo, Revspec};
use gitaverse_git_exec::{
    ClassMax, GitExecutor, GitExecutorDeps, ProcessScheduler, ProcessSchedulerOptions,
    StderrClassifier,
};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, LogLevel, Message, NoopMetrics};
use gitaverse_ports::{BlobReadOptions, GitVersion};
use gitaverse_testing::process::FakeProcessSpawner;
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryFileSystem, RecordingLogger};

use crate::engine::{
    CapabilitiesOverride, GitCliReadEngine, GitCliReadEngineDeps, PoolFactory,
    create_git_cli_read_engine,
};
use crate::pool::ObjectPool;
use crate::test_support::{
    FakeRepoOptions, ScriptedObject, ScriptedPool, fake_installation, fake_repo, unwrap,
};
use crate::test_util::{UnitOpts, unit, unit_engine};

/// The pools a factory created, with the repository each was created for.
type Created = Arc<Mutex<Vec<(RepositoryInfo, Arc<ScriptedPool>)>>>;

fn engine_with(pool: PoolFactory) -> GitCliReadEngine {
    let clock = FakeClock::new();
    let spawner = FakeProcessSpawner::new();
    let executor = GitExecutor::new(GitExecutorDeps {
        spawner: Arc::new(spawner),
        scheduler: ProcessScheduler::new(ProcessSchedulerOptions {
            max_concurrent: 2,
            reserved_interactive: 1,
            per_repo_max: 2,
            clock: Arc::new(clock.clone()),
            metrics: Arc::new(NoopMetrics),
            aging: None,
            class_max: ClassMax::default(),
        })
        .unwrap(),
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: None,
        exit_grace: None,
    });
    create_git_cli_read_engine(GitCliReadEngineDeps {
        installation: fake_installation("2.43.0"),
        executor: Arc::new(executor),
        pool,
        fs: Arc::new(InMemoryFileSystem::new()),
        clock: Arc::new(clock),
        capabilities_override: CapabilitiesOverride::default(),
        graph_batch_size: None,
    })
}

fn blob_pool() -> Arc<ScriptedPool> {
    let p = Arc::new(ScriptedPool::new());
    p.add(
        ScriptedObject::new("a".repeat(40), "blob").with_body(vec![104]),
        &["HEAD:f"],
    );
    p
}

fn read_f(engine: &GitCliReadEngine, repo: &RepositoryInfo) {
    let f = RepoRelativePath::parse("f").unwrap();
    unwrap(smol::block_on(engine.blob.read(
        repo,
        &Revspec::parse("HEAD").unwrap(),
        &f,
        &BlobReadOptions::default(),
        &CallOptions::default(),
    )));
}

fn repo_id(id: &str) -> RepositoryInfo {
    fake_repo(FakeRepoOptions {
        id,
        ..FakeRepoOptions::default()
    })
}

#[test]
fn exposes_every_read_port_and_the_installation_capabilities_with_overrides_applied() {
    let u = unit_engine(UnitOpts {
        capabilities_override: CapabilitiesOverride {
            ahead_behind_format: Some(false),
            sparse_cone: Some(false),
            ..CapabilitiesOverride::default()
        },
        ..UnitOpts::default()
    });
    let caps = &u.engine.capabilities;
    assert!(!caps.ahead_behind_format);
    assert!(!caps.sparse_cone);
    assert_eq!(caps.executable, std::path::PathBuf::from("/usr/bin/git"));
    assert_eq!(
        caps.version,
        GitVersion {
            major: 2,
            minor: 43,
            patch: 0,
            raw: "2.43.0".to_owned()
        }
    );
    // Every port is present (the record has no optional read member).
    let read = u.engine.read_engine();
    let _ports = (
        read.discovery,
        read.graph,
        read.log,
        read.refs,
        read.status,
        read.diff,
        read.blob,
        read.history,
        read.config,
    );
    assert!(unit().engine.capabilities.ahead_behind_format);
    let old = unit_engine(UnitOpts {
        version: Some("2.39.2"),
        ..UnitOpts::default()
    });
    assert!(!old.engine.capabilities.ahead_behind_format);
    smol::block_on(u.engine.dispose());
}

#[test]
fn creates_one_pool_per_repository_id_and_disposes_them_all_idempotently() {
    let created: Arc<Mutex<Vec<Arc<ScriptedPool>>>> = Arc::default();
    let record = Arc::clone(&created);
    let engine = engine_with(Arc::new(move |_repo: &RepositoryInfo| {
        let p = blob_pool();
        record.lock().unwrap().push(Arc::clone(&p));
        p as Arc<dyn ObjectPool>
    }));
    read_f(&engine, &repo_id("one"));
    read_f(&engine, &repo_id("one"));
    read_f(&engine, &repo_id("two"));
    assert_eq!(created.lock().unwrap().len(), 2);
    smol::block_on(engine.dispose());
    smol::block_on(engine.dispose());
    let disposed: Vec<u32> = created
        .lock()
        .unwrap()
        .iter()
        .map(|p| p.disposed())
        .collect();
    assert_eq!(disposed, [1, 1]);
    // A call after dispose gets a fresh pool.
    read_f(&engine, &repo_id("one"));
    assert_eq!(created.lock().unwrap().len(), 3);
    smol::block_on(engine.dispose());
}

#[test]
fn linked_worktrees_same_repository_id_own_git_dir_get_their_own_pool() {
    let created: Created = Arc::default();
    let record = Arc::clone(&created);
    let engine = engine_with(Arc::new(move |repo: &RepositoryInfo| {
        let p = blob_pool();
        record.lock().unwrap().push((repo.clone(), Arc::clone(&p)));
        p as Arc<dyn ObjectPool>
    }));
    let main = repo_id("shared");
    let linked = RepositoryInfo {
        worktree: Some(RepoPath::parse("/repo-wt").unwrap()),
        git_dir: RepoPath::parse("/repo/.git/worktrees/wt").unwrap(),
        ..main.clone()
    };
    read_f(&engine, &main);
    read_f(&engine, &linked);
    read_f(&engine, &linked);
    let repos: Vec<RepositoryInfo> = created
        .lock()
        .unwrap()
        .iter()
        .map(|(r, _)| r.clone())
        .collect();
    assert_eq!(repos, [main, linked]);
    smol::block_on(engine.dispose());
    let disposed: Vec<u32> = created
        .lock()
        .unwrap()
        .iter()
        .map(|(_, p)| p.disposed())
        .collect();
    assert_eq!(disposed, [1, 1]);
}

#[test]
fn dispose_never_rejects_a_failing_pool_is_logged_and_the_others_still_stop() {
    let pools: Arc<Mutex<Vec<Arc<ScriptedPool>>>> = Arc::default();
    let record = Arc::clone(&pools);
    let engine = engine_with(Arc::new(move |_repo: &RepositoryInfo| {
        let p = Arc::new(ScriptedPool::new());
        p.add(ScriptedObject::new("a".repeat(40), "blob"), &["HEAD:f"]);
        let mut all = record.lock().unwrap();
        if all.is_empty() {
            p.fail_dispose(AppError::new(ErrorCode::Io, Message::new("x", "boom")));
        }
        all.push(Arc::clone(&p));
        p as Arc<dyn ObjectPool>
    }));
    read_f(&engine, &repo_id("one"));
    read_f(&engine, &repo_id("two"));
    let logger = RecordingLogger::new();
    logger.with_default(|| smol::block_on(engine.dispose()));
    assert_eq!(pools.lock().unwrap()[1].disposed(), 1);
    assert!(
        logger
            .messages(Some(LogLevel::Warn))
            .contains(&"readEngine.pool.disposeFailed".to_owned())
    );
}
