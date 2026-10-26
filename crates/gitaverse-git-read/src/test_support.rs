//! Test helpers shared with sibling engine crates' tests (feature `test-support`): the
//! git-exec-level parts of `read/__fixtures__` (`helpers.ts`, `scripted-pool.ts`,
//! `int-stack.ts`).
//!
//! Only helpers that need nothing beyond this crate's own dependencies live here. Fakes of the
//! ports (spawner, clock, file system) are in `gitaverse-testing`, the real OS ports in
//! `gitaverse_git_fixtures::real_os`; [`IntStack`] takes them as port objects.

// Test helpers report a broken test setup by panicking with a clear message, like an assertion
// (as the test crates do).
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::missing_panics_doc,
    reason = "test helpers report a broken setup by panicking, like assertions"
)]

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use futures_lite::StreamExt;
use gitaverse_domain::{ObjectFormat, Oid, RepoId, RepoPath, RepositoryInfo};
use gitaverse_git_exec::{
    CatFileBatchPool, CatFileBatchPoolOptions, ClassMax, EnvPolicy, GitExecutor, GitExecutorDeps,
    GitInstallation, GitLocator, GitLocatorDeps, GitRunner, ObjectContent, ObjectInfo,
    ObjectReadOptions, ProcessScheduler, ProcessSchedulerOptions, StderrClassifier,
    capabilities_for, parse_git_version,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, NoopMetrics, Result, ResultStream,
    StreamSummary,
};
use gitaverse_ports::{ClockPort, EnvPort, FileSystemPort, Platform, ProcessSpawnerPort};

use crate::engine::{CapabilitiesOverride, GitCliReadEngine, GitCliReadEngineDeps};
use crate::pool::ObjectPool;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The value of an `Ok`, or a test failure naming the error.
pub fn unwrap<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!(
            "expected Ok, got Err {}: {}",
            e.code(),
            e.message().fallback
        ),
    }
}

/// The error of an `Err`, or a test failure.
pub fn unwrap_err<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got Ok {v:?}"),
        Err(e) => e,
    }
}

/// The error code of an `Err`.
pub fn err_code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    unwrap_err(r).code()
}

/// Every item of a stream (its completion is left to the caller).
pub async fn drain<T>(stream: &mut ResultStream<T>) -> Vec<T> {
    let mut out = Vec::new();
    while let Some(x) = stream.next().await {
        out.push(x);
    }
    out
}

/// Every item of a stream plus its completion.
pub async fn collect<T>(mut stream: ResultStream<T>) -> (Vec<T>, Result<StreamSummary>) {
    let items = drain(&mut stream).await;
    let completion = stream.completion().await;
    (items, completion)
}

/// UTF-8 text of bytes (lossy).
pub fn dec(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A fixed installation (`/usr/bin/git`, `version`, Linux) with `PATH` and `HOME` inherited.
pub fn fake_installation(version: &str) -> GitInstallation {
    let v = unwrap(parse_git_version(&format!("git version {version}")));
    GitInstallation {
        executable: "/usr/bin/git".into(),
        capabilities: capabilities_for(&v, "/usr/bin/git", Platform::Linux),
        version: v,
        env: [("PATH", "/usr/bin:/bin"), ("HOME", "/home/test")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        platform: Platform::Linux,
        env_policy: EnvPolicy::default(),
    }
}

/// Options of [`fake_repo`].
#[derive(Debug, Clone, Copy)]
pub struct FakeRepoOptions<'a> {
    /// A bare repository at `/repo.git`.
    pub bare: bool,
    /// The object format.
    pub object_format: ObjectFormat,
    /// The repository id.
    pub id: &'a str,
}

impl Default for FakeRepoOptions<'_> {
    fn default() -> Self {
        Self {
            bare: false,
            object_format: ObjectFormat::Sha1,
            id: "repo-1",
        }
    }
}

