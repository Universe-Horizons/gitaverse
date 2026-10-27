//! `serve --message-port`: the core on its own thread and executor, spoken to over the channel
//! transport by an `ApiClient` (port of `cli/serve.ts` and `cli/serve-worker.ts`; the shape an
//! embedding process uses with a core on other threads). The worker thread and `MessagePort`
//! of TS become a thread with its own [`Runtime`] and a [`ChannelTransport`] pair
//! (rust-coding-standards.md §14.9). [`serve_on_transport`] runs inside the worker;
//! [`start_core_worker`] runs in the host.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_api::methods::AppVersion;
use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ChannelTransport, ErrorDto, MessageDto, NoParams,
    Spawner, Transport,
};
use gitaverse_host::{Core, CoreOptions, LogThreshold, askpass_helper_args, create_core};
use gitaverse_kernel::{BoxFuture, ErrorCode, Release, Result};
use gitaverse_ports::EnvPort;
use serde_json::Value;
use smol::channel::{Receiver, Sender};

use crate::runtime::Runtime;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long [`CoreWorker`]'s `close` waits for the worker to end (TS `exitTimeoutMs` default).
pub const DEFAULT_EXIT_TIMEOUT: Duration = Duration::from_secs(10);

/// The core options a worker starts its core with (TS `WorkerCoreOptions`, the options that
/// could cross a thread boundary; a Rust thread can also take the environment).
#[derive(Clone, Default)]
pub struct WorkerCoreOptions {
    /// Preferred git executable.
    pub git_path: Option<String>,
    /// Per-user data directory.
    pub app_data_dir: Option<PathBuf>,
    /// Log threshold of the worker's console sink (default: `GITAVERSE_LOG`, else `warn`).
    pub log_level: Option<LogThreshold>,
    /// The environment (default: the process's).
    pub env: Option<Arc<dyn EnvPort>>,
    /// An executable that runs the askpass helper when its first argument is
    /// [`ASKPASS_HELPER_ARG`](gitaverse_host::ASKPASS_HELPER_ARG) (the `gitaverse-core`
    /// binary itself); default: the host's `gitaverse-askpass` next to the executable. Rust
    /// addition (see [`RunCliOptions::askpass_helper`](crate::RunCliOptions::askpass_helper)).
    pub askpass_helper: Option<PathBuf>,
}

impl fmt::Debug for WorkerCoreOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerCoreOptions")
            .field("git_path", &self.git_path)
            .field("app_data_dir", &self.app_data_dir)
            .field("log_level", &self.log_level)
            .field("env", &self.env.is_some())
            .field("askpass_helper", &self.askpass_helper)
            .finish()
    }
}

impl WorkerCoreOptions {
    /// The `create_core` options of these, running the core's tasks on `spawn`.
    pub fn core_options(&self, spawn: Spawner) -> CoreOptions {
        let mut o = CoreOptions::new(spawn);
        o.git_path.clone_from(&self.git_path);
        o.app_data_dir.clone_from(&self.app_data_dir);
        o.log_level = self.log_level;
        o.env.clone_from(&self.env);
        if let Some(helper) = &self.askpass_helper {
            o.askpass_helper = Some(helper.clone());
            o.askpass_helper_args = askpass_helper_args();
        }
        o
    }
}

/// What a worker tells its host once (TS `WorkerReport`).
#[derive(Debug, Clone)]
pub enum WorkerReport {
    /// The core serves: its version and protocol.
    Ready {
        /// Core version.
        version: String,
        /// API protocol.
        protocol: u32,
    },
    /// The core could not start.
    Error(ErrorDto),
}

/// The report channel of a worker (TS `parentPort.postMessage`).
#[derive(Debug, Clone)]
pub struct WorkerReporter(Sender<WorkerReport>);

impl WorkerReporter {
    /// Sends the report; only the first one is read.
    pub fn report(&self, report: WorkerReport) {
        // The host stopped listening: nobody is left to tell.
        let _ = self.0.try_send(report);
    }
}

/// What a worker's main function receives (TS `workerData`).
pub struct WorkerStart {
    /// The core options.
    pub options: WorkerCoreOptions,
    /// The worker's end of the channel transport.
    pub transport: Arc<dyn Transport>,
    /// Where readiness or the startup error goes.
    pub report: WorkerReporter,
    /// Helper threads of the worker's executor.
    pub helpers: usize,
}

impl fmt::Debug for WorkerStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerStart")
            .field("options", &self.options)
            .field("helpers", &self.helpers)
            .finish_non_exhaustive()
    }
}

/// The function a worker thread runs (TS `workerFile`); blocking, it returns when the worker is
/// done. The default is [`serve_core_worker`].
pub type WorkerMain = Arc<dyn Fn(WorkerStart) + Send + Sync>;

