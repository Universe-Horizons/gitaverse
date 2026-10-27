//! The parts of a `RepositorySession` the query services use (port of `queries/session-view.ts`).

use gitaverse_app_session::{RepositorySession, SessionCore};
use gitaverse_domain::UntrackedMode;

/// What a read service needs from a session (TS `Pick<RepositorySession, 'id' | 'info' |
/// 'engine' | 'lock' | 'caches' | 'generations' | 'events' | 'logger'>`): the session core.
/// Every `RepositorySession` dereferences to one, so `&session` can be passed directly.
pub type QuerySession = SessionCore;

/// A session whose refresh scheduler decides the untracked-files mode (status reads; TS
/// `QuerySession & { refresh: Pick<RefreshScheduler, 'untrackedMode'> }`).
pub trait StatusSession: Send + Sync {
    /// The session core.
    fn query(&self) -> &QuerySession;

    /// The untracked-files mode of status reads (the refresh scheduler degrades it to `No`
    /// above the untracked-files threshold).
    fn untracked_mode(&self) -> UntrackedMode;
}

impl StatusSession for RepositorySession {
    fn query(&self) -> &QuerySession {
        self.core()
    }

    fn untracked_mode(&self) -> UntrackedMode {
        self.refresh.untracked_mode()
    }
}