/// A repository record rooted at `/repo` (or the bare `/repo.git`).
pub fn fake_repo(o: FakeRepoOptions<'_>) -> RepositoryInfo {
    let git_dir = if o.bare { "/repo.git" } else { "/repo/.git" };
    RepositoryInfo {
        id: RepoId::parse(o.id).unwrap(),
        worktree: (!o.bare).then(|| RepoPath::parse("/repo").unwrap()),
        git_dir: RepoPath::parse(git_dir).unwrap(),
        common_dir: RepoPath::parse(git_dir).unwrap(),
        is_bare: o.bare,
        is_shallow: false,
        object_format: o.object_format,
    }
}

/// The default [`fake_repo`].
pub fn repo() -> RepositoryInfo {
    fake_repo(FakeRepoOptions::default())
}

/// A repository record from its paths (TS `infoOf` of a fixture repository, as discovery
/// reports it, without probing).
pub fn repository_info(
    id: &str,
    worktree: Option<&Path>,
    git_dir: &Path,
    common_dir: &Path,
    object_format: ObjectFormat,
) -> RepositoryInfo {
    let path = |p: &Path| RepoPath::parse(&p.to_string_lossy()).unwrap();
    RepositoryInfo {
        id: RepoId::parse(id).unwrap(),
        worktree: worktree.map(path),
        git_dir: path(git_dir),
        common_dir: path(common_dir),
        is_bare: worktree.is_none(),
        is_shallow: false,
        object_format,
    }
}

/// The fixed argv prefix of every built command (literal pathspecs mode).
pub const ARGV_PREFIX: [&str; 8] = [
    "--no-pager",
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=never",
    "-c",
    "i18n.logOutputEncoding=UTF-8",
    "--literal-pathspecs",
];

/// Strips the fixed global options (`--no-pager`, `--literal-pathspecs`, `-c k=v`) of a built
/// command.
pub fn strip_prefix(args: &[String]) -> Vec<String> {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        match a.as_str() {
            "--no-pager" | "--literal-pathspecs" => i += 1,
            "-c" => i += 2,
            _ => break,
        }
    }
    args.get(i..).unwrap_or_default().to_vec()
}

/// One scripted object of a [`ScriptedPool`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptedObject {
    /// The object id.
    pub oid: String,
    /// `blob`, `tree`, `commit` or `tag`.
    pub object_type: String,
    /// The content (`None`: empty).
    pub body: Option<Vec<u8>>,
}

impl ScriptedObject {
    /// An object without content.
    pub fn new(oid: impl Into<String>, object_type: &str) -> Self {
        Self {
            oid: oid.into(),
            object_type: object_type.to_owned(),
            body: None,
        }
    }

    /// An object with `body`.
    #[must_use]
    pub fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = Some(body.into());
        self
    }
}

#[derive(Default)]
struct ScriptedState {
    objects: HashMap<String, ScriptedObject>,
    ambiguous: HashSet<String>,
    requests: Vec<String>,
    failures: VecDeque<AppError>,
    disposed: u32,
    dispose_failure: Option<AppError>,
}

/// A scripted [`ObjectPool`] for unit tests of the engine's object lookups: answers from a map
/// of object names instead of a `cat-file --batch-command` process (TS `ScriptedPool`).
#[derive(Default)]
pub struct ScriptedPool {
    state: Mutex<ScriptedState>,
}

impl std::fmt::Debug for ScriptedPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedPool")
            .field("requests", &lock(&self.state).requests)
            .finish_non_exhaustive()
    }
}

impl ScriptedPool {
    /// An empty pool (every name is missing).
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an object under its oid and under `names`.
    pub fn add(&self, obj: ScriptedObject, names: &[&str]) -> &Self {
        let mut s = lock(&self.state);
        for n in names {
            s.objects.insert((*n).to_owned(), obj.clone());
        }
        s.objects.insert(obj.oid.clone(), obj);
        self
    }

    /// Makes git report `name` as ambiguous (`UnknownRevision`).
    pub fn add_ambiguous(&self, name: &str) {
        lock(&self.state).ambiguous.insert(name.to_owned());
    }

    /// The next request fails with `error` (requests consume failures in order).
    pub fn fail_next(&self, error: AppError) {
        lock(&self.state).failures.push_back(error);
    }

    /// `dispose` fails with `error` (and still counts as a dispose).
    pub fn fail_dispose(&self, error: AppError) {
        lock(&self.state).dispose_failure = Some(error);
    }

