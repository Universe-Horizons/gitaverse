//! [`run_cli`]: the developer CLI `gitaverse-core` (a Facade over `create_core` and the API
//! client; port of `cli/run.ts`).
//!
//! ```text
//! doctor [--json]
//! open <path> graph|refs|status|diff|history|details [--json] [view options]
//! serve --message-port [--once]
//! ```
//!
//! Exit codes: 0 success, 1 failure (an error, or a failing `doctor` check), 2 usage error, 130
//! cancelled. Errors are printed redacted on stderr (`error: <Code>: <message>`, or a JSON
//! object with `--json`); stdout carries only the command's output.

use std::ffi::OsString;
use std::fmt;
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ArgAction, CommandFactory as _, Parser, Subcommand};
use gitaverse_adapter_os::ConsoleLogSink;
use gitaverse_api::dto::{GraphRowDto, graph_rows_from_dto};
use gitaverse_api::methods::{
    AppDoctor, CommitDetails, CommitsSearch, DiffFile, DiffSummary, GraphClose, GraphOpen,
    GraphRows, HistoryFile, RefsList, ReposClose, ReposOpen, StatusGet,
};
use gitaverse_api::{
    ApiCallOptions, ApiClient, CommitDetailsParams, CommitQueryParam, CommitsSearchParams,
    DiffFileParams, DiffSpecParam, DiffSummaryParams, ErrorDto, GraphCloseParams, GraphOpenParams,
    GraphRowsParams, HistoryFileParams, MessageDto, NoParams, RefsParam, RepoIdParams,
    ReposOpenParams, Spawner,
};
use gitaverse_host::{
    CORE_VERSION, Core, CoreOptions, CoreSink, LOG_LEVEL_ENV_VAR, LogThreshold,
    askpass_helper_args, create_core,
};
use gitaverse_kernel::{BoxFuture, CancellationToken, ErrorCode, LOG_LEVELS, LogLevel};
use gitaverse_ports::EnvPort;
use serde_json::{Value, json};
use smol::future::FutureExt as _;
use tracing::Dispatch;
use tracing::instrument::WithSubscriber as _;

use crate::format::{
    format_error, format_error_json, render_details, render_diff, render_doctor, render_file_diff,
    render_graph, render_history, render_refs, render_status, to_js_json,
};
use crate::io::{CliIo, SinkStream};
use crate::serve::{
    CoreWorkerOptions, ServedWorker, WorkerCoreOptions, panic_text,
    start_core_worker as start_worker,
};

/// Exit code of a successful run (TS `exitCodes.ok`).
pub const EXIT_OK: u8 = 0;
/// Exit code of a failed command (TS `exitCodes.failure`).
pub const EXIT_FAILURE: u8 = 1;
/// Exit code of a usage error (TS `exitCodes.usage`).
pub const EXIT_USAGE: u8 = 2;
/// Exit code of a cancelled run (TS `exitCodes.cancelled`).
pub const EXIT_CANCELLED: u8 = 130;

/// The views of `open` (TS `views`).
pub const VIEWS: [&str; 6] = ["graph", "refs", "status", "diff", "history", "details"];
const DIFF_SPECS: [&str; 3] = ["worktree", "index", "head"];
const ORDERS: [&str; 3] = ["topo", "date", "auto"];
const DEFAULT_GRAPH_LIMIT: u64 = 50;
const WINDOW: u64 = 1000;
const MAX_HISTORY_LIMIT: u64 = 1000;
/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// What the CLI needs of a core: its client, its logging dispatcher and `dispose` (a seam, so
/// tests can stand in for `create_core`).
pub trait CliCore: Send + Sync {
    /// The in-process client.
    fn client(&self) -> &ApiClient;
    /// The core's logging dispatcher, under which the command runs (none: the caller's).
    fn dispatch(&self) -> Option<Dispatch> {
        None
    }
    /// Stops the core; never fails.
    fn dispose(&self) -> BoxFuture<'_, ()>;
}

impl CliCore for Core {
    fn client(&self) -> &ApiClient {
        &self.client
    }

    fn dispatch(&self) -> Option<Dispatch> {
        Some(self.deps.dispatch.clone())
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        Box::pin(Core::dispose(self))
    }
}

/// Replaces `create_core` (tests): the options in, a core or the startup error out.
pub type CreateCoreFn = Arc<
    dyn Fn(CoreOptions) -> BoxFuture<'static, Result<Box<dyn CliCore>, ErrorDto>> + Send + Sync,
>;

/// Replaces [`start_core_worker`](crate::start_core_worker) (tests): the worker options and the
/// spawner of the client in, a served worker or its startup error out.
pub type StartWorkerFn = Arc<
    dyn Fn(
            CoreWorkerOptions,
            Spawner,
        ) -> BoxFuture<'static, Result<Box<dyn ServedWorker>, ErrorDto>>
        + Send
        + Sync,