/// Options of [`start_core_worker`] (TS `CoreWorkerOptions`).
#[derive(Clone, Default)]
pub struct CoreWorkerOptions {
    /// The worker's core options.
    pub core: WorkerCoreOptions,
    /// How long `close` waits for the worker to end (default [`DEFAULT_EXIT_TIMEOUT`]).
    pub exit_timeout: Option<Duration>,
    /// Helper threads of the worker's executor (default [`Runtime::default_helpers`]).
    pub helpers: Option<usize>,
    /// Replaces [`serve_core_worker`] (tests; TS `workerFile`).
    pub main: Option<WorkerMain>,
}

impl fmt::Debug for CoreWorkerOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreWorkerOptions")
            .field("core", &self.core)
            .field("exit_timeout", &self.exit_timeout)
            .field("helpers", &self.helpers)
            .field("main", &self.main.is_some())
            .finish()
    }
}

/// A core served on a transport (TS `serveOnPort`'s core): the core, its attachment to the
/// transport, and the transport's close.
pub struct ServedCore {
    /// The core.
    pub core: Core,
    attachment: Option<Release>,
    closed: Receiver<()>,
    _on_close: Release,
}

impl fmt::Debug for ServedCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServedCore")
            .field("core", &self.core)
            .finish_non_exhaustive()
    }
}

impl ServedCore {
    /// Waits until the transport closes (from either side), then disposes the core.
    pub async fn run_until_closed(mut self) {
        // The sender is dropped when the transport closes.
        let _ = self.closed.recv().await;
        drop(self.attachment.take());
        self.core.dispose().await;
    }
}

/// Creates a core and serves its API on `transport` (one connection; TS `serveOnPort`).
///
/// # Errors
///
/// The error of `create_core`.
pub async fn serve_on_transport(
    transport: Arc<dyn Transport>,
    options: CoreOptions,
) -> Result<ServedCore> {
    let core = create_core(options).await?;
    let (tx, closed) = smol::channel::bounded::<()>(1);
    let on_close = transport.on_close(Box::new(move || drop(tx)));
    let attachment = core.server.attach(transport);
    Ok(ServedCore {
        core,
        attachment: Some(attachment),
        closed,
        _on_close: on_close,
    })
}

/// The default worker main (TS `serve-worker.ts`): starts an executor on this thread, creates
/// the core, serves it on the transport, reports readiness (or the startup error) and, once the
/// transport closes, disposes the core.
pub fn serve_core_worker(start: WorkerStart) {
    let runtime = Runtime::new(start.helpers);
    let spawn = runtime.spawner();
    runtime.block_on(async move {
        let WorkerStart {
            options,
            transport,
            report,
            ..
        } = start;
        let served =
            match serve_on_transport(Arc::clone(&transport), options.core_options(spawn)).await {
                Ok(served) => served,
                Err(e) => {
                    report.report(WorkerReport::Error(ErrorDto::from_app_error(&e)));
                    transport.close();
                    return;
                }
            };
        let info = served
            .core
            .client
            .call::<AppVersion>(NoParams {}, &ApiCallOptions::default())
            .await;
        report.report(match info {
            Ok(v) => WorkerReport::Ready {
                version: v.version,
                protocol: v.protocol,
            },
            Err(e) => WorkerReport::Error(e),
        });
        served.run_until_closed().await;
    });
}

/// A served core as the CLI's `serve` uses it (TS `CoreWorker` without the client): a seam, so
/// tests can stand in for the worker.
pub trait ServedWorker: Send + Sync {
    /// The core's version.
    fn version(&self) -> &str;
    /// The API protocol.
    fn protocol(&self) -> u32;
    /// Resolves with the worker's exit code once it has ended, for whatever reason (0 after a
    /// normal end, 1 after a panic).
    fn exited(&self) -> BoxFuture<'_, i32>;
    /// Closes the connection, lets the worker dispose its core and waits for it to end (at most
    /// the exit timeout). Idempotent.
    fn close(&self) -> BoxFuture<'_, ()>;
}

/// The end of a worker thread: its exit code and, after a panic, the panic's text.
struct ExitState {
    code: Mutex<Option<i32>>,
    crash: Mutex<Option<String>>,
    /// Closed (never sent on) when the thread ends.
    done: Receiver<()>,
}

impl ExitState {
    async fn wait(&self) -> i32 {
        let _ = self.done.recv().await;
        lock(&self.code).unwrap_or(1)
    }

    fn crash(&self) -> Option<String> {
        lock(&self.crash).clone()
    }
}

/// A core running on a worker thread, and the client connected to it (TS `CoreWorker`).
pub struct CoreWorker {
    client: ApiClient,
    version: String,
    protocol: u32,
    transport: Arc<ChannelTransport>,
    exit: Arc<ExitState>,
    exit_timeout: Duration,
}

