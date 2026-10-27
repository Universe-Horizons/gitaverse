//! Fixtures of the signing tests: the in-memory `ConfigPort` and session stub of
//! `signing/__fixtures__/fake-config.ts`, a scripted `GpgPort` and `CommitPort`
//! (`scriptedPort<GpgPort>('gpg')`) and a context over a real session for the handler.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test fixtures shared by several test binaries"
)]

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_app_commands::{
    CommandContext, CommandExecutor, CommandExecutorDeps, CommandRegistry, SnapshotStore,
    SnapshotStoreOptions, UndoBackupStrategy, UndoJournal, command_engine,
};
use gitaverse_app_session::{
    EngineFactory, OpenOptions, RefreshSchedulerOptions, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_app_signing::{SigningSession, signing_handlers};
use gitaverse_application_testing::commands::{FakeGit, FakeSession, open_fake_session};
use gitaverse_domain::{
    ConfigEntry, ConfigScope as StoredScope, ObjectFormat, Oid, RepoId, RepoPath, RepositoryInfo,
    SignatureStatus,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{
    CommitOptions, CommitPort, ConfigPort, ConfigScope, DocumentStorePort, FileSystemPort,
    FileWatcherPort, GitEngine, GpgKey, GpgKeySpec, GpgPort,
};
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryDocumentStore, InMemoryFileSystem,
};

/// Runs a future to completion.
pub fn run<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

/// Default call options.
pub fn o() -> CallOptions {
    CallOptions::default()
}

/// Call options whose token is already cancelled.
pub fn cancelled() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

/// The error code of a failed result (panics on success).
pub fn code<T: fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected an error").code()
}

const ORDER: [StoredScope; 4] = [
    StoredScope::System,
    StoredScope::Global,
    StoredScope::Local,
    StoredScope::Worktree,
];

/// The keys of one scope with their values, in insertion order.
type Bucket = Vec<(String, Vec<String>)>;

#[derive(Default)]
struct ConfigState {
    /// Per scope (in `ORDER`), keys in insertion order, stored lower-case.
    data: Vec<(StoredScope, Bucket)>,
    log: Vec<String>,
    fail_mutation: Option<usize>,
    fail_list: bool,
    mutations: usize,
}

impl ConfigState {
    fn bucket(&mut self, scope: StoredScope) -> &mut Bucket {
        if let Some(i) = self.data.iter().position(|(s, _)| *s == scope) {
            return &mut self.data[i].1;
        }
        self.data.push((scope, Vec::new()));
        let last = self.data.len() - 1;
        &mut self.data[last].1
    }

    fn put(&mut self, scope: StoredScope, key: &str, values: Vec<String>) {
        let key = key.to_lowercase();
        let bucket = self.bucket(scope);
        if let Some(slot) = bucket.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = values;
        } else {
            bucket.push((key, values));
        }
    }

    fn maybe_fail(&mut self) -> Option<AppError> {
        self.mutations += 1;
        (self.fail_mutation == Some(self.mutations))
            .then(|| AppError::new(ErrorCode::Io, Message::new("x", "config locked")))
    }
}

/// In-memory `ConfigPort` (TS `FakeConfig`): keys are case-insensitive like git's (stored
/// lower-case, as `--list` prints them). Clones share the data.
#[derive(Clone, Default)]
pub struct FakeConfig(Arc<Mutex<ConfigState>>);

fn port_scope_name(scope: ConfigScope) -> &'static str {
    match scope {
        ConfigScope::Local => "local",
        ConfigScope::Global => "global",
        ConfigScope::Worktree => "worktree",
    }
}

fn stored(scope: ConfigScope) -> StoredScope {
    match scope {
        ConfigScope::Local => StoredScope::Local,
        ConfigScope::Global => StoredScope::Global,
        ConfigScope::Worktree => StoredScope::Worktree,
    }
}

fn stored_name(scope: StoredScope) -> &'static str {
    match scope {
        StoredScope::System => "system",
        StoredScope::Global => "global",
        StoredScope::Local => "local",
        StoredScope::Worktree => "worktree",
        StoredScope::Command => "command",
    }
}

impl FakeConfig {
    /// An empty config.
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, ConfigState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stores `values` for `key` in `scope` (not logged).
    pub fn seed(&self, scope: StoredScope, key: &str, values: &[&str]) -> &Self {
        self.state()
            .put(scope, key, values.iter().map(|v| (*v).to_owned()).collect());
        self
    }

    /// The last value of `key` in `scope`.
    pub fn value(&self, scope: StoredScope, key: &str) -> Option<String> {
        let key = key.to_lowercase();
        let state = self.state();
        state
            .data
            .iter()
            .find(|(s, _)| *s == scope)
            .and_then(|(_, b)| b.iter().find(|(k, _)| *k == key))
            .and_then(|(_, v)| v.last().cloned())
    }