>;

/// Seams and extras of [`run_cli`] (TS `RunCliOptions`); production callers pass the spawner
/// and at most `cancel`.
#[derive(Clone)]
pub struct RunCliOptions {
    /// The executor the core and its clients run on (rust-coding-standards.md §14.8).
    pub spawn: Spawner,
    /// Cancelling it cancels the running command (exit code 130; TS `signal`).
    pub cancel: Option<CancellationToken>,
    /// The environment given to `create_core` (default: the process's).
    pub env: Option<Arc<dyn EnvPort>>,
    /// Replaces `create_core` (tests).
    pub create: Option<CreateCoreFn>,
    /// Replaces `start_core_worker` (tests).
    pub start_worker: Option<StartWorkerFn>,
    /// Worker settings handed to `start_core_worker` (TS `worker`: the Node flags of the
    /// worker; here its exit timeout and executor threads).
    pub worker: WorkerSettings,
    /// An executable that runs the askpass helper when its first argument is
    /// [`ASKPASS_HELPER_ARG`](gitaverse_host::ASKPASS_HELPER_ARG): the core's askpass bridge
    /// runs it, with that argument before the prompt, for git's and ssh's credential prompts.
    /// The binary passes itself (TS ran `process.execPath` with its helper script); `None`
    /// keeps the host's default (`gitaverse-askpass` next to the executable). Rust addition.
    pub askpass_helper: Option<PathBuf>,
}

impl fmt::Debug for RunCliOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunCliOptions")
            .field("cancel", &self.cancel.is_some())
            .field("env", &self.env.is_some())
            .field("create", &self.create.is_some())
            .field("start_worker", &self.start_worker.is_some())
            .field("worker", &self.worker)
            .field("askpass_helper", &self.askpass_helper)
            .finish_non_exhaustive()
    }
}

impl RunCliOptions {
    /// Options with every default, running the core on `spawn`.
    pub fn new(spawn: Spawner) -> Self {
        Self {
            spawn,
            cancel: None,
            env: None,
            create: None,
            start_worker: None,
            worker: WorkerSettings::default(),
            askpass_helper: None,
        }
    }
}

/// Settings of the `serve` worker that a caller may choose (TS `RunCliOptions.worker`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkerSettings {
    /// How long closing waits for the worker to end (default 10 s).
    pub exit_timeout: Option<Duration>,
    /// Helper threads of the worker's executor.
    pub helpers: Option<usize>,
}

// --- command line -------------------------------------------------------------------------------

// The help texts are commander's, byte for byte (layout, wrapping at 80 columns), except the
// `serve` lines: the TS ones describe a worker_threads `MessagePort`. A unit test checks that
// every option of the parser appears in its text.

const TOP_HELP: &str = "\
Usage: gitaverse-core [options] [command]

Developer CLI of the Gitaverse headless core.

Options:
  -V, --version                 output the version number
  --git <path>                  git executable to use
  --app-data <dir>              per-user data directory
  --log-level <level>           log level on stderr
  -h, --help                    display help for command

Commands:
  doctor [options]              Print the git installation, capabilities,
                                scheduler defaults and watcher backend.
  open [options] <path> <view>  Open a repository and print one view of it.
  serve [options]               Serve the core to an ApiClient over a channel
                                transport (demo).
  help [command]                display help for command
";

const DOCTOR_HELP: &str = "\
Usage: gitaverse-core doctor [options]

Print the git installation, capabilities, scheduler defaults and watcher
backend.

Options:
  --json      machine-readable output
  -h, --help  display help for command
";

const OPEN_HELP: &str = "\
Usage: gitaverse-core open [options] <path> <view>

Open a repository and print one view of it.

Arguments:
  path             a path inside the repository
  view             one of graph, refs, status, diff, history, details

