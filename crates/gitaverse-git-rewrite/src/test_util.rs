//! Unit-test stack (port of `rewrite/__fixtures__/fake-stack.ts`): the rewrite engine over a
//! scripted `FakeProcessSpawner`, an in-memory file system (git's state files are seeded by the
//! tests, also "while git runs" through [`FakeStack::on_git`]) and a scripted object pool.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_git_exec::{
    ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps, GitInstallation, ProcessScheduler,
    ProcessSchedulerOptions, StderrClassifier, capabilities_for, parse_git_version,
};
use gitaverse_git_read::ObjectPool;
use gitaverse_git_read::test_support::{ScriptedObject, ScriptedPool};
use gitaverse_git_write::test_support::{fake_repo, sha, strip_argv_prefix};
use gitaverse_kernel::{AppError, CallOptions, NoopMetrics, Result};
use gitaverse_ports::{Platform, ProcessSpec};
use gitaverse_testing::process::{
    ArgvMatcher, FakeProcessSpawner, RecordedSpawn, ScriptedResponse,
};
use gitaverse_testing::{
    FakeClock, InMemoryFileSystem, InMemoryFileSystemOptions, RecordingLogger,
};

use crate::{GitCliRewriteEngineDeps, RewriteEngine, create_git_cli_rewrite_engine};

/// `sha('a')`.
pub(crate) fn oid_a() -> Oid {
    sha('a')
}

/// `sha('b')`.
pub(crate) fn oid_b() -> Oid {
    sha('b')
}

/// `sha('c')`.
pub(crate) fn oid_c() -> Oid {
    sha('c')
}

/// Wraps the scripted pool of a [`FakeStack`] before the engine gets it.
pub(crate) type PoolWrapper = fn(Arc<ScriptedPool>) -> Arc<dyn ObjectPool>;

/// Options of [`FakeStack::with`].
#[derive(Clone, Copy)]
pub(crate) struct StackOptions {
    pub(crate) platform: Platform,
    pub(crate) bare: bool,
    pub(crate) version: &'static str,
    pub(crate) no_spawner: bool,
    /// Wraps the scripted pool before the engine gets it.
    pub(crate) wrap_pool: Option<PoolWrapper>,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            platform: Platform::Linux,
            bare: false,
            version: "2.43.0",
            no_spawner: false,
            wrap_pool: None,
        }
    }
}

/// The rewrite engine over fakes, and the fakes for scripting and assertions.
pub(crate) struct FakeStack {
    pub(crate) spawner: FakeProcessSpawner,
    /// Spawns other than git (merge tools).
    pub(crate) tool_spawner: FakeProcessSpawner,
    pub(crate) fs: Arc<InMemoryFileSystem>,
    pub(crate) logger: RecordingLogger,
    pub(crate) installation: GitInstallation,
    pub(crate) engine: RewriteEngine,
    pub(crate) repo: RepositoryInfo,
    pub(crate) pool: Arc<ScriptedPool>,
    pools_created: Arc<AtomicUsize>,
}

fn contains(args: &[String], tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    args.windows(tokens.len()).any(|w| w == tokens)
}

impl FakeStack {
    /// A Linux stack with a non-bare repository and git 2.43.0.
    pub(crate) fn new() -> Self {
        Self::with(StackOptions::default())
    }