    /// Every mutation, `set key=value@scope` / `unset key@scope`, in order.
    pub fn log(&self) -> Vec<String> {
        self.state().log.clone()
    }

    /// Forgets the log.
    pub fn clear_log(&self) {
        self.state().log.clear();
    }

    /// Fails the nth (1-based, counted from the start) `set`/`unset` with an `Io` error.
    pub fn fail_mutation(&self, n: usize) {
        self.state().fail_mutation = Some(n);
    }

    /// Makes `list` (and so `get`) fail with `Io`.
    pub fn fail_list(&self) {
        self.state().fail_list = true;
    }

    fn entries(&self) -> Result<Vec<ConfigEntry>> {
        let state = self.state();
        if state.fail_list {
            return Err(AppError::new(
                ErrorCode::Io,
                Message::new("x", "list failed"),
            ));
        }
        let mut out = Vec::new();
        for scope in ORDER {
            let Some((_, bucket)) = state.data.iter().find(|(s, _)| *s == scope) else {
                continue;
            };
            for (key, values) in bucket {
                for value in values {
                    out.push(ConfigEntry {
                        key: key.clone(),
                        value: value.clone(),
                        scope,
                        origin: format!("file:/{}", stored_name(scope)),
                    });
                }
            }
        }
        Ok(out)
    }
}

impl ConfigPort for FakeConfig {
    fn list<'a>(
        &'a self,
        _repo: Option<&'a RepositoryInfo>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        Box::pin(std::future::ready(self.entries()))
    }

    fn get<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        let key = key.to_lowercase();
        let r = self.entries().map(|all| {
            all.into_iter()
                .rev()
                .find(|e| e.key == key)
                .map(|e| e.value)
        });
        Box::pin(std::future::ready(r))
    }

    fn set<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let mut state = self.state();
        let r = if let Some(e) = state.maybe_fail() {
            Err(e)
        } else {
            state
                .log
                .push(format!("set {key}={value}@{}", port_scope_name(scope)));
            state.put(stored(scope), key, vec![value.to_owned()]);
            Ok(())
        };
        Box::pin(std::future::ready(r))
    }

    fn unset<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let mut state = self.state();
        let r = if let Some(e) = state.maybe_fail() {
            Err(e)
        } else {
            state
                .log
                .push(format!("unset {key}@{}", port_scope_name(scope)));
            let lower = key.to_lowercase();
            state.bucket(stored(scope)).retain(|(k, _)| *k != lower);
            Ok(())
        };
        Box::pin(std::future::ready(r))
    }
}

/// The repository of the stub session (TS `info`).
pub fn info() -> RepositoryInfo {
    RepositoryInfo {
        id: RepoId::parse("repo-1").unwrap(),
        worktree: Some(RepoPath::parse("/work/my repo").unwrap()),
        git_dir: RepoPath::parse("/work/my repo/.git").unwrap(),
        common_dir: RepoPath::parse("/work/my repo/.git").unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

/// A session stub (TS `sessionOf`): the service uses `info`, `engine.config` and
/// `engine.commit`.
pub struct StubSession {
    pub info: RepositoryInfo,
    pub engine: GitEngine,
}

impl SigningSession for StubSession {
    fn info(&self) -> &RepositoryInfo {
        &self.info
    }

    fn engine(&self) -> &GitEngine {
        &self.engine
    }
}

/// A stub session whose engine has `config` and, when given, `commit` (the other read ports
/// are a fake repository's, never used).
pub fn session_of(config: &FakeConfig, commit: Option<Arc<dyn CommitPort>>) -> StubSession {
    let mut engine = FakeGit::new().engine();
    engine.config = Arc::new(config.clone());
    engine.commit = commit;
    StubSession {
        info: info(),
        engine,
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `GpgPort` (TS `scriptedPort<GpgPort>('gpg')`).
    pub struct ScriptedGpg: GpgPort {
        fn list_secret_keys<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Vec<GpgKey>>>;
        fn generate_key<'a>(&'a self, spec: &'a GpgKeySpec, opts: &'a CallOptions) -> BoxFuture<'a, Result<GpgKey>>;
        fn version<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<String>>>;
    }
}

gitaverse_testing::scripted_port! {
    /// A scripted `CommitPort` (TS `{ commit: vi.fn(), verify }`).
    pub struct ScriptedCommit: CommitPort {
        fn commit<'a>(&'a self, repo: &'a RepositoryInfo, commit: &'a CommitOptions, opts: &'a CallOptions) -> BoxFuture<'a, Result<Oid>>;
        fn verify<'a>(&'a self, repo: &'a RepositoryInfo, oid: &'a Oid, opts: &'a CallOptions) -> BoxFuture<'a, Result<SignatureStatus>>;
    }
}

/// A real session over a fake repository, whose command engine's config is `config` (TS
/// `ctxOf`: the handler only uses `engine.config` and `session.info`).
pub struct HandlerRig {
    pub opened: FakeSession,
    pub config: FakeConfig,
}

impl HandlerRig {
    /// Opens the session.
    pub fn new(config: &FakeConfig) -> Self {
        let fake = FakeGit::new();
        let opened = run(open_fake_session(
            &fake,
            &FakeClock::new(),
            Arc::new(FakeMetrics::new()),
        ));
        Self {
            opened,
            config: config.clone(),
        }
    }

    /// A handler context with `cancel` as its token.
    pub fn ctx_with(&self, cancel: CancellationToken) -> CommandContext {
        let mut engine = command_engine(&self.opened.session.engine);
        engine.config = Arc::new(self.config.clone());
        CommandContext::new(
            Arc::clone(&self.opened.session),
            engine,
            cancel,
            |_| {},
            |_| {},
        )
    }

    /// A handler context.
    pub fn ctx(&self) -> CommandContext {
        self.ctx_with(CancellationToken::new())
    }
}

impl Drop for HandlerRig {
    fn drop(&mut self) {
        run(self.opened.registry.dispose());
    }
}

/// Engines over a [`FakeGit`] whose config port is a [`FakeConfig`].
struct ConfiguredFactory {
    fake: FakeGit,
    config: FakeConfig,
}

impl EngineFactory for ConfiguredFactory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(std::future::ready(Ok(self.fake.info().clone())))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        let mut engine = self.fake.engine();
        engine.config = Arc::new(self.config.clone());
        Box::pin(std::future::ready(Ok(engine)))
    }
}