Options:
  --json           machine-readable output
  --limit <n>      graph: commits to print (default 50)
  --order <order>  graph: commit order (choices: \"topo\", \"date\", \"auto\")
  --commit <rev>   diff, details: the commit, any revision (HEAD, HEAD~1, a
                   branch, a tag, a short id) (default: HEAD for details)
  --spec <spec>    diff: what to compare (default worktree) (choices:
                   \"worktree\", \"index\", \"head\")
  --file <path>    history: the file; diff: print this file only
  -h, --help       display help for command
";

const SERVE_HELP: &str = "\
Usage: gitaverse-core serve [options]

Serve the core to an ApiClient over a channel transport (demo).

Options:
  --message-port  serve over a message channel
  --once          report readiness and shut down (smoke test)
  -h, --help      display help for command
";

/// The command line (TS commander program).
#[derive(Debug, Parser)]
#[command(
    name = "gitaverse-core",
    about = "Developer CLI of the Gitaverse headless core.",
    override_usage = "gitaverse-core [options] [command]",
    help_template = TOP_HELP,
    disable_version_flag = true,
    disable_help_flag = true,
    disable_help_subcommand = true,
    disable_colored_help = true
)]
struct Cli {
    /// output the version number
    #[arg(short = 'V', long = "version", action = ArgAction::SetTrue)]
    version: bool,
    /// git executable to use
    #[arg(long = "git", value_name = "path", global = true)]
    git: Option<String>,
    /// per-user data directory
    #[arg(long = "app-data", value_name = "dir", global = true)]
    app_data: Option<PathBuf>,
    /// log level on stderr
    #[arg(long = "log-level", value_name = "level", global = true, value_parser = log_level_arg)]
    log_level: Option<LogThreshold>,
    /// display help for command
    #[arg(short = 'h', long = "help", action = ArgAction::Help)]
    help: Option<bool>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print the git installation, capabilities, scheduler defaults and watcher backend.
    #[command(
        override_usage = "gitaverse-core doctor [options]",
        help_template = DOCTOR_HELP,
        disable_help_flag = true
    )]
    Doctor {
        /// machine-readable output
        #[arg(long)]
        json: bool,
        /// display help for command
        #[arg(short = 'h', long = "help", action = ArgAction::Help)]
        help: Option<bool>,
        #[arg(hide = true)]
        extra: Vec<OsString>,
    },
    /// Open a repository and print one view of it.
    #[command(
        override_usage = "gitaverse-core open [options] <path> <view>",
        help_template = OPEN_HELP,
        disable_help_flag = true
    )]
    Open {
        /// a path inside the repository
        #[arg(value_name = "path")]
        path: PathBuf,
        /// one of graph, refs, status, diff, history, details
        #[arg(value_name = "view")]
        view: String,
        #[arg(hide = true)]
        extra: Vec<OsString>,
        /// machine-readable output
        #[arg(long)]
        json: bool,
        /// graph: commits to print (default 50)
        #[arg(long, value_name = "n", value_parser = positive_int, allow_hyphen_values = true)]
        limit: Option<u64>,
        /// graph: commit order (choices: "topo", "date", "auto")
        #[arg(long, value_name = "order", value_parser = order_arg)]
        order: Option<String>,
        /// diff, details: the commit, any revision (default: HEAD for details)
        #[arg(long, value_name = "rev")]
        commit: Option<String>,
        /// diff: what to compare (default worktree) (choices: "worktree", "index", "head")
        #[arg(long, value_name = "spec", value_parser = spec_arg)]
        spec: Option<String>,
        /// history: the file; diff: print this file only
        #[arg(long, value_name = "path")]
        file: Option<String>,
        /// display help for command
        #[arg(short = 'h', long = "help", action = ArgAction::Help)]
        help: Option<bool>,
    },
    /// Serve the core over a channel transport (demo).
    #[command(
        override_usage = "gitaverse-core serve [options]",
        help_template = SERVE_HELP,
        disable_help_flag = true
    )]
    Serve {
        /// serve over a message channel
        #[arg(long = "message-port")]
        message_port: bool,
        /// report readiness and shut down (smoke test)
        #[arg(long)]
        once: bool,
        /// display help for command
        #[arg(short = 'h', long = "help", action = ArgAction::Help)]
        help: Option<bool>,
        #[arg(hide = true)]
        extra: Vec<OsString>,
    },
    /// display help for command
    #[command(override_usage = "gitaverse-core help [command]")]
    Help {
        #[arg(value_name = "command")]
        command: Option<String>,
    },
}

/// `--limit`: a positive safe integer (TS `positiveInt`).
fn positive_int(text: &str) -> Result<u64, String> {
    let ok = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    match text.parse::<u64>() {
        Ok(n) if ok && (1..=MAX_SAFE_INTEGER).contains(&n) => Ok(n),
        _ => Err("must be a positive integer.".to_owned()),
    }
}

/// `--log-level`: a level name in any case, or `silent` (TS `logLevelArg`).
fn log_level_arg(text: &str) -> Result<LogThreshold, String> {
    LogThreshold::parse(&text.to_lowercase()).ok_or_else(|| {
        let names: Vec<&str> = LOG_LEVELS.iter().map(|l| l.as_str()).collect();
        format!("must be one of {}, silent.", names.join(", "))
    })
}

fn choice(text: &str, allowed: &[&str]) -> Result<String, String> {
    if allowed.contains(&text) {
        Ok(text.to_owned())
    } else {
        Err(format!("Allowed choices are {}.", allowed.join(", ")))
    }
}

fn order_arg(text: &str) -> Result<String, String> {
    choice(text, &ORDERS)
}

fn spec_arg(text: &str) -> Result<String, String> {
    choice(text, &DIFF_SPECS)
}

/// A context value of a `clap` error as text.
fn context(e: &clap::Error, kind: ContextKind) -> Option<String> {
    match e.get(kind)? {
        ContextValue::String(s) => Some(s.clone()),
        ContextValue::Strings(v) => v.first().cloned(),
        _ => None,
    }
}