    /// Every request, as `info <name>` or `read <name> <maxBytes|undefined>`.
    pub fn requests(&self) -> Vec<String> {
        lock(&self.state).requests.clone()
    }

    /// How many times `dispose` ran.
    pub fn disposed(&self) -> u32 {
        lock(&self.state).disposed
    }

    fn lookup(&self, spec: &str, opts: &CallOptions) -> Result<(ObjectInfo, Vec<u8>)> {
        opts.cancel.check()?;
        let mut s = lock(&self.state);
        if let Some(failure) = s.failures.pop_front() {
            return Err(failure);
        }
        if s.ambiguous.contains(spec) {
            return Err(AppError::new(
                ErrorCode::UnknownRevision,
                Message::new("x", "ambiguous"),
            ));
        }
        let Some(obj) = s.objects.get(spec) else {
            return Err(AppError::new(
                ErrorCode::NotFound,
                Message::new("x", "missing"),
            ));
        };
        let body = obj.body.clone().unwrap_or_default();
        let info = ObjectInfo {
            oid: Oid::parse(&obj.oid)?,
            object_type: obj.object_type.clone(),
            size: u64::try_from(body.len()).unwrap(),
        };
        Ok((info, body))
    }
}

impl ObjectPool for ScriptedPool {
    fn info<'a>(
        &'a self,
        spec: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectInfo>> {
        lock(&self.state).requests.push(format!("info {spec}"));
        Box::pin(std::future::ready(self.lookup(spec, opts).map(|(i, _)| i)))
    }

    fn read<'a>(
        &'a self,
        spec: &'a str,
        read: ObjectReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectContent>> {
        let max = read
            .max_bytes
            .map_or_else(|| "undefined".to_owned(), |n| n.to_string());
        lock(&self.state)
            .requests
            .push(format!("read {spec} {max}"));
        let result = self.lookup(spec, opts).map(|(info, body)| {
            // Like the real pool: small objects whole, big ones (> 1024) capped at max_bytes.
            let capped = match read.max_bytes {
                Some(n) if body.len() > 1024 => {
                    body[..body.len().min(usize::try_from(n).unwrap())].to_vec()
                }
                _ => body.clone(),
            };
            let truncated = capped.len() < body.len();
            ObjectContent {
                oid: info.oid,
                object_type: info.object_type,
                size: info.size,
                body: capped,
                truncated,
            }
        });
        Box::pin(std::future::ready(result))
    }

    fn dispose(&self) -> BoxFuture<'_, Result<()>> {
        let mut s = lock(&self.state);
        s.disposed += 1;
        let failure = s.dispose_failure.clone();
        Box::pin(std::future::ready(failure.map_or(Ok(()), Err)))
    }
}

/// The OS ports of a real-git [`IntStack`] (the test-only real ones of
/// `gitaverse_git_fixtures::real_os` in practice).
#[derive(Clone)]
pub struct StackPorts {
    /// The environment the locator sees (the isolated fixture environment).
    pub env: Arc<dyn EnvPort>,
    /// The file system.
    pub fs: Arc<dyn FileSystemPort>,
    /// The process spawner.
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    /// The clock.
    pub clock: Arc<dyn ClockPort>,
}

impl std::fmt::Debug for StackPorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StackPorts").finish_non_exhaustive()
    }
}

/// Options of [`IntStack::engine`].
#[derive(Debug, Clone, Default)]
pub struct IntEngineOptions {
    /// Capability overrides.
    pub capabilities_override: CapabilitiesOverride,
    /// Objects up to this size are read inline by the pool (default 1 MiB).
    pub inline_max_bytes: Option<u64>,
    /// Commits per graph batch.
    pub graph_batch_size: Option<usize>,
}

/// The real-git stack of integration and contract tests: a located installation (whose
/// inherited environment is the fixture's), an executor, and the pools engines create (TS
/// `intStack`).
#[derive(Clone)]
pub struct IntStack {
    /// The located installation with the fixture environment.
    pub installation: GitInstallation,
    /// The executor.
    pub executor: GitExecutor,
    /// The ports the stack runs on.
    pub ports: StackPorts,
    pools: Arc<Mutex<Vec<Arc<CatFileBatchPool>>>>,
}

