//! Helpers shared by the host's integration tests and `gitaverse-cli`'s tests (port of
//! `host-node/src/__fixtures__/helpers.ts`; feature `test-support`). They take plain values
//! (environments, paths, a spawner): test crates are dev-dependencies only (rust-port-plan.md
//! §3), so the caller passes what its fixtures (`IsolatedGitEnv`, an executor) provide.

#![allow(
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test helpers: a broken setup fails the test loudly, as the TS helpers throw"
)]

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_adapter_os::{OsEnv, ProcessFacts};
use gitaverse_api::{ErrorDto, Spawner};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, LogRecord, LogSink, Message, Result, Secret,
};
use gitaverse_ports::{
    LanguageModelPort, ModelRequest, ModelResponse, SecretBackend, SecretStorePort,
};

use crate::{APP_NAME, Core, CoreOptions, CoreSink, LogThreshold, create_core};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The error shapes of `AppError` and of the wire `ErrorDto` (TS `ErrorLike`).
pub trait ErrorLike {
    /// The code.
    fn code_of(&self) -> ErrorCode;
    /// The English text.
    fn fallback_of(&self) -> String;
}

impl ErrorLike for AppError {
    fn code_of(&self) -> ErrorCode {
        self.code()
    }

    fn fallback_of(&self) -> String {
        self.message().fallback.to_string()
    }
}

impl ErrorLike for ErrorDto {
    fn code_of(&self) -> ErrorCode {
        self.code
    }

    fn fallback_of(&self) -> String {
        self.message.fallback.clone()
    }
}

/// Unwraps an `Ok` or fails the test (TS `must`).
pub fn must<T, E: ErrorLike>(r: std::result::Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!(
            "expected Ok, got Err {}: {}",
            e.code_of().as_str(),
            e.fallback_of()
        ),
    }
}

/// Unwraps an `Err` or fails the test (TS `mustErr`).
pub fn must_err<T, E>(r: std::result::Result<T, E>) -> E {
    match r {
        Ok(_) => panic!("expected Err, got Ok"),
        Err(e) => e,
    }
}

#[derive(Default)]
struct SinkState {
    records: Vec<LogRecord>,
    timeline: Vec<String>,
    flushes: usize,
    fail_flush: bool,
}

/// A sink that records what it is given and when it is flushed (TS `RecordingSink`).
#[derive(Default)]
pub struct RecordingSink {
    state: Mutex<SinkState>,
}

impl std::fmt::Debug for RecordingSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = lock(&self.state);
        f.debug_struct("RecordingSink")
            .field("records", &s.records.len())
            .field("flushes", &s.flushes)
            .finish()
    }
}

impl RecordingSink {
    /// An empty sink.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every record, in arrival order.
    pub fn records(&self) -> Vec<LogRecord> {
        lock(&self.state).records.clone()
    }

    /// `"flush"` markers interleaved with the `msg` of every record, in arrival order.
    pub fn timeline(&self) -> Vec<String> {
        lock(&self.state).timeline.clone()
    }

    /// How often `flush` was called.
    pub fn flushes(&self) -> usize {
        lock(&self.state).flushes
    }

    /// Makes every later `flush` fail.
    pub fn set_fail_flush(&self, fail: bool) {
        lock(&self.state).fail_flush = fail;
    }

    /// The `step` field of every `core.dispose.step` record, in order.
    pub fn steps(&self) -> Vec<String> {
        self.find("core.dispose.step")
            .iter()
            .filter_map(|r| {
                r.fields
                    .get("step")
                    .and_then(|v| v.as_str().map(str::to_owned))
            })
            .collect()
    }

    /// The records whose message is `msg`.
    pub fn find(&self, msg: &str) -> Vec<LogRecord> {
        lock(&self.state)
            .records
            .iter()
            .filter(|r| r.msg == msg)
            .cloned()
            .collect()
    }

    /// The records as JSON text (what TS `JSON.stringify(sink.records)` searched).
    pub fn records_json(&self) -> String {
        serde_json::to_string(&lock(&self.state).records).unwrap_or_default()
    }
}

impl LogSink for RecordingSink {
    fn write(&self, record: &LogRecord) -> Result<()> {
        let mut s = lock(&self.state);
        s.records.push(record.clone());
        s.timeline.push(record.msg.clone());
        Ok(())
    }
}

impl CoreSink for RecordingSink {
    fn flush(&self) -> BoxFuture<'_, Result<()>> {
        let failed = {
            let mut s = lock(&self.state);
            s.flushes += 1;
            s.timeline.push("flush".to_owned());
            s.fail_flush
        };
        Box::pin(std::future::ready(if failed {
            Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.flush", "flush failed"),
            ))
        } else {
            Ok(())
        }))
    }
}

/// An `OsEnv` whose variables, `HOME` and XDG directories are the isolated git environment's
/// (TS `isolatedNodeEnv`): `env` is the fixture's child environment, `home` its `HOME`.
pub fn isolated_os_env(env: &BTreeMap<String, String>, home: &Path) -> Arc<OsEnv> {
    let facts = ProcessFacts {
        platform: std::env::consts::OS.to_owned(),
        env: env
            .iter()
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect(),
        home_dir: home.to_string_lossy().into_owned(),
        tmp_dir: std::env::temp_dir().to_string_lossy().into_owned(),
        cpu_count: std::thread::available_parallelism().map_or(1, usize::from),
    };
    match OsEnv::from_facts(APP_NAME, facts) {
        Ok(env) => Arc::new(env),
        Err(e) => panic!("isolated_os_env: {}", e.message().fallback),
    }
}