/// The commander wording of a usage error (`error: unknown option '--bogus'`); other errors
/// keep `clap`'s text.
fn usage_message(e: &clap::Error) -> String {
    let arg = context(e, ContextKind::InvalidArg).unwrap_or_default();
    let value = context(e, ContextKind::InvalidValue).unwrap_or_default();
    let commander = match e.kind() {
        ErrorKind::UnknownArgument => Some(format!("error: unknown option '{arg}'")),
        ErrorKind::InvalidSubcommand => context(e, ContextKind::InvalidSubcommand)
            .map(|sub| format!("error: unknown command '{sub}'")),
        ErrorKind::ValueValidation => {
            let reason = std::error::Error::source(e)
                .map(ToString::to_string)
                .unwrap_or_default();
            Some(format!(
                "error: option '{arg}' argument '{value}' is invalid. {reason}"
            ))
        }
        ErrorKind::InvalidValue if value.is_empty() => {
            Some(format!("error: option '{arg}' argument missing"))
        }
        ErrorKind::MissingRequiredArgument => {
            let name = arg.trim_start_matches('<').trim_end_matches('>');
            Some(format!("error: missing required argument '{name}'"))
        }
        _ => None,
    };
    commander.map_or_else(|| e.render().to_string(), |m| format!("{m}\n"))
}

/// The help of the command `path` (`[]`: the program), or `None` for an unknown command.
fn help_of(path: Option<&str>) -> Option<String> {
    let mut cmd = Cli::command();
    cmd.build();
    match path {
        None => Some(cmd.render_help().to_string()),
        Some(name) => cmd
            .find_subcommand_mut(name)
            .map(|sub| sub.render_help().to_string()),
    }
}

fn too_many(command: &str, expected: usize, got: usize) -> String {
    let s = if expected == 1 { "" } else { "s" };
    format!(
        "error: too many arguments for '{command}'. Expected {expected} argument{s} but got {got}.\n"
    )
}

// --- running ------------------------------------------------------------------------------------

/// The global options (TS `Globals`).
#[derive(Debug, Clone)]
struct Globals {
    git: Option<String>,
    app_data: Option<PathBuf>,
    log_level: Option<LogThreshold>,
}

/// The options of `open` (TS `OpenOptions`).
#[derive(Debug, Clone, Default)]
struct OpenOptions {
    json: bool,
    limit: Option<u64>,
    order: Option<String>,
    commit: Option<String>,
    spec: Option<String>,
    file: Option<String>,
}

fn failure_code(error: &ErrorDto) -> u8 {
    if error.code == ErrorCode::Cancelled {
        EXIT_CANCELLED
    } else {
        EXIT_FAILURE
    }
}

/// `Internal` `error.host.unexpected`: a defect (a panic) reported redacted instead of crashing.
pub(crate) fn unexpected(text: &str) -> ErrorDto {
    let mut e = ErrorDto::new(
        ErrorCode::Internal,
        "error.host.unexpected",
        "Unexpected failure: {error}",
    );
    e.message = MessageDto {
        params: Some([("error".to_owned(), Value::from(text))].into()),
        ..e.message
    };
    e
}

/// The state of one run.
struct Run<'a> {
    io: &'a CliIo,
    options: &'a RunCliOptions,
}