impl std::fmt::Debug for IntStack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IntStack")
            .field("installation", &self.installation)
            .finish_non_exhaustive()
    }
}

fn installations() -> &'static Mutex<HashMap<String, GitInstallation>> {
    static CACHE: OnceLock<Mutex<HashMap<String, GitInstallation>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

impl IntStack {
    /// Locates `preferred_git` (or git on the environment's `PATH`) once per executable and
    /// wires a real executor around it. The installation's inherited environment is replaced by
    /// `env_vars` (the fixture environment: temporary `HOME`, pinned config).
    pub async fn locate(
        ports: StackPorts,
        preferred_git: Option<&str>,
        env_vars: &BTreeMap<String, String>,
    ) -> Self {
        let key = preferred_git.unwrap_or("").to_owned();
        let cached = lock(installations()).get(&key).cloned();
        let base = if let Some(inst) = cached {
            inst
        } else {
            {
                let locator = GitLocator::new(GitLocatorDeps {
                    env: Arc::clone(&ports.env),
                    fs: Arc::clone(&ports.fs),
                    spawner: Arc::clone(&ports.spawner),
                    env_policy: EnvPolicy::default(),
                });
                let inst = unwrap(locator.locate(preferred_git, &CallOptions::default()).await);
                lock(installations()).insert(key, inst.clone());
                inst
            }
        };
        let installation = GitInstallation {
            env: env_vars.clone(),
            ..base
        };
        let scheduler = unwrap(ProcessScheduler::new(ProcessSchedulerOptions {
            max_concurrent: 6,
            reserved_interactive: 1,
            per_repo_max: 6,
            clock: Arc::clone(&ports.clock) as Arc<dyn gitaverse_kernel::TimerSource>,
            metrics: Arc::new(NoopMetrics),
            aging: None,
            class_max: ClassMax::default(),
        }));
        let executor = GitExecutor::new(GitExecutorDeps {
            spawner: Arc::clone(&ports.spawner),
            scheduler,
            clock: Arc::clone(&ports.clock),
            metrics: Arc::new(NoopMetrics),
            classifier: Arc::new(StderrClassifier::new()),
            index_lock_retry_delay: Some(Duration::from_millis(20)),
            exit_grace: None,
        });
        Self {
            installation,
            executor,
            ports,
            pools: Arc::default(),
        }
    }

    /// A read engine over this stack; dispose it after the test.
    pub fn engine(&self, o: IntEngineOptions) -> GitCliReadEngine {
        let executor: Arc<dyn GitRunner> = Arc::new(self.executor.clone());
        let pool_runner = Arc::clone(&executor);
        let installation = self.installation.clone();
        let clock = Arc::clone(&self.ports.clock);
        let pools = Arc::clone(&self.pools);
        let inline = o.inline_max_bytes.unwrap_or(1024 * 1024);
        crate::engine::create_git_cli_read_engine(GitCliReadEngineDeps {
            installation: self.installation.clone(),
            executor,
            pool: Arc::new(move |repo: &RepositoryInfo| {
                let pool = Arc::new(unwrap(CatFileBatchPool::new(
                    Arc::clone(&pool_runner),
                    repo,
                    CatFileBatchPoolOptions {
                        max: 2,
                        idle: Duration::from_secs(10),
                        inline_max_bytes: inline,
                        installation: installation.clone(),
                        clock: Arc::clone(&clock) as Arc<dyn gitaverse_kernel::TimerSource>,
                        max_body_bytes: None,
                    },
                )));
                lock(&pools).push(Arc::clone(&pool));
                pool as Arc<dyn ObjectPool>
            }),
            fs: Arc::clone(&self.ports.fs),
            clock: Arc::clone(&self.ports.clock),
            capabilities_override: o.capabilities_override,
            graph_batch_size: o.graph_batch_size,
        })
    }

    /// How many pools engines of this stack created.
    pub fn pool_count(&self) -> usize {
        lock(&self.pools).len()
    }
}
