//! [`ClaudeCodeCli`]: [`LanguageModelPort`] over the Claude Code CLI in headless mode
//! (`claude -p`), using the user's own Claude Code login (ADR-0007, "The Claude Code backend").
//!
//! - **One locked-down invocation.** Every run passes no tools (`--tools ""`), no MCP servers
//!   (`--strict-mcp-config`), no setting sources (`--setting-sources ""`), no session
//!   persistence, the model, an explicit effort, a spending cap (`--max-budget-usd`) and a turn
//!   cap. It never passes `--bare`, which skips the OAuth login.
//! - **A private working directory.** The child runs in a fresh `0700` directory under the
//!   temporary directory, deleted afterwards, so no repository `CLAUDE.md` or project settings
//!   apply.
//! - **The prompt on stdin.** Only the fixed system prompt and the schema go on the command line;
//!   their size is checked against the smallest platform limit before anything is spawned.
//! - **The login, never a key.** The OS spawner removes `ANTHROPIC_API_KEY` and
//!   `ANTHROPIC_AUTH_TOKEN` from every child, and this adapter removes them too, so the CLI
//!   always uses its own login.
//! - **No retries.** A failure is reported once; a timeout or a cancel kills the process tree and
//!   is marked `maybeCharged`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_lite::StreamExt as _;
use gitaverse_kernel::{
    BoxFuture, BoxStream, CallOptions, CancellationToken, ErrorCode, Result, Secret, TimerSource,
};
use gitaverse_ports::{
    BackendLogin, BackendStatus, ClockPort, EnvPort, KillMode, LanguageModelPort, ModelRequest,
    ModelResponse, ModelStopReason, ModelUsage, ProcessExit, ProcessSpawnerPort, ProcessSpec,
    ProcessStdin,
};
use serde_json::Value;

use crate::cli_errors::{
    Spent, api_status, argv_too_large, bad_output, exited, failed, max_turns, no_count, not_found,
    not_logged_in, over_budget, timed_out, workdir,
};

/// The program name looked up on the search path.
pub const CLI_PROGRAM: &str = "claude";

/// Deadline of one analysis: a high-effort answer can take minutes.
pub const CLI_TIMEOUT: Duration = Duration::from_secs(600);

/// Deadline of each status probe (`claude --version`, `claude auth status`).
pub const CLI_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Largest stdout read.
pub const CLI_MAX_OUTPUT: usize = 4 * 1024 * 1024;

/// Largest stderr kept (its tail explains a failed exit).
const CLI_MAX_STDERR: usize = 64 * 1024;

/// Turns one run may take: structured output takes two (the answer, then the structured-output
/// tool call), and the rest allow one schema retry.
pub const CLI_MAX_TURNS: u32 = 4;

/// The cap of one command-line string on Linux (`MAX_ARG_STRLEN`, 32 pages).
pub const MAX_ARG_STRLEN: usize = 128 * 1024;

/// The cap of a whole command line on Windows (`CreateProcess`, in UTF-16 units). The argument
/// list must stay below it on every platform, so it is the budget the adapter enforces.
pub const MAX_COMMAND_LINE: usize = 32 * 1024;

/// The spending cap used when the request names none.
pub const DEFAULT_BUDGET_MICRO_USD: u64 = 500_000;

/// The cost label of this backend.
pub const COST_LABEL: &str = "reported by Claude Code (may be covered by your subscription)";

/// Directories searched after `PATH`, relative to the home directory: the native installer's
/// and the old local installer's.
pub const EXTRA_DIRS: [&str; 2] = [".local/bin", ".claude/local"];

/// Settings of [`ClaudeCodeCli`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeCodeOptions {
    /// The program name (or an absolute path).
    pub program: String,
    /// The search path given to the child (`PATH`). `None` uses the host's `PATH` followed by
    /// [`EXTRA_DIRS`] under the home directory; tests set a directory holding a fake program.
    pub search_path: Option<String>,
    /// Deadline of one analysis.
    pub timeout: Duration,
    /// Deadline of each status probe.
    pub probe_timeout: Duration,
    /// Largest stdout read.
    pub max_output: usize,
}