impl Run<'_> {
    fn report(&self, error: &ErrorDto, json: bool) -> u8 {
        let text = if json {
            format_error_json(error)
        } else {
            format_error(error)
        };
        self.io.stderr.write(&format!("{text}\n"));
        failure_code(error)
    }

    fn call_options(&self) -> ApiCallOptions {
        ApiCallOptions {
            cancel: self.options.cancel.clone(),
            ..ApiCallOptions::default()
        }
    }

    fn cancelled(&self) -> bool {
        self.options
            .cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
    }

    /// The CLI is quiet by default (`error`): expected failures such as "not a repository" are
    /// reported once, as the command's error. `--log-level` or `GITAVERSE_LOG` turns logs on.
    /// An injected environment never falls back to the process's.
    fn log_level_of(&self, g: &Globals) -> Option<LogThreshold> {
        if g.log_level.is_some() {
            return g.log_level;
        }
        let from_env = match &self.options.env {
            Some(env) => env.get(LOG_LEVEL_ENV_VAR),
            None => std::env::var(LOG_LEVEL_ENV_VAR).ok(),
        };
        match from_env {
            Some(v) if !v.is_empty() => None,
            _ => Some(LogThreshold::At(LogLevel::Error)),
        }
    }

    fn core_options(&self, g: &Globals) -> CoreOptions {
        let mut o = CoreOptions::new(Arc::clone(&self.options.spawn));
        o.git_path.clone_from(&g.git);
        o.app_data_dir.clone_from(&g.app_data);
        o.log_level = self.log_level_of(g);
        o.env.clone_from(&self.options.env);
        if let Some(helper) = &self.options.askpass_helper {
            o.askpass_helper = Some(helper.clone());
            o.askpass_helper_args = askpass_helper_args();
        }
        // The core's subscriber filters by level; the sink writes what it is given.
        let sink = ConsoleLogSink::new(
            Arc::new(SinkStream(Arc::clone(&self.io.stderr))),
            Some(LogLevel::Trace),
        );
        o.sinks = Some(vec![Arc::new(sink) as Arc<dyn CoreSink>]);
        o
    }

    /// Starts a core, runs `f`, and always disposes the core (TS `withCore`). A panic of `f` is
    /// reported as `Internal` after the core is disposed.
    async fn with_core<F, Fut>(&self, g: &Globals, json: bool, f: F) -> u8
    where
        F: FnOnce(Arc<dyn CliCore>) -> Fut,
        Fut: Future<Output = u8>,
    {
        if self.cancelled() {
            return EXIT_CANCELLED;
        }
        let options = self.core_options(g);
        let created = match &self.options.create {
            Some(create) => create(options).await,
            None => create_core(options)
                .await
                .map(|core| Box::new(core) as Box<dyn CliCore>)
                .map_err(|e| ErrorDto::from_app_error(&e)),
        };
        let core: Arc<dyn CliCore> = match created {
            Ok(core) => Arc::from(core),
            Err(e) => return self.report(&e, json),
        };
        let run = std::panic::AssertUnwindSafe(f(Arc::clone(&core))).catch_unwind();
        let outcome = match core.dispatch() {
            Some(dispatch) => run.with_subscriber(dispatch).await,
            None => run.await,
        };
        core.dispose().await;
        match outcome {
            Ok(code) => code,
            Err(panic) => self.report(&unexpected(&panic_text(&*panic, "panic")), false),
        }
    }

    async fn doctor(&self, g: &Globals, json: bool) -> u8 {
        let opts = self.call_options();
        self.with_core(g, json, |core| async move {
            match core.client().call::<AppDoctor>(NoParams {}, &opts).await {
                Err(e) => self.report(&e, json),
                Ok(r) => {
                    self.io.stdout.write(&if json {
                        format!("{}\n", to_js_json(&r))
                    } else {
                        render_doctor(&r.version, r.protocol, &r.checks)
                    });
                    if r.checks.iter().all(|c| c.ok) {
                        EXIT_OK
                    } else {
                        EXIT_FAILURE
                    }
                }
            }
        })
        .await
    }

    async fn open(&self, g: &Globals, path: &Path, view: &str, o: OpenOptions) -> u8 {
        if !VIEWS.contains(&view) {
            self.io.stderr.write(&format!(
                "error: unknown view \"{view}\" (expected {})\n",
                VIEWS.join(", ")
            ));
            return EXIT_USAGE;
        }
        if view == "history" && o.file.is_none() {
            self.io
                .stderr
                .write("error: the history view needs --file <path>\n");
            return EXIT_USAGE;
        }
        let json = o.json;
        // The API wants absolute paths; relative ones (`.`) mean the CLI's working directory.
        let path = resolve_path(path);
        self.with_core(g, json, |core| async move {
            self.run_view(core.client(), &path, view, &o).await
        })
        .await
    }

    async fn serve(&self, g: &Globals, once: bool) -> u8 {
        let options = CoreWorkerOptions {
            core: WorkerCoreOptions {
                git_path: g.git.clone(),
                app_data_dir: g.app_data.clone(),
                log_level: g.log_level,
                env: self.options.env.clone(),
                askpass_helper: self.options.askpass_helper.clone(),
            },
            exit_timeout: self.options.worker.exit_timeout,
            helpers: self.options.worker.helpers,
            main: None,
        };
        let spawn = Arc::clone(&self.options.spawn);
        let started = match &self.options.start_worker {
            Some(start) => start(options, spawn).await,
            None => start_worker(options, spawn)
                .await
                .map(|w| Box::new(w) as Box<dyn ServedWorker>),
        };
        let worker = match started {
            Ok(worker) => worker,
            Err(e) => return self.report(&e, true),
        };
        self.io.stdout.write(&format!(
            "{{\"serving\":\"message-port\",\"version\":{},\"protocol\":{}}}\n",
            to_js_json(worker.version()),
            worker.protocol()
        ));
        let exited = if once {
            None
        } else {
            let aborted = async {
                match &self.options.cancel {
                    Some(cancel) => {
                        cancel.cancelled().await;
                    }
                    None => std::future::pending::<()>().await,
                }
                None
            };
            smol::future::or(aborted, async { Some(worker.exited().await) }).await
        };
        worker.close().await;
        if let Some(exit_code) = exited {
            // The worker died on its own: there is nothing left to serve.
            let mut e = ErrorDto::new(
                ErrorCode::Internal,
                "error.host.workerExited",
                "The core worker exited with code {exitCode}.",
            );
            e.message = MessageDto {
                params: Some([("exitCode".to_owned(), Value::from(exit_code))].into()),
                ..e.message
            };
            return self.report(&e, true);
        }
        if self.cancelled() {
            EXIT_CANCELLED
        } else {
            EXIT_OK
        }
    }

    fn out<T: serde::Serialize + ?Sized>(
        &self,
        json: bool,
        text: impl FnOnce() -> String,
        value: &T,
    ) {
        self.io.stdout.write(&if json {
            format!("{}\n", to_js_json(value))
        } else {
            text()
        });
    }

    /// Opens `path`, prints `view`, closes the repository (TS `runView`).
    async fn run_view(&self, client: &ApiClient, path: &str, view: &str, o: &OpenOptions) -> u8 {
        let opts = self.call_options();
        let opened = client
            .call::<ReposOpen>(
                ReposOpenParams {
                    path: path.to_owned(),
                    visibility: None,
                },
                &opts,
            )
            .await;
        let repo_id = match opened {
            Ok(r) => r.repo_id,
            Err(e) => return self.report(&e, o.json),
        };
        let result = self.view(client, &repo_id, view, o, &opts).await;
        let _ = client
            .call::<ReposClose>(
                RepoIdParams {
                    repo_id: repo_id.clone(),
                },
                &ApiCallOptions::default(),
            )
            .await;
        match result {
            Ok(()) => EXIT_OK,
            Err(e) => self.report(&e, o.json),
        }
    }

    async fn view(
        &self,
        client: &ApiClient,
        repo_id: &str,
        view: &str,
        o: &OpenOptions,
        opts: &ApiCallOptions,
    ) -> Result<(), ErrorDto> {
        let id = || RepoIdParams {
            repo_id: repo_id.to_owned(),
        };
        let json = o.json;
        match view {
            "status" => {
                let r = client.call::<StatusGet>(id(), opts).await?;
                self.out(json, || render_status(&r), &r);
            }
            "refs" => {
                let r = client.call::<RefsList>(id(), opts).await?;
                self.out(json, || render_refs(&r), &r);
            }
            "graph" => {
                let limit = o.limit.unwrap_or(DEFAULT_GRAPH_LIMIT);
                // The wire field is a u32; a larger limit (up to the safe-integer maximum the
                // option accepts) is sent as u32::MAX, which the server refuses as
                // `InvalidArgument` (above its 10,000,000 cap), as TS refused the value itself.
                let initial_limit = u32::try_from(limit).unwrap_or(u32::MAX);
                let mut params = json!({ "repoId": repo_id, "initialLimit": initial_limit });
                if let Some(order) = &o.order {
                    params["order"] = json!(order);
                }
                // The order is the wire string (its type belongs to the application layer).
                let params: GraphOpenParams = serde_json::from_value(params)
                    .map_err(|e| unexpected(&format!("graph.open parameters: {e}")))?;
                let handle = client.call::<GraphOpen>(params, opts).await?;
                let mut rows: Vec<GraphRowDto> = Vec::new();
                let end = handle.total.min(limit);
                let mut from = 0;
                while from < end {
                    let to = end.min(from + WINDOW);
                    let w = client
                        .call::<GraphRows>(
                            GraphRowsParams {
                                handle: handle.id.clone(),
                                from,
                                to,
                            },
                            opts,
                        )
                        .await?;
                    rows.extend(graph_rows_from_dto(&w));
                    from += WINDOW;
                }
                let _ = client
                    .call::<GraphClose>(
                        GraphCloseParams {
                            handle: handle.id.clone(),
                        },
                        &ApiCallOptions::default(),
                    )
                    .await;
                if json {
                    self.io.stdout.write(&format!(
                        "{{\"handle\":{},\"rows\":{}}}\n",
                        to_js_json(&handle),
                        to_js_json(&rows)
                    ));
                } else {
                    self.io.stdout.write(&render_graph(&rows));
                }
            }
            "diff" => {
                let spec = diff_spec(client, repo_id, o, opts).await?;
                if let Some(file) = &o.file {
                    let r = client
                        .call::<DiffFile>(
                            DiffFileParams {
                                repo_id: repo_id.to_owned(),
                                spec,
                                path: file.clone(),
                                options: None,
                            },
                            opts,
                        )
                        .await?;
                    self.out(json, || render_file_diff(&r), &r);
                } else {
                    let r = client
                        .call::<DiffSummary>(
                            DiffSummaryParams {
                                repo_id: repo_id.to_owned(),
                                spec,
                                options: None,
                            },
                            opts,
                        )
                        .await?;
                    self.out(json, || render_diff(&r), &r);
                }
            }
            "history" => {
                let limit = o
                    .limit
                    .map(|l| u32::try_from(l.min(MAX_HISTORY_LIMIT)).unwrap_or(u32::MAX));
                let r = client
                    .call::<HistoryFile>(
                        HistoryFileParams {
                            repo_id: repo_id.to_owned(),
                            path: o.file.clone().unwrap_or_default(),
                            cursor: None,
                            limit,
                        },
                        opts,
                    )
                    .await?;
                self.out(json, || render_history(&r.items), &r);
            }
            _ => {
                let oid = commit_oid(client, repo_id, o, opts).await?;
                let r = client
                    .call::<CommitDetails>(
                        CommitDetailsParams {
                            repo_id: repo_id.to_owned(),
                            oid,
                        },
                        opts,
                    )
                    .await?;
                self.out(json, || render_details(&r), &r);
            }
        }
        Ok(())
    }
}

