//! Pseudo-terminal port (implementation-plan.md M-44): starts shells in a pty for the
//! integrated terminal.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/adapter-pty/src/pty-port.ts`. The structural copy `TerminalPtyPort` (with
//! `TerminalPty`, `TerminalShellSpec` and `TerminalExit`) of
//! `packages/application/src/terminal/types.ts` is this trait.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gitaverse_kernel::{BoxFuture, CallOptions, Release, Result};
use serde::{Deserialize, Serialize};

/// The program started inside the pty. `args` are passed verbatim (no shell, no quoting).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellSpec {
    /// Absolute path, or a bare name resolved on `PATH` by the OS.
    pub executable: PathBuf,
    /// Arguments.
    #[serde(default)]
    pub args: Vec<String>,
}

/// Options of [`PtyPort::spawn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtySpawnOptions {
    /// Working directory; must be an existing directory.
    pub cwd: PathBuf,
    /// Extra variables for the shell. The shell never inherits the host environment
    /// wholesale: only an allowlist of the inherited variables is passed, and these entries
    /// are added on top.
    pub env: BTreeMap<String, String>,
    /// Initial width in character cells (TS default 80).
    pub cols: u16,
    /// Initial height in character cells (TS default 24).
    pub rows: u16,
}

impl PtySpawnOptions {
    /// Default width (TS `cols` absent).
    pub const DEFAULT_COLS: u16 = 80;
    /// Default height (TS `rows` absent).
    pub const DEFAULT_ROWS: u16 = 24;

    /// A spawn in `cwd` with no extra variables and the default 80 × 24 size.
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            env: BTreeMap::new(),
            cols: Self::DEFAULT_COLS,
            rows: Self::DEFAULT_ROWS,
        }
    }
}

/// How the pty process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyExit {
    /// The exit code.
    pub exit_code: i32,
    /// Signal number that ended the process, when it was signalled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
}

/// The signal [`PtyHandle::kill`] sends (TS default `SIGTERM`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PtySignal {
    /// `SIGTERM`.
    #[default]
    #[serde(rename = "SIGTERM")]
    Term,
    /// `SIGKILL`.
    #[serde(rename = "SIGKILL")]
    Kill,
    /// `SIGHUP`.
    #[serde(rename = "SIGHUP")]
    Hup,
    /// `SIGINT`.
    #[serde(rename = "SIGINT")]
    Int,
}

/// Receives output chunks (decoded UTF-8; sequences split across reads are reassembled).
pub type PtyDataListener = Box<dyn Fn(&str) + Send + Sync>;

/// Receives the exit, once.
pub type PtyExitListener = Box<dyn FnOnce(PtyExit) + Send>;

/// A running pseudo-terminal session.
pub trait PtyHandle: Send + Sync {
    /// OS process id.
    fn pid(&self) -> u32;

    /// Current width in character cells.
    fn cols(&self) -> u16;

    /// Current height in character cells.
    fn rows(&self) -> u16;

    /// Subscribes to output. Output produced while nobody listens is dropped. Dropping the
    /// returned guard unsubscribes.
    fn on_data(&self, listener: PtyDataListener) -> Release;

    /// Subscribes to the exit; a listener added after the exit is called asynchronously once.
    fn on_exit(&self, listener: PtyExitListener) -> Release;

    /// Resolves when the process ended; never fails. Each call returns a new future.
    fn exit(&self) -> BoxFuture<'static, PtyExit>;

    /// Writes keyboard input.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` after the exit.
    fn write(&self, data: &str) -> Result<()>;

    /// Resizes the terminal.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for out-of-range sizes (zero).
    fn resize(&self, cols: u16, rows: u16) -> Result<()>;

    /// Terminates the process; idempotent, never fails.
    fn kill(&self, signal: PtySignal);
}

/// Starts pseudo-terminal sessions.
pub trait PtyPort: Send + Sync {
    /// Starts `shell` in a new pty. Cancelling `opts.cancel` later kills the process.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (bad size, cwd or environment), `NotFound` (missing cwd or
    /// executable), `Unsupported` (no pty support on this platform), `Io` (other spawn
    /// failures), `Cancelled` (`opts.cancel` already cancelled).
    fn spawn(
        &self,
        shell: &ShellSpec,
        options: &PtySpawnOptions,
        opts: &CallOptions,
    ) -> Result<Box<dyn PtyHandle>>;
}