/// The fixture git as `git_path` when it is an absolute path (else the `PATH` search finds it;
/// TS `gitPathOf`).
pub fn git_path_of(git: &OsStr) -> Option<String> {
    let path = Path::new(git);
    path.is_absolute()
        .then(|| path.to_string_lossy().into_owned())
}

static DIRS: AtomicU64 = AtomicU64::new(0);

/// A new empty directory under the system temporary directory, named `<prefix><unique>` (TS
/// `mkdtemp`). The caller removes it.
pub fn temp_dir(prefix: &str) -> PathBuf {
    let n = DIRS.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!("{prefix}{}-{n}-{nanos}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        panic!("temp_dir {}: {e}", dir.display());
    }
    dir
}

/// A real core and what its test needs (TS `bootRealCore`'s result).
#[derive(Debug)]
pub struct RealCore {
    /// The core.
    pub core: Core,
    /// Its app data directory (a fresh temporary one unless the caller chose one).
    pub app_data_dir: PathBuf,
    /// The sink that received its log records (level `debug`).
    pub sink: Arc<RecordingSink>,
}

/// The fixture parts [`boot_real_core`] needs: the isolated child environment, its `HOME` and
/// the git executable.
#[derive(Debug, Clone, Copy)]
pub struct IsolatedParts<'a> {
    /// The complete child environment.
    pub env: &'a BTreeMap<String, String>,
    /// The temporary `HOME`.
    pub home: &'a Path,
    /// The git executable.
    pub git: &'a OsStr,
}

/// The language model of a real core in tests, for both backends: every call fails, so no test
/// reaches the Anthropic API through the default client or runs the user's `claude` (a test that
/// needs answers passes a scripted model).
#[derive(Debug, Clone, Copy, Default)]
pub struct OfflineLanguageModel;

fn offline() -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new(
            "test.offlineModel",
            "Tests never reach the Anthropic API; pass a scripted model.",
        ),
    )
}

impl LanguageModelPort for OfflineLanguageModel {
    fn messages<'a>(
        &'a self,
        _req: &'a ModelRequest,
        _key: &'a Secret,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ModelResponse>> {
        Box::pin(async { Err(offline()) })
    }

    fn count_tokens<'a>(
        &'a self,
        _req: &'a ModelRequest,
        _key: &'a Secret,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(async { Err(offline()) })
    }
}

/// The secret store of a real core in tests: no keychain, so nothing is read or stored and the
/// OS keychain is never probed (a test that needs a key passes an in-memory store).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoKeychain;

const NO_KEYCHAIN: &str = "tests never use the OS keychain";

fn no_keychain() -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new("test.noKeychain", "Tests never use the OS keychain."),
    )
}

impl SecretStorePort for NoKeychain {
    fn get<'a>(
        &'a self,
        _service: &'a str,
        _account: &'a str,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async { Err(no_keychain()) })
    }

    fn set<'a>(
        &'a self,
        _service: &'a str,
        _account: &'a str,
        _value: &'a Secret,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Err(no_keychain()) })
    }

    fn delete<'a>(&'a self, _service: &'a str, _account: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Err(no_keychain()) })
    }

    fn backend(&self) -> BoxFuture<'_, SecretBackend> {
        Box::pin(async {
            SecretBackend::Unavailable {
                reason: NO_KEYCHAIN.to_owned(),
            }
        })
    }
}

/// Options of [`boot_real_core`] in the isolated environment: `isolated_os_env`, the fixture
/// git, a fresh app data directory (unless `options.app_data_dir` is set), level `debug`, a
/// recording sink, the [`OfflineLanguageModel`] for both analysis backends and [`NoKeychain`]
/// (never the real Anthropic client, the user's `claude` or the OS keychain). `customize` may change anything else (TS `extra`).
pub fn real_core_options(
    iso: IsolatedParts<'_>,
    spawn: Spawner,
    sink: &Arc<RecordingSink>,
) -> CoreOptions {
    let mut o = CoreOptions::new(spawn);
    o.env = Some(isolated_os_env(iso.env, iso.home) as _);
    o.git_path = git_path_of(iso.git);
    o.log_level = Some(LogThreshold::At(gitaverse_kernel::LogLevel::Debug));
    o.sinks = Some(vec![Arc::clone(sink) as Arc<dyn CoreSink>]);
    o.overrides.features.language_model = Some(Arc::new(OfflineLanguageModel) as _);
    o.overrides.features.claude_code = Some(Arc::new(OfflineLanguageModel) as _);
    o.overrides.features.secret_store = Some(Arc::new(NoKeychain) as _);
    o
}

/// Starts a real core (real git, real file system) in the isolated environment (TS
/// `bootRealCore`); `customize` adjusts the options (TS `extra`).
pub async fn boot_real_core(
    iso: IsolatedParts<'_>,
    spawn: Spawner,
    customize: impl FnOnce(&mut CoreOptions),
) -> RealCore {
    let sink = Arc::new(RecordingSink::new());
    let mut o = real_core_options(iso, spawn, &sink);
    customize(&mut o);
    let app_data_dir = o
        .app_data_dir
        .clone()
        .unwrap_or_else(|| temp_dir("ga-host-data-"));
    o.app_data_dir = Some(app_data_dir.clone());
    let core = must(create_core(o).await);
    RealCore {
        core,
        app_data_dir,
        sink,
    }
}