impl fmt::Debug for CoreWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreWorker")
            .field("version", &self.version)
            .field("protocol", &self.protocol)
            .finish_non_exhaustive()
    }
}

impl CoreWorker {
    /// The client connected to the worker's core over the channel transport.
    pub fn client(&self) -> &ApiClient {
        &self.client
    }
}

impl ServedWorker for CoreWorker {
    fn version(&self) -> &str {
        &self.version
    }

    fn protocol(&self) -> u32 {
        self.protocol
    }

    fn exited(&self) -> BoxFuture<'_, i32> {
        Box::pin(self.exit.wait())
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.client.dispose();
            self.transport.close();
            let ended = smol::future::or(async { Some(self.exit.wait().await) }, async {
                smol::Timer::after(self.exit_timeout).await;
                None
            })
            .await;
            if ended.is_none() {
                // A Rust thread cannot be terminated (TS `worker.terminate()`): it is left to
                // end on its own.
                tracing::warn!(
                    component = "cli",
                    timeout_ms = u64::try_from(self.exit_timeout.as_millis()).unwrap_or(u64::MAX),
                    "cli.serve.workerStuck"
                );
            }
        })
    }
}

/// `Internal` `error.host.workerStartup` (TS `startupError`).
fn startup_error(reason: &str) -> ErrorDto {
    let mut e = ErrorDto::new(
        ErrorCode::Internal,
        "error.host.workerStartup",
        "The core worker could not start: {reason}",
    );
    e.message = MessageDto {
        params: Some([("reason".to_owned(), Value::from(reason))].into()),
        ..e.message
    };
    e
}

/// The text of a panic payload (`fallback` when it is neither `&str` nor `String`).
pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send), fallback: &str) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| fallback.to_owned())
}

enum First {
    Report(WorkerReport),
    Exited,
}

/// Starts a worker thread that serves a core and connects an `ApiClient` to it; the client's
/// reader runs on `spawn` (TS `startCoreWorker`).
///
/// # Errors
///
/// The worker's own startup error (for example `GitNotFound`), or `Internal`
/// (`error.host.workerStartup`) when the worker cannot run at all, ends before it is ready or
/// panics.
pub async fn start_core_worker(
    options: CoreWorkerOptions,
    spawn: Spawner,
) -> std::result::Result<CoreWorker, ErrorDto> {
    let (host_end, worker_end) = ChannelTransport::pair();
    let (report_tx, report_rx) = smol::channel::bounded::<WorkerReport>(1);
    let (done_tx, done) = smol::channel::bounded::<()>(1);
    let exit = Arc::new(ExitState {
        code: Mutex::new(None),
        crash: Mutex::new(None),
        done,
    });
    let main = options
        .main
        .clone()
        .unwrap_or_else(|| Arc::new(serve_core_worker));
    let start = WorkerStart {
        options: options.core.clone(),
        transport: worker_end,
        report: WorkerReporter(report_tx),
        helpers: options.helpers.unwrap_or_else(Runtime::default_helpers),
    };
    let ended = Arc::clone(&exit);
    let spawned = std::thread::Builder::new()
        .name("gitaverse-core-worker".to_owned())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| main(start)));
            let code = match outcome {
                Ok(()) => 0,
                Err(payload) => {
                    *lock(&ended.crash) = Some(panic_text(&*payload, "the worker failed"));
                    1
                }
            };
            *lock(&ended.code) = Some(code);
            drop(done_tx);
        });
    if spawned.is_err() {
        host_end.close();
        return Err(startup_error("the worker could not be created"));
    }
    let first = smol::future::or(
        async {
            match report_rx.recv().await {
                Ok(report) => First::Report(report),
                Err(_) => First::Exited,
            }
        },
        async {
            exit.wait().await;
            // A report sent just before the end still counts.
            match report_rx.try_recv() {
                Ok(report) => First::Report(report),
                Err(_) => First::Exited,
            }
        },
    )
    .await;
    match first {
        First::Exited => {
            host_end.close();
            Err(match exit.crash() {
                Some(crash) => startup_error(&crash),
                None => startup_error("the worker exited before it was ready"),
            })
        }
        First::Report(WorkerReport::Error(error)) => {
            host_end.close();
            exit.wait().await;
            Err(error)
        }
        First::Report(WorkerReport::Ready { version, protocol }) => {
            let client = ApiClient::new(
                Arc::clone(&host_end) as Arc<dyn Transport>,
                ApiClientOptions::new(spawn),
            );
            Ok(CoreWorker {
                client,
                version,
                protocol,
                transport: host_end,
                exit,
                exit_timeout: options.exit_timeout.unwrap_or(DEFAULT_EXIT_TIMEOUT),
            })
        }
    }
}
