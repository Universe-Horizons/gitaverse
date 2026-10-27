//! Runs a child process to completion through `ProcessSpawnerPort`, capturing bounded output.
//! Port of `run.ts`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use futures_lite::StreamExt;
use futures_lite::future;
use gitaverse_kernel::{
    AppError, BoxStream, CallOptions, CancellationToken, ErrorCode, Message, Result, TimerSource,
};
use gitaverse_ports::{
    ChildControl, ChildProcessHandle, KillMode, ProcessSpawnerPort, ProcessSpec, ProcessStdin,
};

use crate::js::decode_utf8;

/// What a finished child left behind. `code` is `None` when a signal ended it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Captured {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) code: Option<i32>,
    pub(crate) signal: Option<String>,
}

/// Everything needed to run one child.
pub(crate) struct RunSpec<'a> {
    pub(crate) spawner: &'a dyn ProcessSpawnerPort,
    /// Enforces `opts.timeout` (failing with `Timeout`); without it the spawner enforces it.
    pub(crate) clock: Option<&'a dyn TimerSource>,
    pub(crate) executable: &'a str,
    pub(crate) args: Vec<String>,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) cwd: Option<&'a Path>,
    /// Bytes for stdin (then closed); `None`: no stdin.
    pub(crate) stdin: Option<Vec<u8>>,
}

/// Output kept per stream; more stdout makes the call fail instead of exhausting memory.
pub(crate) const MAX_STDOUT_BYTES: usize = 8 * 1024 * 1024;
/// More stderr is dropped (the call does not fail).
pub(crate) const MAX_STDERR_BYTES: usize = 256 * 1024;

/// Variables of `base` without those named in `names` (any casing when `fold_case`).
pub(crate) fn without_variables(
    base: &BTreeMap<String, String>,
    names: &[&str],
    fold_case: bool,
) -> BTreeMap<String, String> {
    let fold = |n: &str| {
        if fold_case {
            n.to_uppercase()
        } else {
            n.to_owned()
        }
    };
    let drop: Vec<String> = names.iter().map(|n| fold(n)).collect();
    base.iter()
        .filter(|(k, _)| !drop.contains(&fold(k)))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Reads a stream to its end, keeping at most `limit` bytes; past the limit everything is
/// dropped (the bytes become empty) and `on_overflow` kills the child.
async fn drain(
    mut stream: BoxStream<'static, Vec<u8>>,
    limit: usize,
    on_overflow: Option<&dyn ChildControl>,
) -> (Vec<u8>, bool) {
    let mut bytes = Vec::new();
    let mut overflow = false;
    while let Some(chunk) = stream.next().await {
        if overflow {
            continue;
        }
        if bytes.len() + chunk.len() > limit {
            overflow = true;
            bytes = Vec::new();
            if let Some(control) = on_overflow {
                control.kill(KillMode::Tree);
            }
            continue;
        }
        bytes.extend_from_slice(&chunk);
    }
    (bytes, overflow)
}

/// Runs the child. A non-zero exit is an `Ok` result: callers interpret the status.
///
/// # Errors
///
/// `NotFound` (no such executable), `Io` (spawn failure, too much output), `Cancelled` /
/// `Timeout` (the child is killed, `KillMode::Tree`).
pub(crate) async fn run_to_completion(spec: RunSpec<'_>, opts: &CallOptions) -> Result<Captured> {
    let deadline = match (spec.clock, opts.timeout) {
        (Some(clock), Some(timeout)) => Some(CancellationToken::with_timeout(clock, timeout)),
        _ => None,
    };
    let linked = match &deadline {
        Some(deadline) => CancellationToken::linked(&[&opts.cancel, deadline.token()]),
        None => opts.cancel.child(),
    };
    let call = CallOptions {
        cancel: linked.token().clone(),
        priority: opts.priority,
        // Without a clock of our own the spawner measures the timeout.
        timeout: if deadline.is_none() {
            opts.timeout
        } else {
            None
        },
        correlation_id: opts.correlation_id.clone(),
    };
    let result = capture(spec, &call).await;
    drop(linked);
    drop(deadline);
    result
}

async fn capture(spec: RunSpec<'_>, opts: &CallOptions) -> Result<Captured> {
    opts.cancel.check()?;
    let process = ProcessSpec {
        executable: PathBuf::from(spec.executable),
        args: spec.args,
        cwd: spec.cwd.map(Path::to_path_buf),
        env: spec.env,
        stdin: spec.stdin.map_or(ProcessStdin::Ignore, ProcessStdin::Bytes),
        windows_hide: Some(true),
    };
    let child = match spec.spawner.spawn(&process, opts) {
        Ok(child) => child,
        Err(e) => {
            return Err(match e.code() {
                ErrorCode::NotFound | ErrorCode::Cancelled | ErrorCode::Timeout => e,
                _ => AppError::new(
                    ErrorCode::Io,
                    Message::new("error.credentials.spawn", "Could not start {program}.")
                        .with_param("program", spec.executable),
                )
                .with_command(&process.args)
                .with_cause(&e),
            });
        }
    };
    let ChildProcessHandle {
        stdout,
        stderr,
        exit,
        control,
        ..
    } = child;
    let work = future::zip(
        future::zip(
            drain(stdout, MAX_STDOUT_BYTES, Some(control.as_ref())),
            drain(stderr, MAX_STDERR_BYTES, None),
        ),
        exit,
    );
    let cancelled = opts.cancel.cancelled();
    let finished = future::or(async { Some(work.await) }, async {
        cancelled.await;
        None
    })
    .await;
    let Some(((out, err), status)) = finished else {
        // The spawner kills on cancellation too; this covers one whose pipes stay open.
        control.kill(KillMode::Tree);
        return Err(opts.cancel.reason().unwrap_or_else(AppError::cancelled));
    };
    opts.cancel.check()?;
    if out.1 {
        return Err(AppError::new(
            ErrorCode::Io,
            Message::new(
                "error.credentials.tooMuchOutput",
                "{program} produced too much output.",
            )
            .with_param("program", spec.executable),
        ));
    }
    tracing::debug!(
        exit_code = status.code,
        signal = status.signal.as_deref(),
        "credentials child finished"
    );
    Ok(Captured {
        stdout: decode_utf8(&out.0),
        stderr: decode_utf8(&err.0),
        code: status.code,
        signal: status.signal,
    })
}
