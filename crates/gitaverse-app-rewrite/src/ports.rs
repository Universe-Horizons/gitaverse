//! The rewrite ports a session uses and where they come from (port of `rewrite/ports.ts`).
//!
//! The port traits and records themselves (`MergePort`, `RebasePort`, `CherryPickPort`,
//! `SequencerPort`, `ConflictPort`, `MergeToolPort`, `ConflictEntry`, `MergeOutcome`, ...) live in
//! `gitaverse-ports` since the wave 2 port consolidation; the TS structural copies in `ports.ts`
//! are those traits. This module keeps the TS record of them ([`RewritePorts`]) and the lookup
//! ([`RewritePortsSource`], [`rewrite_ports_of`]).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{
    CherryPickPort, ConflictPort, ConflictSide, MergePort, MergeToolPort, RebasePort, SequencerPort,
};

/// Which side a quick resolve takes (TS `ConflictTakeSide`; the ports crate's `ConflictSide`).
pub type ConflictTakeSide = ConflictSide;

/// The rewrite ports of one engine (TS `RewritePorts`; the git CLI rewrite engine provides
/// them). Cloning shares the ports.
#[derive(Clone)]
pub struct RewritePorts {
    /// Merging and merge previews.
    pub merge: Arc<dyn MergePort>,
    /// Rebasing.
    pub rebase: Arc<dyn RebasePort>,
    /// Cherry-picking.
    pub cherry_pick: Arc<dyn CherryPickPort>,
    /// Continue, skip, abort and state of the operation in progress.
    pub sequencer: Arc<dyn SequencerPort>,
    /// Conflicted paths.
    pub conflicts: Arc<dyn ConflictPort>,
    /// External merge tools (`Unsupported` without it).
    pub merge_tool: Option<Arc<dyn MergeToolPort>>,
}

impl fmt::Debug for RewritePorts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewritePorts")
            .field("merge_tool", &self.merge_tool.is_some())
            .finish_non_exhaustive()
    }
}

/// Looks up the rewrite ports of a session.
pub type RewritePortsLookup = Arc<dyn Fn(&RepositorySession) -> Option<RewritePorts> + Send + Sync>;

/// Where the rewrite ports of a session come from (TS `RewritePortsSource`): one engine for every
/// session (the ports take the repository as an argument), or a function of the session. When
/// no source is given, the session's engine is asked ([`engine_ports_source`]).
#[derive(Clone)]
pub enum RewritePortsSource {
    /// The same ports for every session.
    Fixed(RewritePorts),
    /// A function of the session (`None`: the session has none).
    Lookup(RewritePortsLookup),
}

impl fmt::Debug for RewritePortsSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(p) => f.debug_tuple("Fixed").field(p).finish(),
            Self::Lookup(_) => f.write_str("Lookup(..)"),
        }
    }
}

impl From<RewritePorts> for RewritePortsSource {
    fn from(ports: RewritePorts) -> Self {
        Self::Fixed(ports)
    }
}

/// The rewrite ports carried by the session's engine (TS `enginePortsSource`, which reads
/// `engine.merge`, `engine.rebase`, ...).
///
/// `gitaverse_ports::GitEngine` has no rewrite members yet (they are the 0.4 members it
/// announces), so this is always `None` and hosts pass the git CLI rewrite engine as a
/// [`RewritePortsSource`]; see this crate's `PARITY.md`.
pub fn engine_ports_source(_session: &RepositorySession) -> Option<RewritePorts> {
    None
}

/// Resolves the ports of `session` from `source` (default: the session's engine).
///
/// # Errors
///
/// `Unsupported` (`rewrite.portsUnsupported`) when the source has no ports for the session.
pub fn rewrite_ports_of(
    session: &RepositorySession,
    source: Option<&RewritePortsSource>,
) -> Result<RewritePorts> {
    let ports = match source {
        None => engine_ports_source(session),
        Some(RewritePortsSource::Fixed(p)) => Some(p.clone()),
        Some(RewritePortsSource::Lookup(f)) => f(session),
    };
    ports.ok_or_else(|| {
        AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "rewrite.portsUnsupported",
                "The repository engine cannot merge, rebase or cherry-pick.",
            ),
        )
    })
}
