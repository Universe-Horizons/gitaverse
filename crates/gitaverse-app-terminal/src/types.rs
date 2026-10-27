//! Types of the terminal module: ids, info records, options and events. Port of
//! `terminal/types.ts`.
//!
//! The pty surface of the TS file (`TerminalPtyPort`, `TerminalPty`, `TerminalShellSpec`,
//! `TerminalExit`) is the `gitaverse-ports` pty port ([`PtyPort`](gitaverse_ports::PtyPort),
//! [`PtyHandle`](gitaverse_ports::PtyHandle), [`ShellSpec`](gitaverse_ports::ShellSpec),
//! [`PtyExit`]), moved there by the port consolidation (rust-port-plan.md §3).

use std::collections::BTreeMap;
use std::fmt;

use gitaverse_domain::{RepoId, RepoPath};
use gitaverse_kernel::Release;
use gitaverse_ports::PtyExit;
use serde::{Deserialize, Serialize};

/// Identifies one terminal session; unique within a service (TS brand `TerminalId`). The
/// service issues them (`term-1`, `term-2`, ... or the injected id source); any string can be
/// wrapped to look one up.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TerminalId(String);

impl TerminalId {
    /// Wraps `id`.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TerminalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for TerminalId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// `running` until the process ends; an exited terminal stays listed until it is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalState {
    /// The process runs.
    Running,
    /// The process ended; the output stays replayable until `close`.
    Exited,
}

/// Public description of one terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    /// The terminal.
    pub id: TerminalId,
    /// The repository (session) it belongs to.
    pub repo_id: RepoId,
    /// The worktree the terminal was opened for (its starting directory).
    pub worktree: RepoPath,
    /// Last working directory the shell reported (OSC 7 / OSC 9;9); the worktree until then.
    pub cwd: RepoPath,
    /// Running or exited.
    pub state: TerminalState,
    /// How the process ended, once it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<PtyExit>,
    /// Width in character cells.
    pub cols: u16,
    /// Height in character cells.
    pub rows: u16,
    /// OS process id of the shell.
    pub pid: u32,
    /// Output currently held for replay, in UTF-16 code units (TS characters).
    pub buffered_chars: usize,
}

/// Why a terminal was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalCloseReason {
    /// `close` was called.
    Requested,
    /// The repository's session closed (`close_session`, `watch_registry`).
    SessionClosed,
    /// The service was disposed.
    ServiceDisposed,
}

impl TerminalCloseReason {
    /// The TypeScript string (`requested`, `sessionClosed`, `serviceDisposed`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::SessionClosed => "sessionClosed",
            Self::ServiceDisposed => "serviceDisposed",
        }
    }
}

/// Events of [`TerminalService::events`](crate::TerminalService::events) (TS
/// `TerminalEventMap`). [`name`](Self::name) returns the TS event name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    /// `terminal.opened`.
    Opened {
        /// The new terminal.
        info: TerminalInfo,
    },
    /// `terminal.data`: output.
    Data {
        /// The terminal.
        id: TerminalId,
        /// The chunk, unmodified.
        data: String,
        /// UTF-16 code units produced before this chunk.
        offset: u64,
    },
    /// `terminal.cwd`: the shell reported a new working directory.
    Cwd {
        /// The terminal.
        id: TerminalId,
        /// The new directory.
        cwd: RepoPath,
    },
    /// `terminal.resized`.
    Resized {
        /// The terminal.
        id: TerminalId,
        /// New width.
        cols: u16,
        /// New height.
        rows: u16,
    },
    /// `terminal.exited`: the process ended on its own (not during a close).
    Exited {
        /// The terminal.
        id: TerminalId,
        /// How it ended.
        exit: PtyExit,
    },
    /// `terminal.closed`: the terminal was closed and forgotten.
    Closed {
        /// The terminal.
        id: TerminalId,
        /// Why.
        reason: TerminalCloseReason,
    },
}

impl TerminalEvent {
    /// The TypeScript event name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Opened { .. } => "terminal.opened",
            Self::Data { .. } => "terminal.data",
            Self::Cwd { .. } => "terminal.cwd",
            Self::Resized { .. } => "terminal.resized",
            Self::Exited { .. } => "terminal.exited",
            Self::Closed { .. } => "terminal.closed",
        }
    }
}

/// Options of [`TerminalService::open`](crate::TerminalService::open) (TS
/// `OpenTerminalOptions` without its `signal`, which is the `CallOptions` parameter).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenTerminalOptions {
    /// Starting directory: the session's worktree (default) or another worktree of the same
    /// repository (when the service has `list_worktrees`).
    pub worktree: Option<String>,
    /// Initial width (the pty port's default 80 when absent).
    pub cols: Option<u16>,
    /// Initial height (the pty port's default 24 when absent).
    pub rows: Option<u16>,
    /// Extra environment variables for the shell.
    pub env: Option<BTreeMap<String, String>>,
}

/// What [`TerminalService::attach`](crate::TerminalService::attach) returns. Dropping it (or
/// calling [`release`](Self::release)) detaches the listener.
#[must_use = "dropping the attachment detaches the listener"]
#[derive(Debug)]
pub struct TerminalAttachment {
    /// Output produced before attaching (up to the buffer cap), in order.
    pub replay: String,
    /// True when older output was dropped to respect the cap.
    pub truncated: bool,
    /// UTF-16 code units produced before the first chunk the listener will get.
    pub offset: u64,
    pub(crate) release: Release,
}

impl TerminalAttachment {
    /// Detaches the listener.
    pub fn release(self) {
        self.release.release();
    }
}

/// Filter of [`TerminalService::list`](crate::TerminalService::list).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalFilter {
    /// Only this repository's terminals.
    pub repo_id: Option<RepoId>,
    /// Only terminals opened for this worktree (separators and a trailing slash ignored).
    pub worktree: Option<String>,
}
