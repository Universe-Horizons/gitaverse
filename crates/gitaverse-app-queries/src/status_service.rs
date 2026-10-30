//! `StatusService`: the working tree status of a session, read once per generation (port of
//! `queries/status-service.ts`).

use std::sync::Arc;

use gitaverse_app_session::{SessionCacheName, session_cache_areas};
use gitaverse_domain::{UntrackedMode, WorkingTreeStatus};
use gitaverse_kernel::{
    CallOptions, CancellationToken, ErrorCode, Priority, Result, SingleFlight, TimerSource,
};
use gitaverse_ports::StatusOptions;

use crate::internal::call::{app_error, scoped, session_token};
use crate::session_view::{QuerySession, StatusSession};
use crate::types::QueryServiceDeps;

type FlightKey = (usize, UntrackedMode, Vec<u64>);

/// Reads `git status` through the session (Single-flight, compare-and-set cache).
///
/// - The value is cached in `SessionCaches::status` and reused while none of the status areas
///   (`head`, `index`, `worktree`, `opState`, `refs`, `stash`, `config`) changed; a read that
///   raced with a change is not stored (and retried once, see `SessionCaches::load_status`).
/// - Concurrent calls for the same session, untracked mode and generations share one read. A
///   caller that cancels gets `Err(Cancelled)` at once; the read itself is cancelled only when
///   every caller has cancelled.
/// - The read is a working-tree read: a write preempts it and it is re-run after the write.
/// - The untracked-files mode comes from the session's refresh scheduler, which degrades it to
///   `No` above the untracked-files threshold (resource governance).
pub struct StatusService {
    clock: Option<Arc<dyn TimerSource>>,
    flight: SingleFlight<FlightKey, WorkingTreeStatus>,
}

impl std::fmt::Debug for StatusService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusService")
            .field("in_flight", &self.flight.in_flight())
            .finish_non_exhaustive()
    }
}

impl Default for StatusService {
    fn default() -> Self {
        Self::new(QueryServiceDeps::default())
    }
}

impl StatusService {
    /// A service with `deps`.
    pub fn new(deps: QueryServiceDeps) -> Self {
        Self {
            clock: deps.clock,
            flight: SingleFlight::new(),
        }
    }

    /// The status of the session's worktree.
    ///
    /// # Errors
    ///
    /// `Unsupported` for a bare repository; engine errors; `Cancelled`/`Timeout` from `o` (for
    /// this caller only).
    pub async fn get<S: StatusSession + ?Sized>(
        &self,
        session: &S,
        o: &CallOptions,
    ) -> Result<WorkingTreeStatus> {
        let core = session.query();
        let mode = session.untracked_mode();
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Visible,
            |scope| async move {
                if core.info.is_bare {
                    return Err(app_error(
                        ErrorCode::Unsupported,
                        "error.status.bare",
                        "A bare repository has no working tree.",
                        &[],
                    ));
                }
                let g = core.generations.current();
                let gens: Vec<u64> = session_cache_areas(SessionCacheName::Status)
                    .iter()
                    .map(|a| g.get(*a))
                    .collect();
                let key = (session_token(core), mode, gens);
                let owned = core.clone();
                let options = CallOptions {
                    cancel: CancellationToken::new(),
                    ..scope.clone()
                };
                let subscription = CallOptions::with_cancel(scope.cancel.clone());
                self.flight
                    .run(key, &subscription, move |token| async move {
                        read(&owned, mode, options, token).await
                    })
                    .await
            },
        )
        .await
    }
}

/// The shared read: `options` are the first caller's (priority; `timeout` when no clock),
/// `token` the flight's own cancellation.
async fn read(
    session: &QuerySession,
    mode: UntrackedMode,
    options: CallOptions,
    token: CancellationToken,
) -> Result<WorkingTreeStatus> {
    let caches = &session.caches;
    // A value read in another untracked mode does not answer this one.
    if caches
        .status
        .get()
        .is_some_and(|hit| hit.value.untracked_mode != mode)
    {
        caches.status.invalidate();
    }
    let status_opts = StatusOptions {
        untracked: mode,
        ignored: false,
        paths: Vec::new(),
    };
    let lock_opts = CallOptions {
        cancel: token,
        ..options.clone()
    };
    let status_opts = &status_opts;
    let options = &options;
    let lock_opts = &lock_opts;
    caches
        .load_status(mode, || {
            session.lock.worktree_read(
                |s| async move {
                    let opts = CallOptions {
                        cancel: s,
                        ..options.clone()
                    };
                    session
                        .engine
                        .status
                        .status(&session.info, status_opts, &opts)
                        .await
                },
                lock_opts,
            )
        })
        .await
}
