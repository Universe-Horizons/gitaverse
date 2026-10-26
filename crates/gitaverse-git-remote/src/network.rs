//! Runs one network command (port of `remote/internal/network.ts`): askpass and proxy
//! environment, `kill` cancellation class, progress parsing, the stall watchdog and the stale
//! lock policy after a kill.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures_lite::StreamExt;
use futures_lite::future::zip;
use gitaverse_git_exec::{CancelMode, GitCommand, GitCommandBuilder, GitStream};
use gitaverse_git_parsers::StreamingParser;
use gitaverse_git_write::internal::{Refinement, aborted, recode, refine};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Release, Result,
};
use gitaverse_ports::{AskpassSession, ClockPort, NetworkOptions, StallTimeout};

use crate::context::RemoteContext;
use crate::locks::{LockScope, remove_new_locks, scan_locks};
use crate::operation::OperationControl;
use crate::progress::ProgressParser;
use crate::validate::{check_askpass_env, proxy_env};

/// Default of the network watchdog (time without any output).
pub(crate) const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(120);

const DEFAULT_MAX_OUTPUT: usize = 256 * 1024 * 1024;

/// Transport messages the shared classifier leaves generic (git 2.39–2.47, `LC_ALL=C`).
pub(crate) static NETWORK_RULES: LazyLock<Vec<Refinement>> = LazyLock::new(|| {
    vec![
        Refinement::new(
            "error.git.remoteRepositoryMissing",
            r"^fatal: repository '[^']*' (?:does not exist|not found)|^fatal: remote error: (?:no such repository|repository not found)|^remote: Repository not found\.",
            true,
            ErrorCode::NotFound,
            "The remote repository does not exist.",
        )
        .reason("remoteRepositoryMissing"),
    ]
});

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a network command needs besides its builder.
pub(crate) struct NetworkSpec<'a> {
    pub(crate) builder: GitCommandBuilder,
    pub(crate) network: &'a NetworkOptions,
    /// The call's options (its token, priority, deadline, correlation id).
    pub(crate) opts: &'a CallOptions,
    /// Progress sink and consumer cancellation; absent for commands without `--progress`.
    pub(crate) control: Option<&'a OperationControl>,
    /// Locks the command may leave behind when killed.
    pub(crate) lock_scope: Option<LockScope>,
}

/// A finished network command (its exit code was one the builder expected).
#[derive(Debug)]
pub(crate) struct NetworkOutcome {
    pub(crate) cmd: GitCommand,
    pub(crate) exit_code: i32,
    pub(crate) stdout: Vec<u8>,
    /// Decoded stderr tail.
    pub(crate) stderr: String,
}

/// Applies the askpass and proxy environment and the `kill` cancellation class.
pub(crate) fn network_builder(
    b: &GitCommandBuilder,
    network: &NetworkOptions,
) -> Result<GitCommandBuilder> {
    let mut out = b.cancellable(CancelMode::Kill);
    if let Some(session) = &network.askpass {
        let env = check_askpass_env(session.env())?;
        out = out.env(&env);
    }
    if let Some(proxy) = &network.proxy {
        let env = proxy_env(proxy)?;
        out = out.env(&env);
    }
    Ok(out)
}

/// The stall timeout in effect (`None`: no watchdog).
fn stall_of(network: StallTimeout, engine: StallTimeout) -> Option<Duration> {
    let chosen = match network {
        StallTimeout::EngineDefault => engine,
        other => other,
    };
    match chosen {
        StallTimeout::EngineDefault => Some(DEFAULT_STALL_TIMEOUT),
        StallTimeout::After(d) if !d.is_zero() => Some(d),
        StallTimeout::After(_) | StallTimeout::Disabled => None,
    }
}

struct WatchInner {
    clock: Arc<dyn ClockPort>,
    stall: Option<Duration>,
    askpass: Option<Arc<dyn AskpassSession>>,
    token: CancellationToken,
    stalled: AtomicBool,
    timer: Mutex<Option<Release>>,
}

/// Cancels `token` with `Timeout` when nothing re-armed it for the stall time, unless an
/// askpass prompt is pending (then it waits another period).
struct Watchdog {
    inner: Arc<WatchInner>,
}

impl Watchdog {
    fn new(
        clock: Arc<dyn ClockPort>,
        stall: Option<Duration>,
        askpass: Option<Arc<dyn AskpassSession>>,
    ) -> Self {
        Self {
            inner: Arc::new(WatchInner {
                clock,
                stall,
                askpass,
                token: CancellationToken::new(),
                stalled: AtomicBool::new(false),
                timer: Mutex::new(None),
            }),
        }
    }

    fn arm(&self) {
        arm(&self.inner);
    }

    fn disarm(&self) {
        let timer = lock(&self.inner.timer).take();
        drop(timer);
    }

    fn stalled(&self) -> bool {
        self.inner.stalled.load(Ordering::SeqCst)
    }
}

fn arm(inner: &Arc<WatchInner>) {
    let old = lock(&inner.timer).take();
    drop(old);
    let Some(stall) = inner.stall else { return };
    if inner.token.is_cancelled() {
        return;
    }
    let weak: Weak<WatchInner> = Arc::downgrade(inner);
    let timer = inner.clock.set_timeout(
        stall,
        Box::new(move || {
            if let Some(inner) = weak.upgrade() {
                fire(&inner, stall);
            }
        }),
    );
    let replaced = lock(&inner.timer).replace(timer);
    drop(replaced);
}

