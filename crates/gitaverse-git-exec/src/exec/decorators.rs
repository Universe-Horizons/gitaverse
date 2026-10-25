//! Decorators over a [`GitRunner`]: timing metrics and structured logging, added without
//! changing the executor (architecture.md §5, "Decorator"). Port of `exec/decorators.ts`.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Metrics, Result};
use gitaverse_ports::ClockPort;

use super::executor::{GitOutput, GitOutputMeta, GitRunner, GitStream, RunOptions};
use crate::command::GitCommand;

fn outcome_of<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a duration in milliseconds as a metric value"
)]
fn millis(d: Duration) -> f64 {
    d.as_millis() as f64
}

/// Records `git.duration_ms` (histogram) and `git.calls` (counter) per subcommand and outcome
/// (`ok` or the error code), measured on the monotonic clock around the whole call (queueing
/// included). For streams the duration ends when `done` settles.
#[derive(Clone)]
pub struct TimingGitExecutor {
    inner: Arc<dyn GitRunner>,
    clock: Arc<dyn ClockPort>,
    metrics: Arc<dyn Metrics>,
}

impl std::fmt::Debug for TimingGitExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimingGitExecutor").finish_non_exhaustive()
    }
}

impl TimingGitExecutor {
    /// Wraps `inner`.
    pub fn new(
        inner: Arc<dyn GitRunner>,
        clock: Arc<dyn ClockPort>,
        metrics: Arc<dyn Metrics>,
    ) -> Self {
        Self {
            inner,
            clock,
            metrics,
        }
    }
}

fn record(
    metrics: &dyn Metrics,
    clock: &dyn ClockPort,
    subcommand: &str,
    outcome: &str,
    t0: Duration,
    mode: &str,
) {
    let tags = [
        ("subcommand", subcommand),
        ("outcome", outcome),
        ("mode", mode),
    ];
    metrics
        .histogram("git.duration_ms", &tags)
        .observe(millis(clock.monotonic().saturating_sub(t0)));
    metrics.counter("git.calls", &tags).inc();
}

impl GitRunner for TimingGitExecutor {
    fn run<'a>(
        &'a self,
        cmd: &'a GitCommand,
        limits: RunOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitOutput>> {
        Box::pin(async move {
            let t0 = self.clock.monotonic();
            let r = self.inner.run(cmd, limits, opts).await;
            record(
                &*self.metrics,
                &*self.clock,
                &cmd.subcommand,
                outcome_of(&r),
                t0,
                "run",
            );
            r
        })
    }

    fn stream(&self, cmd: &GitCommand, opts: &CallOptions) -> GitStream {
        let t0 = self.clock.monotonic();
        let s = self.inner.stream(cmd, opts);
        let (metrics, clock) = (Arc::clone(&self.metrics), Arc::clone(&self.clock));
        let subcommand = cmd.subcommand.clone();
        s.done.on_settled(move |r| {
            record(&*metrics, &*clock, &subcommand, outcome_of(r), t0, "stream");
        });
        s
    }
}

/// Logs every call once it settles (`tracing`): `debug` `git.ok` for successes, `warn`
/// `git.failed` for failures other than `Cancelled` (which is `debug` `git.cancelled`), always
/// with the redacted argv, never with stdin, stdout, the environment or unredacted stderr. A
/// correlation id from the call options is a field of the event.
#[derive(Clone)]
pub struct LoggingGitExecutor {
    inner: Arc<dyn GitRunner>,
}

impl std::fmt::Debug for LoggingGitExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoggingGitExecutor").finish_non_exhaustive()
    }
}

impl LoggingGitExecutor {
    /// Wraps `inner`.
    pub fn new(inner: Arc<dyn GitRunner>) -> Self {
        Self { inner }
    }
}

/// What gets logged about one call.
enum Logged<'a> {
    Ok { exit_code: i32, duration: Duration },
    Failed(&'a AppError),
}

fn log(argv: &[String], correlation_id: Option<&str>, r: &Logged<'_>) {
    match r {
        Logged::Failed(e) => {
            let code = e.code().as_str();
            let exit_code = e.details().exit_code();
            let stderr_tail = e.details().stderr_tail();
            if e.code() == ErrorCode::Cancelled {
                tracing::debug!(
                    correlation_id,
                    command = ?argv,
                    code,
                    exit_code,
                    stderr_tail,
                    "git.cancelled"
                );
            } else {
                tracing::warn!(
                    correlation_id,
                    command = ?argv,
                    code,
                    exit_code,
                    stderr_tail,
                    "git.failed"
                );
            }
        }
        Logged::Ok {
            exit_code,
            duration,
        } => {
            tracing::debug!(
                correlation_id,
                command = ?argv,
                exit_code,
                duration_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
                "git.ok"
            );
        }
    }
}

fn logged_meta(r: &Result<GitOutputMeta>) -> Logged<'_> {
    match r {
        Ok(m) => Logged::Ok {
            exit_code: m.exit_code,
            duration: m.duration,
        },
        Err(e) => Logged::Failed(e),
    }
}

impl GitRunner for LoggingGitExecutor {
    fn run<'a>(
        &'a self,
        cmd: &'a GitCommand,
        limits: RunOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitOutput>> {
        Box::pin(async move {
            let r = self.inner.run(cmd, limits, opts).await;
            let logged = match &r {
                Ok(o) => Logged::Ok {
                    exit_code: o.exit_code,
                    duration: o.duration,
                },
                Err(e) => Logged::Failed(e),
            };
            log(&cmd.redacted_argv, opts.correlation_id.as_deref(), &logged);
            r
        })
    }

    fn stream(&self, cmd: &GitCommand, opts: &CallOptions) -> GitStream {
        let s = self.inner.stream(cmd, opts);
        let argv = cmd.redacted_argv.clone();
        let correlation_id = opts.correlation_id.clone();
        s.done.on_settled(move |r| {
            log(&argv, correlation_id.as_deref(), &logged_meta(r));
        });
        s
    }
}