impl Default for ClaudeCodeOptions {
    /// The production settings: `claude` on the user's search path, 600 s, 20 s probes, 4 MiB.
    fn default() -> Self {
        Self {
            program: CLI_PROGRAM.to_owned(),
            search_path: None,
            timeout: CLI_TIMEOUT,
            probe_timeout: CLI_PROBE_TIMEOUT,
            max_output: CLI_MAX_OUTPUT,
        }
    }
}

/// The Claude Code CLI backend.
pub struct ClaudeCodeCli {
    spawner: Arc<dyn ProcessSpawnerPort>,
    env: Arc<dyn EnvPort>,
    clock: Arc<dyn ClockPort>,
    options: ClaudeCodeOptions,
}

impl std::fmt::Debug for ClaudeCodeCli {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeCodeCli")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

/// A fresh `0700` directory, removed with everything in it when dropped.
struct PrivateDir(PathBuf);

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

impl PrivateDir {
    fn create(parent: &Path, clock: &dyn ClockPort) -> Result<Self> {
        let mut last = None;
        for _ in 0..8 {
            let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let name = format!(
                "gitaverse-claude-{}-{}-{n}",
                std::process::id(),
                clock.now().as_nanos()
            );
            let path = parent.join(name);
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) => last = Some(e),
            }
        }
        let e = last.unwrap_or_else(|| std::io::Error::other("no attempt"));
        Err(workdir(&e))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What one child run produced.
struct RunOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit: ProcessExit,
    overflow: bool,
}

/// Reads `stream` keeping at most `cap` bytes; `on_overflow` runs once when the cap is passed.
async fn read_capped(
    mut stream: BoxStream<'static, Vec<u8>>,
    cap: usize,
    on_overflow: impl Fn(),
) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut overflow = false;
    while let Some(chunk) = stream.next().await {
        if overflow {
            continue;
        }
        if out.len() + chunk.len() > cap {
            overflow = true;
            on_overflow();
            continue;
        }
        out.extend_from_slice(&chunk);
    }
    (out, overflow)
}

/// `micro` micro-dollars as a dollar amount, rounded up to the cent (at least one cent).
pub fn budget_text(micro: u64) -> String {
    let cents = micro.div_ceil(10_000).max(1);
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// The arguments of one analysis run, the prompt excluded (it goes on stdin).
pub fn analysis_args(req: &ModelRequest) -> Vec<String> {
    let system = req
        .system
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "json",
        "--tools",
        "",
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--no-session-persistence",
        "--model",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    args.push(req.model.clone());
    args.push("--effort".to_owned());
    args.push(req.effort.as_str().to_owned());
    args.push("--max-budget-usd".to_owned());
    args.push(budget_text(
        req.max_budget_micro_usd.unwrap_or(DEFAULT_BUDGET_MICRO_USD),
    ));
    args.push("--max-turns".to_owned());
    args.push(CLI_MAX_TURNS.to_string());
    args.push("--system-prompt".to_owned());
    args.push(system);
    if let Some(schema) = &req.output_schema {
        args.push("--json-schema".to_owned());
        args.push(schema.to_string());
    }
    args
}

/// The prompt sent on stdin: the user blocks.
pub fn analysis_stdin(req: &ModelRequest) -> String {
    req.user
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Checks `args` against [`MAX_ARG_STRLEN`] per string and [`MAX_COMMAND_LINE`] in total.
///
/// # Errors
///
/// `InvalidArgument` (`argv_too_large`) when either is exceeded.
pub fn check_args(args: &[String]) -> Result<()> {
    if let Some(big) = args.iter().find(|a| a.len() >= MAX_ARG_STRLEN) {
        return Err(argv_too_large(big.len(), MAX_ARG_STRLEN));
    }
    // Each argument costs its bytes, a separator and possibly two quotes.
    let total: usize = args.iter().map(|a| a.len() + 3).sum::<usize>() + CLI_PROGRAM.len();
    if total >= MAX_COMMAND_LINE {
        return Err(argv_too_large(total, MAX_COMMAND_LINE));
    }
    Ok(())
}

fn count(v: &Value, field: &str) -> u64 {
    v.get(field).and_then(Value::as_u64).unwrap_or(0)
}

fn usage_of(v: &Value) -> Option<ModelUsage> {
    let u = v.get("usage")?;
    Some(ModelUsage {
        input: count(u, "input_tokens"),
        output: count(u, "output_tokens"),
        cache_creation: count(u, "cache_creation_input_tokens"),
        cache_read: count(u, "cache_read_input_tokens"),
    })
}

fn cost_of(v: &Value) -> Option<u64> {
    let c = v
        .get("total_cost_usd")
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c >= 0.0)?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a non-negative cost of at most a few hundred dollars, in micro-dollars"
    )]
    let micro = (c * 1_000_000.0).round() as u64;
    Some(micro)
}