/// The commit of `details`: `--commit` resolved, else HEAD from the status.
async fn commit_oid(
    client: &ApiClient,
    repo_id: &str,
    o: &OpenOptions,
    opts: &ApiCallOptions,
) -> Result<String, ErrorDto> {
    if let Some(rev) = &o.commit {
        return resolve_commit(client, repo_id, rev, opts).await;
    }
    let status = client
        .call::<StatusGet>(
            RepoIdParams {
                repo_id: repo_id.to_owned(),
            },
            opts,
        )
        .await?;
    status.head.oid.ok_or_else(|| {
        ErrorDto::new(
            ErrorCode::NotFound,
            "error.host.noHead",
            "The repository has no commits yet.",
        )
    })
}

/// What `diff` compares: `--commit` (resolved) against its parent, else `--spec` (default
/// worktree).
async fn diff_spec(
    client: &ApiClient,
    repo_id: &str,
    o: &OpenOptions,
    opts: &ApiCallOptions,
) -> Result<DiffSpecParam, ErrorDto> {
    if let Some(rev) = &o.commit {
        return Ok(DiffSpecParam::Commit {
            oid: resolve_commit(client, repo_id, rev, opts).await?,
            parent: None,
        });
    }
    Ok(match o.spec.as_deref() {
        Some("index") => DiffSpecParam::Index {},
        Some("head") => DiffSpecParam::Head {},
        _ => DiffSpecParam::Worktree {},
    })
}

