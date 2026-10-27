//! Short-lived repository sessions for bulk work. A workspace can list hundreds of repositories,
//! so background work opens a session, uses it and closes it again, unless the repository was
//! already open (a tab) or was taken over by the user meanwhile. Port of
//! `workspaces/internal/sessions.ts`.
//!
//! The registry has no reference counting, so the workspace services keep their own leases per
//! session id: a session that a bulk run, the WIP view and the Launchpad use at the same time is
//! closed only when the last of them is done, and only when one of them opened it. TS kept the
//! leases in a `WeakMap` keyed by the registry; Rust keeps them in [`WorkspaceSessions`], a
//! cloneable handle over the registry whose clones share one lease table
//! ([`create_workspace_services`](crate::create_workspace_services) hands one handle to every
//! service).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::{Arc, Mutex};

use futures_lite::FutureExt;
use gitaverse_app_session::{
    OpenOptions, RepoSummary, RepositoryRegistry, RepositorySession, SessionVisibility,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{BoxFuture, CallOptions, Result};

use crate::call::call_of;
use crate::errors::{panic_text, unexpected};
use crate::pool::lock;

/// What the workspace services need from the `RepositoryRegistry` (TS `SessionProvider`,
/// `Pick<RepositoryRegistry, 'open' | 'close' | 'list'>`).
pub trait SessionProvider: Send + Sync {
    /// Opens the repository containing `path` (or returns its open session).
    ///
    /// # Errors
    ///
    /// See `RepositoryRegistry::open`.
    fn open<'a>(
        &'a self,
        path: &'a Path,
        open: OpenOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RepositorySession>>>;

    /// Closes the session with `id` (a no-op when it is not open).
    fn close<'a>(&'a self, id: &'a RepoId, opts: &'a CallOptions) -> BoxFuture<'a, ()>;

    /// The open sessions (only their ids are read).
    fn list(&self) -> Vec<RepoSummary>;
}

impl SessionProvider for RepositoryRegistry {
    fn open<'a>(
        &'a self,
        path: &'a Path,
        open: OpenOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RepositorySession>>> {
        Box::pin(RepositoryRegistry::open(self, path, open, opts))
    }

    fn close<'a>(&'a self, id: &'a RepoId, opts: &'a CallOptions) -> BoxFuture<'a, ()> {
        Box::pin(RepositoryRegistry::close(self, id, opts))
    }

    fn list(&self) -> Vec<RepoSummary> {
        RepositoryRegistry::list(self)
    }
}

#[derive(Debug)]
struct Lease {
    /// Calls currently using the session.
    count: usize,
    /// Some call found the session not open before it opened it (workspace work opened it).
    opened: bool,
    /// Some call asked to keep it open (or was dropped while using it).
    keep: bool,
    /// Visibility it was opened with; a change means the user took it over.
    visibility: SessionVisibility,
}

/// The session registry of the workspace services with their leases (see the module
/// documentation). Clones share the registry and the leases.
#[derive(Clone)]
pub struct WorkspaceSessions {
    provider: Arc<dyn SessionProvider>,
    leases: Arc<Mutex<HashMap<RepoId, Lease>>>,
}

impl fmt::Debug for WorkspaceSessions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceSessions")
            .field("leases", &lock(&self.leases).len())
            .finish_non_exhaustive()
    }
}

impl WorkspaceSessions {
    /// A handle over `provider` with an empty lease table.
    pub fn new(provider: Arc<dyn SessionProvider>) -> Self {
        Self {
            provider,
            leases: Arc::default(),
        }
    }

    /// The registry.
    pub fn provider(&self) -> &Arc<dyn SessionProvider> {
        &self.provider
    }
}

/// Options of [`with_session`] (TS `WithSessionOptions` without its `CallOptions` half).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WithSessionOptions {
    /// Visibility the session is opened with (default `Background`).
    pub(crate) visibility: Option<SessionVisibility>,
    /// Leave a session this call opened open (default false).
    pub(crate) keep_open: bool,
}