/// The real command pipeline (registry with `signing_handlers`, journal, snapshots) over a
/// session of a fake repository (`/repo`) whose config is [`ExecutorRig::config`] (TS mocks
/// `executor.run`; the commands harness's fake config is a read-only read model, the tests need
/// a seedable, recording one).
pub struct ExecutorRig {
    pub sessions: Arc<RepositoryRegistry>,
    pub session: Arc<RepositorySession>,
    pub executor: Arc<CommandExecutor>,
    pub journal: Arc<UndoJournal>,
    pub config: FakeConfig,
    pub fs: Arc<InMemoryFileSystem>,
}

impl ExecutorRig {
    /// Opens the session and builds the pipeline.
    pub fn new() -> Self {
        let fake = FakeGit::new();
        let config = FakeConfig::new();
        let clock = FakeClock::new();
        let metrics = Arc::new(FakeMetrics::new());
        let fs = Arc::clone(fake.fs());
        let dyn_fs: Arc<dyn FileSystemPort> = Arc::clone(&fs) as Arc<dyn FileSystemPort>;
        let governor = Arc::new(ResourceGovernor::new(
            ResourceGovernorOptions {
                total_bytes: 64 * 1024 * 1024,
                max_cat_file_processes: 4,
                background_after: Duration::from_secs(600),
            },
            Arc::new(clock.clone()),
        ));
        let sessions = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
            engine_factory: Arc::new(ConfiguredFactory {
                fake: fake.clone(),
                config: config.clone(),
            }),
            watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
            fs: Arc::clone(&dyn_fs),
            clock: Arc::new(clock.clone()),
            metrics: Arc::clone(&metrics) as _,
            governor,
            refresh: RefreshSchedulerOptions {
                idle_refresh_index: Some(Duration::ZERO),
                prefetch_status: Some(false),
                ..RefreshSchedulerOptions::default()
            },
        }));
        let session = run(sessions.open(
            Path::new("/repo"),
            OpenOptions::default(),
            &CallOptions::default(),
        ))
        .expect("open the fake session");
        let registry = Arc::new(CommandRegistry::new());
        for h in signing_handlers() {
            registry.register(h).expect("register a handler").detach();
        }
        let journal = Arc::new(UndoJournal::new(
            Arc::new(InMemoryDocumentStore::new()) as Arc<dyn DocumentStorePort>,
            Arc::new(clock.clone()),
            Arc::clone(&dyn_fs),
        ));
        let snapshots = Arc::new(SnapshotStore::new(
            Arc::new(clock.clone()),
            SnapshotStoreOptions {
                backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&dyn_fs)))),
                max_backup_bytes: None,
                max_walk: None,
            },
        ));
        let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
            registry,
            journal: Arc::clone(&journal),
            snapshots,
            clock: Arc::new(clock),
            metrics,
            fs: dyn_fs,
        }));
        Self {
            sessions,
            session,
            executor,
            journal,
            config,
            fs,
        }
    }
}

impl Drop for ExecutorRig {
    fn drop(&mut self) {
        run(self.sessions.dispose());
    }
}