/// `InvalidArgument` / `NotFound` `error.host.badRevision`: `--commit` names no single commit.
fn bad_revision(code: ErrorCode, fallback: &str, rev: &str) -> ErrorDto {
    let mut e = ErrorDto::new(code, "error.host.badRevision", fallback);
    e.message = MessageDto {
        params: Some([("revision".to_owned(), Value::from(rev))].into()),
        ..e.message
    };
    e
}

/// Whether `rev` can name more than one commit: a range (`a..b`, `a...b`), a negation (`^a`) or
/// a parent shorthand (`a^@`, `a^!`, `a^-`). Walking one of those would print some commit of
/// the set as if it were the one asked for.
fn names_a_set(rev: &str) -> bool {
    rev.contains("..")
        || rev.starts_with('^')
        || rev.ends_with("^@")
        || rev.ends_with("^!")
        || rev
            .rsplit_once("^-")
            .is_some_and(|(_, n)| n.bytes().all(|b| b.is_ascii_digit()))
}

/// The full object id of the commit `rev` names (`HEAD`, `HEAD~1`, a branch or tag, a short
/// id). The API takes only full ids, and has no rev-parse method, so the revision goes to
/// `commits.search` as its only starting point with a page of one: the first commit of that
/// walk is the revision itself. The core runs it as a revision argument (never as an option),
/// and text starting with `-` is refused here before any call, so it never reaches git.
async fn resolve_commit(
    client: &ApiClient,
    repo_id: &str,
    rev: &str,
    opts: &ApiCallOptions,
) -> Result<String, ErrorDto> {
    if rev.is_empty() || rev.starts_with('-') || names_a_set(rev) {
        return Err(bad_revision(
            ErrorCode::InvalidArgument,
            "Not a single commit: {revision}",
            rev,
        ));
    }
    let found = client
        .call::<CommitsSearch>(
            CommitsSearchParams {
                repo_id: repo_id.to_owned(),
                query: CommitQueryParam {
                    refs: Some(RefsParam::Revs(vec![rev.to_owned()])),
                    ..CommitQueryParam::default()
                },
                cursor: None,
                limit: Some(1),
            },
            opts,
        )
        .await?;
    found
        .items
        .into_iter()
        .next()
        .map(|c| c.oid)
        .ok_or_else(|| {
            bad_revision(
                ErrorCode::NotFound,
                "The revision {revision} names no commit.",
                rev,
            )
        })
}

/// `path` made absolute against the working directory and normalised lexically, as Node's
/// `path.resolve` does (`a/../b` is `b`; symbolic links are not followed).
pub(crate) fn resolve_path(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}

