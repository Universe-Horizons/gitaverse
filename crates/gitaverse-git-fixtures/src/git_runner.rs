//! The fixtures' own git runner (port of `git-runner.ts`).
//!
//! Synchronous on purpose, like `gitaverse-test-support`'s runner: it builds fixtures, it is not
//! the code under test (that spawns git through `gitaverse-git-exec` and a
//! [`ProcessSpawnerPort`](gitaverse_ports::ProcessSpawnerPort)). It adds what the TypeScript
//! runner has and the wave-1 one does not: an explicit environment and working directory, stdin
//! bytes, a timeout that kills git, and errors instead of panics.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};

pub use gitaverse_test_support::git_env::GitRun;

use crate::error::git_failed;

/// Default time after which [`run_git`] kills git (two minutes, as in TypeScript).
pub const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// Options of [`run_git`].
#[derive(Debug, Clone, Copy)]
pub struct GitRunOptions<'a> {
    /// Working directory; the current one when `None`.
    pub cwd: Option<&'a Path>,
    /// The complete child environment (the parent's is cleared).
    pub env: &'a BTreeMap<String, String>,
    /// Bytes written to stdin, then stdin is closed. `None` gives an empty stdin.
    pub stdin: Option<&'a [u8]>,
    /// Kill git after this long. Default [`DEFAULT_GIT_TIMEOUT`].
    pub timeout: Option<Duration>,
}

impl<'a> GitRunOptions<'a> {
    /// Options with only the environment set.
    pub fn new(env: &'a BTreeMap<String, String>) -> Self {
        Self {
            cwd: None,
            env,
            stdin: None,
            timeout: None,
        }
    }
}

/// Runs `git <args>` and returns its output; never fails on a non-zero exit status. A process
/// killed by a signal reports exit code 128.
///
/// # Errors
///
/// - [`ErrorCode::NotFound`] or [`ErrorCode::Io`] when the executable cannot be started.
/// - [`ErrorCode::GitFailed`] with exit code `-1` when git ran longer than the timeout (it is
///   killed).
pub fn run_git<S: AsRef<str>>(
    git: impl AsRef<OsStr>,
    args: &[S],
    options: &GitRunOptions<'_>,
) -> Result<GitRun> {
    let git = git.as_ref();
    let argv: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    let mut cmd = Command::new(git);
    cmd.args(&argv)
        .env_clear()
        .envs(options.env)
        .stdin(if options.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = options.cwd {
        cmd.current_dir(cwd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::NotFound {
            ErrorCode::NotFound
        } else {
            ErrorCode::Io
        };
        AppError::new(
            code,
            Message::new(
                "fixture.spawn",
                format!("cannot run {}: {e}", git.to_string_lossy()),
            ),
        )
        .with_path(git.to_string_lossy())
        .with_cause(&e)
    })?;
    // A hook or an early exit can close stdin before everything is written; that is not an
    // error here (Rust ignores SIGPIPE, so the write just fails).
    let writer = match (options.stdin, child.stdin.take()) {
        (Some(bytes), Some(mut pipe)) => {
            let bytes = bytes.to_vec();
            Some(std::thread::spawn(move || {
                let _ = pipe.write_all(&bytes);
            }))
        }
        _ => None,
    };
    let pid = child.id();
    let timed_out = Arc::new(AtomicBool::new(false));
    let (done, finished) = mpsc::channel::<()>();
    let watchdog = {
        let timed_out = Arc::clone(&timed_out);
        let timeout = options.timeout.unwrap_or(DEFAULT_GIT_TIMEOUT);
        std::thread::spawn(move || {
            if finished.recv_timeout(timeout) == Err(mpsc::RecvTimeoutError::Timeout) {
                timed_out.store(true, Ordering::SeqCst);
                kill_pid(pid);
            }
        })
    };
    let output = child.wait_with_output();
    drop(done);
    let _ = watchdog.join();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let output = output.map_err(|e| {
        AppError::new(
            ErrorCode::Io,
            Message::new("fixture.wait", format!("waiting for git failed: {e}")),
        )
        .with_cause(&e)
    })?;
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if timed_out.load(Ordering::SeqCst) {
        return Err(git_failed(
            format!("git {} timed out", argv.join(" ")),
            &argv,
            -1,
            &stderr,
        ));
    }
    Ok(GitRun {
        stdout: output.stdout,
        stderr,
        code: output.status.code().unwrap_or(128),
    })
}

/// Like [`run_git`] but fails on a non-zero exit status.
///
/// # Errors
///
/// As [`run_git`], plus [`ErrorCode::GitFailed`] (with the argv, the exit code and stderr) when
/// git exits non-zero.
pub fn run_git_ok<S: AsRef<str>>(
    git: impl AsRef<OsStr>,
    args: &[S],
    options: &GitRunOptions<'_>,
) -> Result<GitRun> {
    let run = run_git(git, args, options)?;
    if run.code != 0 {
        let argv: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
        return Err(git_failed(
            format!(
                "git {} failed with exit code {}: {}",
                argv.join(" "),
                run.code,
                run.stderr.trim()
            ),
            &argv,
            run.code,
            &run.stderr,
        ));
    }
    Ok(run)
}

/// Decodes stdout as UTF-8 (lossily) and strips exactly one trailing `\n` or `\r\n`.
pub fn text(run: &GitRun) -> String {
    let s = String::from_utf8_lossy(&run.stdout);
    let s = s
        .strip_suffix("\r\n")
        .or_else(|| s.strip_suffix('\n'))
        .unwrap_or(&s);
    s.to_owned()
}

#[cfg(unix)]
fn kill_pid(pid: u32) {
    use rustix::process::{Pid, Signal, kill_process};
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process(pid, Signal::KILL);
    }
}

#[cfg(windows)]
fn kill_pid(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(unix, windows)))]
fn kill_pid(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(stdout: &str) -> GitRun {
        GitRun {
            stdout: stdout.as_bytes().to_vec(),
            stderr: String::new(),
            code: 0,
        }
    }

    #[test]
    fn text_decodes_utf8_and_strips_exactly_one_trailing_newline() {
        assert_eq!(text(&run("é\n")), "é");
        assert_eq!(text(&run("a\r\n")), "a");
        assert_eq!(text(&run("a\n\n")), "a\n");
        assert_eq!(text(&run("")), "");
    }
}
