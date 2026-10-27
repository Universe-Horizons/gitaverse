//! Process spawning port (architecture.md §5). Port of `packages/ports/src/os/process.ts`.
//! Implemented by the OS adapter (`async-process`) and by the fakes of `gitaverse-testing`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, BoxStream, CallOptions, Result};
use serde::{Deserialize, Serialize};

/// What the child reads on stdin.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProcessStdin {
    /// The pipe stays open for [`ChildControl::write_stdin`] (TS: `stdin` absent).
    #[default]
    Pipe,
    /// These bytes are written and stdin is then closed.
    Bytes(Vec<u8>),
    /// No stdin (TS `'ignore'`).
    Ignore,
}

/// What to run. Nothing is inherited implicitly: `env` is the complete child environment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessSpec {
    /// Absolute path (or bare name resolved by the adapter on `PATH`) of the program.
    pub executable: PathBuf,
    /// Arguments passed verbatim (no shell, no quoting).
    pub args: Vec<String>,
    /// Working directory; the adapter's process directory when `None`.
    pub cwd: Option<PathBuf>,
    /// The complete environment of the child.
    pub env: BTreeMap<String, String>,
    /// Stdin handling.
    pub stdin: ProcessStdin,
    /// Windows only: do not create a console window. `None` (TS `windowsHide` absent, and
    /// `Default`) hides it, as the TypeScript adapter does (`windowsHide ?? true`); only
    /// `Some(false)` shows it (a merge tool that is a console program).
    pub windows_hide: Option<bool>,
}

/// How a child ended: an exit code, or the signal that killed it (`code` is then `None`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessExit {
    /// Exit code.
    pub code: Option<i32>,
    /// Name of the terminating signal (`SIGTERM`).
    pub signal: Option<String>,
}

/// How to stop a child: SIGTERM to the process, or the whole process tree (`taskkill /T` on
/// Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KillMode {
    /// Terminate the process.
    Graceful,
    /// Terminate the process tree.
    Tree,
}

/// The shared control surface of a running child: stdin and termination. Held behind an
/// `Arc`, so one task can write stdin while another kills the child.
pub trait ChildControl: Send + Sync {
    /// Writes to stdin, resolving when the data was flushed (or the pipe closed).
    fn write_stdin<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, ()>;
    /// Closes stdin; idempotent.
    fn close_stdin(&self);
    /// Requests termination; idempotent and never fails.
    fn kill(&self, mode: KillMode);
}

/// A running child process.
///
/// `stdout` and `stderr` are single-consumer byte streams that end when the pipe closes; they
/// apply back-pressure (the adapter stops reading the pipe while the consumer is not polling).
/// `exit` never fails. The fields are public so the streams can move to different consumers.
pub struct ChildProcessHandle {
    /// OS process id, `None` when the process failed to start or the fake has none.
    pub pid: Option<u32>,
    /// Standard output chunks.
    pub stdout: BoxStream<'static, Vec<u8>>,
    /// Standard error chunks.
    pub stderr: BoxStream<'static, Vec<u8>>,
    /// Resolves once the child has ended.
    pub exit: BoxFuture<'static, ProcessExit>,
    /// Stdin and termination.
    pub control: Arc<dyn ChildControl>,
}

impl fmt::Debug for ChildProcessHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChildProcessHandle")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// Starts child processes.
///
/// Cancellation: when `opts.cancel` is cancelled, the adapter kills the child
/// ([`KillMode::Tree`]); the caller still observes `exit`.
pub trait ProcessSpawnerPort: Send + Sync {
    /// Spawns `spec` synchronously.
    ///
    /// # Errors
    ///
    /// `NotFound` when the executable does not exist, `Io` for other spawn failures,
    /// `Cancelled` when `opts.cancel` is already cancelled.
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoControl;

    impl ChildControl for NoControl {
        fn write_stdin<'a>(&'a self, _data: &'a [u8]) -> BoxFuture<'a, ()> {
            Box::pin(std::future::ready(()))
        }

        fn close_stdin(&self) {}

        fn kill(&self, _mode: KillMode) {}
    }

    #[test]
    fn a_default_spec_leaves_windows_hide_unset_which_means_hidden() {
        // TS `windowsHide?: boolean`, read by the adapter as `windowsHide ?? true`.
        assert_eq!(ProcessSpec::default().windows_hide, None);
    }

    #[test]
    fn a_child_handle_debug_shows_only_the_pid() {
        let handle = ChildProcessHandle {
            pid: Some(42),
            stdout: Box::pin(futures_lite::stream::empty()),
            stderr: Box::pin(futures_lite::stream::empty()),
            exit: Box::pin(std::future::ready(ProcessExit::default())),
            control: Arc::new(NoControl),
        };
        assert_eq!(
            format!("{handle:?}"),
            "ChildProcessHandle { pid: Some(42), .. }"
        );
        // The control does nothing; it is only there to complete the handle.
        futures_lite::future::block_on(handle.control.write_stdin(b"x"));
        handle.control.close_stdin();
        handle.control.kill(KillMode::Tree);
        assert_eq!(smol::block_on(handle.exit), ProcessExit::default());
    }
}