/// Runs the CLI with `args` (without the program name), writing to `io`, and returns the exit
/// code; never fails and never panics (a defect is reported as `Internal`; TS `runCli`).
pub async fn run_cli<I, T>(args: I, io: &CliIo, options: RunCliOptions) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let argv: Vec<OsString> = std::iter::once(OsString::from("gitaverse-core"))
        .chain(args.into_iter().map(Into::into))
        .collect();
    let run = Run {
        io,
        options: &options,
    };
    let outcome = std::panic::AssertUnwindSafe(dispatch(&run, argv))
        .catch_unwind()
        .await;
    outcome.unwrap_or_else(|panic| {
        // Defensive: a defect outside a command. Print it redacted.
        io.stderr.write(&format!(
            "{}\n",
            format_error(&unexpected(&panic_text(&*panic, "panic")))
        ));
        EXIT_FAILURE
    })
}

async fn dispatch(run: &Run<'_>, argv: Vec<OsString>) -> u8 {
    let io = run.io;
    let cli = match Cli::try_parse_from(argv) {
        Ok(cli) => cli,
        Err(e) if e.kind() == ErrorKind::DisplayHelp => {
            // help is a success, written to stdout.
            io.stdout.write(&e.render().to_string());
            return EXIT_OK;
        }
        Err(e) => {
            io.stderr.write(&usage_message(&e));
            return EXIT_USAGE;
        }
    };
    if cli.version {
        io.stdout.write(&format!("{CORE_VERSION}\n"));
        return EXIT_OK;
    }
    let globals = Globals {
        git: cli.git,
        app_data: cli.app_data,
        log_level: cli.log_level,
    };
    match cli.command {
        None => {
            // commander shows the help on stderr when no command is given.
            io.stderr.write(&help_of(None).unwrap_or_default());
            EXIT_USAGE
        }
        Some(Command::Help { command }) => {
            if let Some(help) = help_of(command.as_deref()) {
                io.stdout.write(&help);
                EXIT_OK
            } else {
                io.stderr.write(&format!(
                    "error: unknown command '{}'\n",
                    command.unwrap_or_default()
                ));
                EXIT_USAGE
            }
        }
        Some(Command::Doctor { json, extra, .. }) => {
            if !extra.is_empty() {
                io.stderr.write(&too_many("doctor", 0, extra.len()));
                return EXIT_USAGE;
            }
            run.doctor(&globals, json).await
        }
        Some(Command::Open {
            path,
            view,
            extra,
            json,
            limit,
            order,
            commit,
            spec,
            file,
            ..
        }) => {
            if !extra.is_empty() {
                io.stderr.write(&too_many("open", 2, 2 + extra.len()));
                return EXIT_USAGE;
            }
            let o = OpenOptions {
                json,
                limit,
                order,
                commit,
                spec,
                file,
            };
            run.open(&globals, &path, &view, o).await
        }
        Some(Command::Serve {
            message_port,
            once,
            extra,
            ..
        }) => {
            if !extra.is_empty() {
                io.stderr.write(&too_many("serve", 0, extra.len()));
                return EXIT_USAGE;
            }
            if !message_port {
                io.stderr
                    .write("error: required option '--message-port' not specified\n");
                return EXIT_USAGE;
            }
            run.serve(&globals, once).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_int_takes_safe_positive_integers_only() {
        assert_eq!(positive_int("1"), Ok(1));
        assert_eq!(positive_int("9007199254740991"), Ok(MAX_SAFE_INTEGER));
        for bad in ["0", "", "abc", "1.5", "-3", "+3", "9007199254740992", " 1"] {
            assert!(positive_int(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn paths_resolve_lexically_against_the_working_directory() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(resolve_path(Path::new(".")), cwd.to_string_lossy());
        assert_eq!(
            resolve_path(Path::new("some dir/../other dir")),
            cwd.join("other dir").to_string_lossy()
        );
        #[cfg(unix)]
        assert_eq!(resolve_path(Path::new("/a/./b/../c")), "/a/c");
    }

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_option_appears_in_the_help_text_of_its_command() {
        let mut cmd = Cli::command();
        cmd.build();
        let top = help_of(None).unwrap();
        assert_eq!(top, TOP_HELP);
        for arg in cmd.get_arguments().filter(|a| !a.is_hide_set()) {
            let long = arg.get_long().unwrap();
            assert!(top.contains(&format!("--{long}")), "--{long}");
        }
        for sub in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
            let help = help_of(Some(sub.get_name())).unwrap();
            assert!(top.contains(&format!("  {} [options]", sub.get_name())));
            for arg in sub
                .get_arguments()
                .filter(|a| !a.is_hide_set() && !a.is_global_set())
            {
                let shown = arg.get_long().map_or_else(
                    || format!("  {}", arg.get_value_names().unwrap()[0]),
                    |long| format!("--{long}"),
                );
                assert!(help.contains(&shown), "{}: {shown}", sub.get_name());
            }
        }
    }
}