fn fire(inner: &Arc<WatchInner>, stall: Duration) {
    let spent = lock(&inner.timer).take();
    drop(spent);
    if inner.askpass.as_ref().is_some_and(|s| s.pending() > 0) {
        arm(inner);
        return;
    }
    inner.stalled.store(true, Ordering::SeqCst);
    inner.token.cancel_with(AppError::timeout(stall));
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Runs the command and returns its output, or the classified failure.
///
/// - The watchdog kills the process tree when neither stream produced output for the stall
///   time while no askpass prompt is pending; the error is `Timeout` with
///   `details.reason: networkStalled`. The timer starts when the command is submitted, so time
///   spent waiting for a scheduler slot counts too.
/// - After a kill (`Cancelled` or `Timeout`) the lock policy of [`crate::locks`] runs for
///   `spec.lock_scope`.
pub(crate) async fn run_network(
    ctx: &RemoteContext,
    spec: NetworkSpec<'_>,
) -> Result<NetworkOutcome> {
    if let Some(stop) = aborted(spec.opts) {
        return Err(stop);
    }
    let cmd = network_builder(&spec.builder, spec.network)?.build();
    if let Some(rejected) = &cmd.rejected {
        return Err(rejected.clone());
    }
    let fs = ctx.fs();
    let quiet = CallOptions::default();
    let before = match &spec.lock_scope {
        Some(scope) => Some(scan_locks(fs, ctx.path, scope, &quiet).await),
        None => None,
    };
    let spawned_at = ctx.deps.clock.now();

    let stall = stall_of(spec.network.stall_timeout, ctx.deps.stall_timeout);
    let watchdog = Watchdog::new(
        Arc::clone(&ctx.deps.clock),
        stall,
        spec.network.askpass.clone(),
    );
    watchdog.arm();
    let mut sources = vec![&spec.opts.cancel, &watchdog.inner.token];
    if let Some(control) = spec.control {
        sources.push(control.token());
    }
    let linked = CancellationToken::linked(&sources);
    let call = CallOptions {
        cancel: linked.token().clone(),
        ..spec.opts.clone()
    };

    let GitStream {
        mut stdout,
        mut stderr,
        done,
        ..
    } = ctx.deps.executor.stream(&cmd, &call);
    let control = spec.control;
    let read_stderr = async {
        let mut parser = ProgressParser::new();
        while let Some(piece) = stderr.next().await {
            watchdog.arm();
            if let Some(c) = control {
                for event in parser.push(piece.as_bytes()) {
                    c.emit(event);
                }
            }
        }
        if let (Some(c), Ok(tail)) = (control, parser.end()) {
            for event in tail {
                c.emit(event);
            }
        }
    };
    let limit = ctx.deps.max_output_bytes.unwrap_or(DEFAULT_MAX_OUTPUT);
    let read_stdout = async {
        let mut buffer: Vec<u8> = Vec::new();
        let mut overflow = false;
        while let Some(chunk) = stdout.next().await {
            watchdog.arm();
            if buffer.len() + chunk.len() > limit {
                overflow = true;
                stdout.cancel();
                break;
            }
            buffer.extend_from_slice(&chunk);
        }
        (buffer, overflow)
    };
    let ((buffer, overflow), ()) = zip(read_stdout, read_stderr).await;
    let done = done.await;
    watchdog.disarm();
    drop(linked);

    if overflow {
        return Err(AppError::new(
            ErrorCode::Io,
            Message::new(
                "error.git.outputTooLarge",
                "git {subcommand} produced more than {limit} bytes of output.",
            )
            .with_param("subcommand", cmd.subcommand.clone())
            .with_param("limit", limit),
        )
        .with_detail("reason", "outputTooLarge")
        .with_command(cmd.redacted_argv.iter()));
    }
    match done {
        Ok(meta) => Ok(NetworkOutcome {
            cmd,
            exit_code: meta.exit_code,
            stdout: buffer,
            stderr: meta.stderr,
        }),
        Err(e) => {
            let mut error = refine(&e, &NETWORK_RULES);
            if watchdog.stalled() && error.code() == ErrorCode::Timeout {
                let stall_ms = stall.map_or(0, millis);
                error = recode(
                    &error,
                    ErrorCode::Timeout,
                    "error.git.networkStalled",
                    "The remote stopped responding.",
                    vec![
                        ("reason", DetailValue::from("networkStalled")),
                        ("stallTimeoutMs", DetailValue::from(stall_ms)),
                    ],
                );
            }
            if matches!(error.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
                && let (Some(scope), Some(before)) = (&spec.lock_scope, &before)
            {
                remove_new_locks(fs, ctx.path, scope, before, spawned_at).await;
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_network_rule_compiles_and_matches_the_missing_repository_messages() {
        let rule = NETWORK_RULES.first().expect("one rule");
        let re = rule.pattern.as_ref().expect("compiles");
        assert!(re.is_match("fatal: repository '/x' does not exist\n"));
        assert!(re.is_match("x\nfatal: remote error: repository not found\n"));
        assert!(re.is_match("remote: Repository not found.\n"));
        assert!(!re.is_match("fatal: Authentication failed\n"));
    }

    #[test]
    fn the_stall_timeout_follows_the_call_then_the_engine_then_the_default() {
        let s = Duration::from_secs(5);
        assert_eq!(
            stall_of(StallTimeout::EngineDefault, StallTimeout::EngineDefault),
            Some(DEFAULT_STALL_TIMEOUT)
        );
        assert_eq!(
            stall_of(StallTimeout::EngineDefault, StallTimeout::After(s)),
            Some(s)
        );
        assert_eq!(
            stall_of(StallTimeout::After(s), StallTimeout::Disabled),
            Some(s)
        );
        assert_eq!(
            stall_of(StallTimeout::Disabled, StallTimeout::After(s)),
            None
        );
        assert_eq!(
            stall_of(
                StallTimeout::After(Duration::ZERO),
                StallTimeout::EngineDefault
            ),
            None
        );
    }
}
