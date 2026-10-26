//! The unit-test engine of this crate (port of `unitEngine` in `read/__fixtures__/helpers.ts`):
//! the read engine over a `FakeProcessSpawner`, a `FakeClock` and an `InMemoryFileSystem` from
//! `gitaverse-testing`.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_exec::{
    CatFileBatchPool, CatFileBatchPoolOptions, ClassMax, GitExecutor, GitExecutorDeps,
    GitInstallation, GitRunner, ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
};
use gitaverse_kernel::{NoopMetrics, TimerSource};
use gitaverse_ports::{ClockPort, FileSystemPort, ProcessSpawnerPort};
use gitaverse_testing::process::{FakeProcessSpawner, RecordedSpawn};
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryFileSystem};

use crate::engine::{
    CapabilitiesOverride, GitCliReadEngine, GitCliReadEngineDeps, create_git_cli_read_engine,
};
use crate::internal::ReadContext;
use crate::pool::ObjectPool;
use crate::test_support::{ScriptedPool, fake_installation, strip_prefix};

/// Options of [`unit_engine`].
#[derive(Default)]
pub(crate) struct UnitOpts {
    pub(crate) version: Option<&'static str>,
    pub(crate) capabilities_override: CapabilitiesOverride,
    pub(crate) inline_max_bytes: Option<u64>,
    pub(crate) graph_batch_size: Option<usize>,
    pub(crate) files: Vec<(&'static str, String)>,
    pub(crate) dirs: Vec<&'static str>,
    /// Serves every pool request (instead of a real pool over the fake spawner).
    pub(crate) pool: Option<Arc<ScriptedPool>>,
    /// A Windows-style in-memory file system (`C:\...` paths).
    pub(crate) windows_fs: bool,
}

/// A unit-test engine over a fake spawner and an in-memory file system.
pub(crate) struct UnitEngine {
    pub(crate) engine: GitCliReadEngine,
    pub(crate) executor: GitExecutor,
    pub(crate) installation: GitInstallation,
    pub(crate) spawner: FakeProcessSpawner,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) clock: FakeClock,
}

impl UnitEngine {
    /// The argv of spawn `i` without the global prefix (empty when there is none).
    pub(crate) fn args(&self, i: usize) -> Vec<String> {
        self.spawner
            .calls()
            .get(i)
            .map(|c| strip_prefix(c.args()))
            .unwrap_or_default()
    }

    /// Every spawn.
    pub(crate) fn calls(&self) -> Vec<RecordedSpawn> {
        self.spawner.calls()
    }

    /// A context over the engine's dependencies without pools (TS `ctxOf`).
    pub(crate) fn ctx(&self) -> ReadContext {
        ReadContext::without_pool(
            self.installation.clone(),
            self.engine.capabilities.clone(),
            Arc::new(self.executor.clone()),
            Arc::clone(&self.fs) as Arc<dyn FileSystemPort>,
            Arc::new(self.clock.clone()),
        )
    }
}

pub(crate) fn unit_engine(o: UnitOpts) -> UnitEngine {
    let spawner = FakeProcessSpawner::new();
    let clock = FakeClock::new();
    let fs = Arc::new(if o.windows_fs {
        InMemoryFileSystem::windows()
    } else {
        let fs = InMemoryFileSystem::new();
        fs.seed_dir("/repo/.git");
        fs
    });
    for d in &o.dirs {
        fs.seed_dir(d);
    }
    fs.seed(o.files.iter().map(|(p, c)| (*p, c.as_bytes())));
    let installation = fake_installation(o.version.unwrap_or("2.43.0"));
    let timer: Arc<dyn TimerSource> = Arc::new(clock.clone());
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: 8,
        reserved_interactive: 1,
        per_repo_max: 8,
        clock: Arc::clone(&timer),
        metrics: Arc::new(NoopMetrics),
        aging: None,
        class_max: ClassMax::default(),
    })
    .unwrap();
    let executor = GitExecutor::new(GitExecutorDeps {
        spawner: Arc::new(spawner.clone()) as Arc<dyn ProcessSpawnerPort>,
        scheduler,
        clock: Arc::new(clock.clone()) as Arc<dyn ClockPort>,
        metrics: Arc::new(FakeMetrics::new()),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::ZERO),
        exit_grace: None,
    });
    let runner: Arc<dyn GitRunner> = Arc::new(executor.clone());
    let pool_runner = Arc::clone(&runner);
    let pool_installation = installation.clone();
    let scripted = o.pool.clone();
    let inline = o.inline_max_bytes.unwrap_or(1024);
    let engine = create_git_cli_read_engine(GitCliReadEngineDeps {
        installation: installation.clone(),
        executor: runner,
        pool: Arc::new(move |repo: &RepositoryInfo| {
            if let Some(p) = &scripted {
                return Arc::clone(p) as Arc<dyn ObjectPool>;
            }
            let p = Arc::new(
                CatFileBatchPool::new(
                    Arc::clone(&pool_runner),
                    repo,
                    CatFileBatchPoolOptions {
                        max: 1,
                        idle: Duration::from_secs(60),
                        inline_max_bytes: inline,
                        installation: pool_installation.clone(),
                        clock: Arc::clone(&timer),
                        max_body_bytes: None,
                    },
                )
                .unwrap(),
            );
            p as Arc<dyn ObjectPool>
        }),
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        clock: Arc::new(clock.clone()) as Arc<dyn ClockPort>,
        capabilities_override: o.capabilities_override,
        graph_batch_size: o.graph_batch_size,
    });
    UnitEngine {
        engine,
        executor,
        installation,
        spawner,
        fs,
        clock,
    }
}

/// The default unit engine.
pub(crate) fn unit() -> UnitEngine {
    unit_engine(UnitOpts::default())
}

/// Runs `f` to completion on a single-threaded executor, advancing `clock` in 5 ms steps while
/// it waits (retry delays on the fake clock; TS `withClock`).
pub(crate) fn with_clock<T: 'static>(clock: &FakeClock, f: impl Future<Output = T> + 'static) -> T {
    let ex = smol::LocalExecutor::new();
    let task = ex.spawn(f);
    for _ in 0..500 {
        while ex.try_tick() {}
        if task.is_finished() {
            break;
        }
        clock.advance(Duration::from_millis(5));
    }
    while ex.try_tick() {}
    assert!(task.is_finished(), "the task is still pending");
    smol::block_on(task)
}

/// Settles a single-threaded executor (runs every task until none can make progress).
pub(crate) fn settle(ex: &smol::LocalExecutor<'_>) {
    for _ in 0..1000 {
        if !ex.try_tick() {
            break;
        }
    }
}