/// Gives the lease back when a call ends without reaching its normal end (its future was
/// dropped): the session then stays open, as if somebody had asked to keep it (TS could not
/// drop a running call; closing needs an `.await` that `Drop` cannot do).
struct LeaseGuard<'a> {
    leases: &'a Mutex<HashMap<RepoId, Lease>>,
    id: RepoId,
    armed: bool,
}

impl Drop for LeaseGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut leases = lock(self.leases);
        if let Some(lease) = leases.get_mut(&self.id) {
            lease.count = lease.count.saturating_sub(1);
            lease.keep = true;
            if lease.count == 0 {
                leases.remove(&self.id);
            }
        }
    }
}

/// Runs `f` on the session of the repository at `path`; `f` also learns whether this call
/// opened it.
///
/// - A session that was open before (by anybody but workspace work) stays open.
/// - A session workspace work opened is closed once no workspace call uses it any more, unless
///   a call asked for `keep_open`, or somebody changed its visibility in the meantime (the user
///   opened it in a tab: it is theirs now).
/// - A panic in `f` is a defect: it becomes `Internal` and the session is still released.
///
/// # Errors
///
/// The error of opening the repository, else the result of `f`.
pub(crate) async fn with_session<T, F, Fut>(
    sessions: &WorkspaceSessions,
    path: &str,
    w: WithSessionOptions,
    o: &CallOptions,
    f: F,
) -> Result<T>
where
    F: FnOnce(Arc<RepositorySession>, bool) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    // Compared by session id after opening: the registry resolves symbolic links and folders.
    let before: HashSet<RepoId> = sessions.provider.list().into_iter().map(|s| s.id).collect();
    // Sessions that were open only because workspace work opened them (and nobody asked to
    // keep them), with the visibility they were opened with. A call that listed such a session
    // and opened it after its last user closed it gets a new session that is still ours (TS
    // had the same window, but a quick open rarely hit it).
    let ours: HashMap<RepoId, SessionVisibility> = lock(&sessions.leases)
        .iter()
        .filter(|(_, l)| l.opened && !l.keep)
        .map(|(id, l)| (id.clone(), l.visibility))
        .collect();
    let visibility = w.visibility.unwrap_or(SessionVisibility::Background);
    let session = sessions
        .provider
        .open(
            Path::new(path),
            OpenOptions {
                visibility: Some(visibility),
            },
            &call_of(o, None),
        )
        .await?;
    let id = session.id.clone();
    let opened = !before.contains(&id) || ours.get(&id) == Some(&session.visibility());
    {
        let mut leases = lock(&sessions.leases);
        let lease = leases.entry(id.clone()).or_insert_with(|| Lease {
            count: 0,
            opened: false,
            keep: false,
            visibility: session.visibility(),
        });
        lease.count += 1;
        // A concurrent call may list the session while another call's open is still in flight
        // (it is registered before that call resumes): one call that opened it is enough.
        lease.opened |= opened;
        lease.keep |= w.keep_open;
    }
    let mut guard = LeaseGuard {
        leases: &sessions.leases,
        id: id.clone(),
        armed: true,
    };
    let result = match AssertUnwindSafe(f(Arc::clone(&session), opened))
        .catch_unwind()
        .await
    {
        Ok(r) => r,
        // Unit-of-work boundary (rust-coding-standards.md §5.6): services return Results; a
        // panic is a defect, but the session must not leak.
        Err(payload) => Err(unexpected().with_cause_message(panic_text(payload.as_ref()))),
    };
    guard.armed = false;
    let close = {
        let mut leases = lock(&sessions.leases);
        match leases.get_mut(&id) {
            Some(lease) => {
                lease.count = lease.count.saturating_sub(1);
                if lease.count == 0 {
                    let owned =
                        lease.opened && !lease.keep && session.visibility() == lease.visibility;
                    leases.remove(&id);
                    owned
                } else {
                    false
                }
            }
            None => false,
        }
    };
    if close {
        sessions.provider.close(&id, &CallOptions::default()).await;
    }
    result
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
