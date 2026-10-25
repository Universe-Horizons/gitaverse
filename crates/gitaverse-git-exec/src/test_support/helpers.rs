//! Shared helpers (port of `src/__fixtures__/helpers.ts`) and a single-threaded executor that
//! stands in for the JavaScript event loop.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{AppError, NoopMetrics, Result};
use gitaverse_ports::{Platform, ProcessSpawnerPort};
use smol::{LocalExecutor, Task};

use super::clock::FakeClock;
use super::metrics::FakeMetrics;
use crate::command::EnvPolicy;
use crate::errors::StderrClassifier;
use crate::exec::{GitExecutor, GitExecutorDeps, ProcessScheduler, ProcessSchedulerOptions};
use crate::locate::{GitInstallation, capabilities_for, parse_git_version};

/// The `Err` of `r`, or a test failure.
pub(crate) fn unwrap_err<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got Ok({v:?})"),
        Err(e) => e,
    }
}

/// UTF-8 decoding for assertions.
pub(crate) fn dec(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Options of [`fake_installation`].
pub(crate) struct InstOpts<'a> {
    pub(crate) env: Option<&'a [(&'a str, &'a str)]>,
    pub(crate) platform: Platform,
    pub(crate) version: &'a str,
    pub(crate) executable: &'a str,
}

impl Default for InstOpts<'_> {
    fn default() -> Self {
        Self {
            env: None,
            platform: Platform::Linux,
            version: "2.43.0",
            executable: "/usr/bin/git",
        }
    }
}

/// A fixed installation (`/usr/bin/git`, 2.43.0) with the given inherited environment.
#[expect(
    clippy::needless_pass_by_value,
    reason = "struct-literal options, as the TypeScript helper"
)]
pub(crate) fn fake_installation(o: InstOpts<'_>) -> GitInstallation {
    let version = parse_git_version(&format!("git version {}", o.version)).unwrap();
    let env: BTreeMap<String, String> = o
        .env
        .unwrap_or(&[("PATH", "/usr/bin:/bin"), ("HOME", "/home/test")])
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    GitInstallation {
        executable: o.executable.into(),
        capabilities: capabilities_for(&version, o.executable, o.platform),
        version,
        env,
        platform: o.platform,
        env_policy: EnvPolicy::default(),
    }
}

/// A repository record rooted at `/repo` (or the bare `/repo.git`).
pub(crate) fn fake_repo(id: &str, bare: bool) -> RepositoryInfo {
    let git_dir = if bare { "/repo.git" } else { "/repo/.git" };
    RepositoryInfo {
        id: RepoId::parse(id).unwrap(),
        worktree: (!bare).then(|| RepoPath::parse("/repo").unwrap()),
        git_dir: RepoPath::parse(git_dir).unwrap(),
        common_dir: RepoPath::parse(git_dir).unwrap(),
        is_bare: bare,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

/// The fixed argv prefix every built command starts with.
pub(crate) const ARGV_PREFIX: [&str; 7] = [
    "--no-pager",
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=never",
    "-c",
    "i18n.logOutputEncoding=UTF-8",
];

/// Options of [`make_executor`].
pub(crate) struct ExecOpts {
    pub(crate) clock: Option<FakeClock>,
    pub(crate) max_concurrent: usize,
    pub(crate) reserved_interactive: usize,
    pub(crate) per_repo_max: usize,
    pub(crate) retry_delay_ms: u64,
}

impl Default for ExecOpts {
    fn default() -> Self {
        Self {
            clock: None,
            max_concurrent: 4,
            reserved_interactive: 1,
            per_repo_max: 4,
            retry_delay_ms: 50,
        }
    }
}

/// An executor over a fake spawner with a fake clock and recording metrics.
pub(crate) struct Stack {
    pub(crate) executor: GitExecutor,
    pub(crate) scheduler: ProcessScheduler,
    pub(crate) metrics: Arc<FakeMetrics>,
}

pub(crate) fn make_executor(spawner: Arc<dyn ProcessSpawnerPort>, o: ExecOpts) -> Stack {
    let clock = o.clock.unwrap_or_default();
    let metrics = FakeMetrics::new();
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: o.max_concurrent,
        reserved_interactive: o.reserved_interactive,
        per_repo_max: o.per_repo_max,
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(NoopMetrics),
        aging: None,
        class_max: crate::exec::ClassMax::default(),
    })
    .unwrap();
    let executor = GitExecutor::new(GitExecutorDeps {
        spawner,
        scheduler: scheduler.clone(),
        clock: Arc::new(clock.clone()),
        metrics: Arc::clone(&metrics) as Arc<dyn gitaverse_kernel::Metrics>,
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::from_millis(o.retry_delay_ms)),
        exit_grace: None,
    });
    Stack {
        executor,
        scheduler,
        metrics,
    }
}

/// A single-threaded executor: `settle` runs every task until none can make progress (the
/// counterpart of flushing the JavaScript microtask queue).
pub(crate) struct TestEx {
    ex: LocalExecutor<'static>,
}

impl TestEx {
    pub(crate) fn new() -> Self {
        Self {
            ex: LocalExecutor::new(),
        }
    }

    pub(crate) fn spawn<T: 'static>(&self, f: impl Future<Output = T> + 'static) -> Task<T> {
        self.ex.spawn(f)
    }

    pub(crate) fn settle(&self) {
        while self.ex.try_tick() {}
    }

    /// Settles and returns the result of a task that must have finished.
    pub(crate) fn finish<T>(&self, task: Task<T>) -> T {
        self.settle();
        assert!(task.is_finished(), "the task is still pending");
        futures_lite::future::block_on(task)
    }

    /// Spawns `f`, settles, and returns its result (it must not wait for the test).
    pub(crate) fn run<T: 'static>(&self, f: impl Future<Output = T> + 'static) -> T {
        let task = self.spawn(f);
        self.finish(task)
    }

    /// Asserts that `task` is still pending after settling.
    pub(crate) fn assert_pending<T>(&self, task: &Task<T>) {
        self.settle();
        assert!(!task.is_finished(), "the task finished early");
    }
}
