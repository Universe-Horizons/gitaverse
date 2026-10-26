//! External launcher port: starts external programs (diff/merge tools, editors, terminals,
//! file managers) without waiting for them.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/application/src/settings/launcher.ts`. Its implementation over
//! [`ProcessSpawnerPort`](crate::ProcessSpawnerPort), `SpawnerExternalLauncher`, stays in the
//! application crate.

use std::fmt;
use std::path::PathBuf;

use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use serde::{Deserialize, Serialize};

use super::process::ProcessExit;

/// A program to start: no shell, `args` are passed verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRequest {
    /// The program.
    pub executable: PathBuf,
    /// Its arguments.
    pub args: Vec<String>,
    /// Working directory; the host's when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

/// A started external program.
pub struct LaunchedTool {
    /// OS process id when known.
    pub pid: Option<u32>,
    /// Resolves when the program ends; never fails.
    pub exit: BoxFuture<'static, ProcessExit>,
}

impl fmt::Debug for LaunchedTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchedTool")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// Starts external programs.
pub trait ExternalLauncherPort: Send + Sync {
    /// Starts `request` and returns without waiting for it to end. A later cancellation of
    /// `opts.cancel` terminates the program.
    ///
    /// # Errors
    ///
    /// `NotFound` when the program does not exist, `Io` for other start failures, `Cancelled`
    /// when `opts.cancel` is already cancelled.
    fn launch(&self, request: &LaunchRequest, opts: &CallOptions) -> Result<LaunchedTool>;
}