/// The model that answered: the requested one when the CLI used it, else the one that cost
/// most (`modelUsage`), else the requested one.
fn served_model(v: &Value, requested: &str) -> String {
    let Some(models) = v.get("modelUsage").and_then(Value::as_object) else {
        return requested.to_owned();
    };
    if models.contains_key(requested) {
        return requested.to_owned();
    }
    models
        .iter()
        .max_by(|a, b| {
            let cost = |m: &Value| m.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0);
            cost(a.1).total_cmp(&cost(b.1))
        })
        .map_or_else(|| requested.to_owned(), |(k, _)| k.clone())
}

fn text_of(v: &Value) -> &str {
    v.get("result").and_then(Value::as_str).unwrap_or_default()
}

/// True when the CLI's message says it has no usable login.
fn says_not_logged_in(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("not logged in") || t.contains("/login") || t.contains("please log in")
}

/// The JSON object of the CLI's stdout: the whole text, or else its last line that parses.
fn result_json(stdout: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(stdout);
    if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(text.trim()) {
        return Some(v);
    }
    text.lines()
        .rev()
        .filter(|l| l.trim_start().starts_with('{'))
        .find_map(|l| match serde_json::from_str::<Value>(l.trim()) {
            Ok(v @ Value::Object(_)) => Some(v),
            _ => None,
        })
}