    pub(crate) fn with(o: StackOptions) -> Self {
        let clock = Arc::new(FakeClock::new());
        let spawner = FakeProcessSpawner::with_clock(clock.clone());
        let tool_spawner = FakeProcessSpawner::with_clock(clock.clone());
        let fs = Arc::new(InMemoryFileSystem::with_options(
            InMemoryFileSystemOptions {
                windows: o.platform == Platform::Win32,
                clock: None,
            },
        ));
        let logger = RecordingLogger::new();
        let version =
            parse_git_version(&format!("git version {}", o.version)).expect("a git version");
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
                ("DISPLAY".to_owned(), ":0".to_owned()),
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
            exit_grace: None,
        });
        let pool = Arc::new(ScriptedPool::new());
        let engine_pool: Arc<dyn ObjectPool> = match o.wrap_pool {
            Some(wrap) => wrap(Arc::clone(&pool)),
            None => pool.clone(),
        };
        let pools_created = Arc::new(AtomicUsize::new(0));
        let created = Arc::clone(&pools_created);
        let engine = create_git_cli_rewrite_engine(GitCliRewriteEngineDeps {
            installation: installation.clone(),
            executor: Arc::new(executor),
            fs: fs.clone(),
            clock,
            pool: Arc::new(move |_repo: &RepositoryInfo| {
                created.fetch_add(1, Ordering::SeqCst);
                Arc::clone(&engine_pool)
            }),
            spawner: if o.no_spawner {
                None
            } else {
                Some(Arc::new(tool_spawner.clone()))
            },
        });
        Self {
            spawner,
            tool_spawner,
            fs,
            logger,
            installation,
            engine,
            repo: fake_repo(o.platform, o.bare),
            pool,
            pools_created,
        }
    }

    /// How many pools the engine asked for.
    pub(crate) fn pools_created(&self) -> usize {
        self.pools_created.load(Ordering::SeqCst)
    }

    /// Argument lists after the fixed prefix, one per git spawn.
    pub(crate) fn argvs(&self) -> Vec<Vec<String>> {
        self.spawner
            .argvs()
            .iter()
            .map(|a| strip_argv_prefix(a))
            .collect()
    }

    pub(crate) fn calls(&self) -> Vec<RecordedSpawn> {
        self.spawner.calls()
    }

    /// Stdin of git spawn `i` as text.
    pub(crate) fn stdin_of(&self, i: usize) -> String {
        String::from_utf8_lossy(&self.calls().get(i).expect("a spawn").stdin()).into_owned()
    }

    /// Environment of git spawn `i`.
    pub(crate) fn env_of(&self, i: usize) -> BTreeMap<String, String> {
        self.calls()
            .get(i)
            .map(|c| c.spec.env.clone())
            .unwrap_or_default()
    }

    /// Scripts a git command whose argv contains `tokens` contiguously; `effect` runs when it is
    /// spawned (to leave state files behind, as git would).
    pub(crate) fn on_git(
        &self,
        tokens: &[&str],
        effect: impl Fn() + Send + Sync + 'static,
    ) -> ScriptedResponse {
        let tokens: Vec<String> = tokens.iter().map(|t| (*t).to_owned()).collect();
        self.spawner
            .on(ArgvMatcher::predicate(move |spec: &ProcessSpec| {
                if !contains(&spec.args, &tokens) {
                    return false;
                }
                effect();
                true
            }))
    }

    /// `<gitDir>/<rel>` of the fake repository.
    pub(crate) fn git_path(&self, rel: &str) -> String {
        let win = self.installation.platform == Platform::Win32;
        let sep = if win { "\\" } else { "/" };
        format!(
            "{}{sep}{}",
            self.repo.git_dir,
            rel.split('/').collect::<Vec<_>>().join(sep)
        )
    }

    /// Seeds files at `<gitDir>/<rel>`.
    pub(crate) fn seed_git(&self, files: &[(&str, &str)]) {
        for (rel, content) in files {
            self.fs.seed_file(&self.git_path(rel), content);
        }
    }

    /// Adds a blob to the scripted pool.
    pub(crate) fn add_blob(&self, oid: &Oid, body: &[u8]) {
        self.pool.add(
            ScriptedObject::new(oid.as_str(), "blob").with_body(body),
            &[],
        );
    }

    /// Whether any file system entry path contains `needle`.
    pub(crate) fn fs_has(&self, needle: &str) -> bool {
        self.fs.list().iter().any(|f| f.path.contains(needle))
    }
}

/// One `ls-files -u -z` record.
pub(crate) fn unmerged_record(mode: &str, oid: &Oid, stage: u8, path: &str) -> String {
    format!("{mode} {oid} {stage}\t{path}\0")
}

/// Scripts the reads every settle does after a rewrite command: `ls-files -u -z` (the unmerged
/// listing) and `rev-parse HEAD^{commit}` (HEAD, or exit 1 for an unborn HEAD). Persistent.
pub(crate) fn script_settle(s: &FakeStack, unmerged: &str, head: Option<&Oid>) {
    s.spawner
        .on(["ls-files", "-u", "-z"])
        .stdout(unmerged)
        .persist();
    match head {
        None => {
            s.spawner
                .on(["rev-parse", "-q", "--verify"])
                .exit(1)
                .persist();
        }
        Some(h) => {
            s.spawner
                .on(["rev-parse", "-q", "--verify"])
                .stdout(format!("{h}\n"))
                .persist();
        }
    }
}

/// [`script_settle`] with no conflicts and HEAD at `aaaa…`.
pub(crate) fn script_settle_default(s: &FakeStack) {
    script_settle(s, "", Some(&oid_a()));
}

/// Runs a future to completion on this thread.
pub(crate) fn run<F: Future>(f: F) -> F::Output {
    smol::block_on(f)
}

/// `"ok"` or the error code's name.
pub(crate) fn code<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.code().as_str().to_owned(),
    }
}

/// `details.reason` (`""` when absent).
pub(crate) fn reason(e: &AppError) -> String {
    e.details()
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned()
}

/// `"ok"` or the error's message key.
pub(crate) fn key<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.message().key.to_owned(),
    }
}

/// The error of an `Err`, or a test failure.
pub(crate) fn err<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got Ok {v:?}"),
        Err(e) => e,
    }
}

/// The value of an `Ok`, or a test failure.
pub(crate) fn ok<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!(
            "expected Ok, got Err {}: {} {:?}",
            e.code(),
            e.message().fallback,
            e.details()
        ),
    }
}

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}