/// Maps the CLI's result object to a response or an error.
///
/// # Errors
///
/// `AuthFailed` (`not_logged_in`), the budget, turn, status and generic failures of
/// [`cli_errors`](crate::cli_errors).
pub fn parse_result(v: &Value, req: &ModelRequest) -> Result<ModelResponse> {
    let spent = Spent {
        usage: usage_of(v),
        cost_micro_usd: cost_of(v),
    };
    let subtype = v.get("subtype").and_then(Value::as_str).unwrap_or_default();
    let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
    let text = text_of(v);
    if is_error || subtype != "success" {
        if says_not_logged_in(text) {
            return Err(not_logged_in());
        }
        let status = v
            .get("api_error_status")
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok());
        return Err(match (subtype, status) {
            ("error_max_budget_usd", _) => over_budget(
                &budget_text(req.max_budget_micro_usd.unwrap_or(DEFAULT_BUDGET_MICRO_USD)),
                spent,
            ),
            ("error_max_turns", _) => max_turns(spent),
            (_, Some(401 | 403)) => not_logged_in(),
            (_, Some(s)) => api_status(s, text, spent),
            (sub, None) => failed(if sub.is_empty() { "error" } else { sub }, text, spent),
        });
    }
    let structured = v.get("structured_output").filter(|s| !s.is_null());
    let stop_reason = v.get("stop_reason").and_then(Value::as_str);
    let stop = match (stop_reason, structured) {
        (Some("max_tokens"), _) => ModelStopReason::MaxTokens,
        (Some("refusal"), _) => ModelStopReason::Refusal {
            category: v
                .get("stop_details")
                .and_then(|d| d.get("category"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        (_, None) => ModelStopReason::Other {
            reason: "no_structured_output".to_owned(),
        },
        (None | Some("end_turn" | "tool_use"), Some(_)) => ModelStopReason::EndTurn,
        (Some("stop_sequence"), Some(_)) => ModelStopReason::StopSequence,
        (Some(other), Some(_)) => ModelStopReason::Other {
            reason: other.to_owned(),
        },
    };
    Ok(ModelResponse {
        id: v
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        served_model: served_model(v, &req.model),
        stop,
        text: structured.map(Value::to_string).unwrap_or_default(),
        usage: spent.usage.unwrap_or_default(),
        reported_cost_micro_usd: spent.cost_micro_usd,
    })
}

impl ClaudeCodeCli {
    /// The production backend: `claude` on the user's `PATH`, then in [`EXTRA_DIRS`].
    pub fn new(
        spawner: Arc<dyn ProcessSpawnerPort>,
        env: Arc<dyn EnvPort>,
        clock: Arc<dyn ClockPort>,
    ) -> Self {
        Self::with_options(spawner, env, clock, ClaudeCodeOptions::default())
    }

    /// A backend with `options` (tests inject a search path holding a fake program).
    pub fn with_options(
        spawner: Arc<dyn ProcessSpawnerPort>,
        env: Arc<dyn EnvPort>,
        clock: Arc<dyn ClockPort>,
        options: ClaudeCodeOptions,
    ) -> Self {
        Self {
            spawner,
            env,
            clock,
            options,
        }
    }

    /// The settings.
    pub fn options(&self) -> &ClaudeCodeOptions {
        &self.options
    }

    /// The child's `PATH`: the injected one, or the host's followed by [`EXTRA_DIRS`].
    pub fn search_path(&self) -> String {
        if let Some(p) = &self.options.search_path {
            return p.clone();
        }
        let sep = self.env.path_separator().as_char();
        let home = self.env.home_dir();
        let mut parts: Vec<String> = self
            .env
            .get("PATH")
            .map(|p| {
                p.split(sep)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        for dir in EXTRA_DIRS {
            let full = home.join(dir).to_string_lossy().into_owned();
            if !parts.contains(&full) {
                parts.push(full);
            }
        }
        parts.join(&sep.to_string())
    }

    /// The child's environment: the host's, without the Anthropic credentials, with the search
    /// path.
    fn child_env(&self, extra: &[(&str, String)]) -> BTreeMap<String, String> {
        let mut env = self.env.inherited().clone();
        gitaverse_kernel::env::scrub_env(&mut env);
        env.retain(|k, _| !k.eq_ignore_ascii_case("PATH"));
        env.insert("PATH".to_owned(), self.search_path());
        for (k, v) in extra {
            env.insert((*k).to_owned(), v.clone());
        }
        env
    }

    /// Runs the program once in a private directory, with a deadline; `stdin` is written and
    /// closed. The directory is gone when this returns.
    async fn run(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        extra_env: &[(&str, String)],
        timeout: Duration,
        opts: &CallOptions,
    ) -> Result<RunOutput> {
        opts.cancel.check()?;
        let dir = PrivateDir::create(self.env.tmp_dir(), self.clock.as_ref())?;
        let timer_clock: &dyn TimerSource = self.clock.as_ref();
        let deadline = CancellationToken::with_timeout(timer_clock, timeout);
        let linked = CancellationToken::linked(&[&opts.cancel, deadline.token()]);
        let call = CallOptions {
            cancel: linked.token().clone(),
            timeout: None,
            ..opts.clone()
        };
        let spec = ProcessSpec {
            executable: PathBuf::from(&self.options.program),
            args,
            cwd: Some(dir.path().to_path_buf()),
            env: self.child_env(extra_env),
            stdin: stdin.map_or(ProcessStdin::Ignore, ProcessStdin::Bytes),
            windows_hide: None,
        };
        let child = match self.spawner.spawn(&spec, &call) {
            Ok(c) => c,
            Err(e) if e.code() == ErrorCode::NotFound => return Err(not_found()),
            Err(e) => return Err(e),
        };
        let control = Arc::clone(&child.control);
        let cap = self.options.max_output;
        let (out, err) = futures_lite::future::zip(
            read_capped(child.stdout, cap, || control.kill(KillMode::Tree)),
            read_capped(child.stderr, CLI_MAX_STDERR, || {}),
        )
        .await;
        let exit = child.exit.await;
        drop(dir);
        if let Some(reason) = linked.reason() {
            if reason.code() == ErrorCode::Timeout && opts.cancel.reason().is_none() {
                return Err(timed_out(timeout));
            }
            return Err(reason.with_detail(crate::MAYBE_CHARGED, true));
        }
        Ok(RunOutput {
            stdout: out.0,
            stderr: err.0,
            exit,
            overflow: out.1,
        })
    }

    async fn analyse(&self, req: &ModelRequest, opts: &CallOptions) -> Result<ModelResponse> {
        let args = analysis_args(req);
        check_args(&args)?;
        let prompt = analysis_stdin(req).into_bytes();
        let extra = [("CLAUDE_CODE_MAX_OUTPUT_TOKENS", req.max_tokens.to_string())];
        let out = self
            .run(args, Some(prompt), &extra, self.options.timeout, opts)
            .await?;
        if out.overflow {
            return Err(bad_output("the output exceeded its size limit"));
        }
        let Some(v) = result_json(&out.stdout) else {
            if out.exit.code == Some(0) {
                return Err(bad_output("no JSON object"));
            }
            let stderr = String::from_utf8_lossy(&out.stderr);
            if says_not_logged_in(&stderr)
                || says_not_logged_in(&String::from_utf8_lossy(&out.stdout))
            {
                return Err(not_logged_in());
            }
            return Err(exited(out.exit.code, out.exit.signal.as_deref(), &stderr));
        };
        let parsed = parse_result(&v, req)?;
        tracing::debug!(
            input = parsed.usage.input,
            output = parsed.usage.output,
            cache_read = parsed.usage.cache_read,
            cache_creation = parsed.usage.cache_creation,
            cost_micro_usd = parsed.reported_cost_micro_usd,
            "claude code usage"
        );
        Ok(parsed)
    }

    async fn probe(&self, opts: &CallOptions) -> Result<BackendStatus> {
        let version = match self
            .run(
                vec!["--version".to_owned()],
                None,
                &[],
                self.options.probe_timeout,
                opts,
            )
            .await
        {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stdout);
                text.lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .map(|l| l.chars().take(80).collect::<String>())
            }
            Err(e) if e.code() == ErrorCode::NotFound => return Ok(BackendStatus::NotFound),
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(_) => None,
        };
        let (login, auth_method) = match self
            .run(
                ["auth", "status", "--json"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                None,
                &[],
                self.options.probe_timeout,
                opts,
            )
            .await
        {
            Ok(out) => match result_json(&out.stdout) {
                Some(v) => {
                    let login = match v.get("loggedIn").and_then(Value::as_bool) {
                        Some(true) => BackendLogin::LoggedIn,
                        Some(false) => BackendLogin::LoggedOut,
                        None => BackendLogin::Unknown,
                    };
                    let method = v
                        .get("authMethod")
                        .and_then(Value::as_str)
                        .filter(|m| !m.is_empty() && *m != "none")
                        .map(|m| m.chars().take(40).collect());
                    (login, method)
                }
                None => (BackendLogin::Unknown, None),
            },
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(_) => (BackendLogin::Unknown, None),
        };
        Ok(BackendStatus::Found {
            version,
            login,
            auth_method,
        })
    }
}

impl LanguageModelPort for ClaudeCodeCli {
    /// Runs one analysis. The key is ignored: the CLI uses its own login.
    fn messages<'a>(
        &'a self,
        req: &'a ModelRequest,
        _key: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ModelResponse>> {
        Box::pin(self.analyse(req, opts))
    }

    /// Always `Unsupported`: the CLI has no token count (the service shows a local estimate).
    fn count_tokens<'a>(
        &'a self,
        _req: &'a ModelRequest,
        _key: &'a Secret,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(std::future::ready(Err(no_count())))
    }

    /// `claude --version`, then `claude auth status --json`; a missing program is
    /// [`BackendStatus::NotFound`]. Nothing is sent to the model.
    fn status<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<BackendStatus>> {
        Box::pin(self.probe(opts))
    }
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
