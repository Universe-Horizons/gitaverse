//! One opened repository (one worktree): its engine, lock, generations, caches and refresh. Port
//! of `session/repository-session.ts` and the `SessionCore` interface of
//! `session/session-types.ts`.

use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, CallOptions, EventBus, Result};
use gitaverse_ports::GitEngine;

use crate::commit_graph_maintenance::MaintainedSession;
use crate::generation_clock::GenerationClock;
use crate::refresh_scheduler::{RefreshChange, RefreshScheduler};
use crate::repo_lock::RepoLock;
use crate::resource_governor::GovernedSession;
use crate::session_caches::SessionCaches;
use crate::session_types::{RepoEvent, SessionVisibility};
use crate::watcher_hub::WatchedSession;

static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
struct CoreState {
    visibility: SessionVisibility,
    disposed: bool,
}

#[derive(Debug)]
struct CoreShared {
    state: Mutex<CoreState>,
    serial: u64,
}

impl CoreShared {
    fn state(&self) -> MutexGuard<'_, CoreState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Construction parameters of [`SessionCore`].
#[derive(Debug, Clone)]
pub struct SessionCoreInit {
    /// The session id.
    pub id: RepoId,
    /// The repository (one worktree).
    pub info: RepositoryInfo,
    /// The engine of the repository.
    pub engine: GitEngine,
    /// The session's lock.
    pub lock: Arc<RepoLock>,
    /// The session's caches.
    pub caches: Arc<SessionCaches>,
    /// The session's generations.
    pub generations: Arc<GenerationClock>,
    /// Initial visibility (TS default `'visible'`).
    pub visibility: SessionVisibility,
}

/// The parts of a session the refresh scheduler, watcher hub and governor use: everything but
/// the refresh scheduler itself and `dispose` (TS interface `SessionCore`).
///
/// Clones share the session: the members are shared handles and the visibility is shared state.
#[derive(Clone)]
pub struct SessionCore {
    /// The session id.
    pub id: RepoId,
    /// The repository (one worktree).
    pub info: RepositoryInfo,
    /// The engine of the repository.
    pub engine: GitEngine,
    /// The session's lock.
    pub lock: Arc<RepoLock>,
    /// The session's caches.
    pub caches: Arc<SessionCaches>,
    /// The session's generations.
    pub generations: Arc<GenerationClock>,
    /// `repo.changed`, `repo.degraded`, `refresh.failed`, `repo.visibilityChanged`.
    pub events: EventBus<RepoEvent>,
    shared: Arc<CoreShared>,
}

impl fmt::Debug for SessionCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCore")
            .field("id", &self.id)
            .field("visibility", &self.visibility())
            .finish_non_exhaustive()
    }
}

impl SessionCore {
    /// A session core with a fresh event bus.
    pub fn new(init: SessionCoreInit) -> Self {
        Self {
            id: init.id,
            info: init.info,
            engine: init.engine,
            lock: init.lock,
            caches: init.caches,
            generations: init.generations,
            events: EventBus::new(),
            shared: Arc::new(CoreShared {
                state: Mutex::new(CoreState {
                    visibility: init.visibility,
                    disposed: false,
                }),
                serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
            }),
        }
    }

    /// How visible the session is.
    pub fn visibility(&self) -> SessionVisibility {
        self.shared.state().visibility
    }

    /// Changes the visibility and emits `repo.visibilityChanged` when it changed; ignored once
    /// the session is disposed.
    pub fn set_visibility(&self, visibility: SessionVisibility) {
        {
            let mut state = self.shared.state();
            if state.disposed || state.visibility == visibility {
                return;
            }
            state.visibility = visibility;
        }
        self.events
            .emit(&RepoEvent::VisibilityChanged { visibility });
    }

    /// Whether `other` is a handle of the same session.
    pub fn same_session(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    pub(crate) fn serial(&self) -> u64 {
        self.shared.serial
    }

    pub(crate) fn is_disposed(&self) -> bool {
        self.shared.state().disposed
    }

    /// Marks the session disposed; returns whether it was not already.
    fn mark_disposed(&self) -> bool {
        let mut state = self.shared.state();
        !std::mem::replace(&mut state.disposed, true)
    }
}

/// Runs once on dispose, after the refresh stopped and before the engine is disposed.
pub(crate) type DisposeHook = Box<dyn FnOnce() -> BoxFuture<'static, Result<()>> + Send>;

/// An opened repository. Created only by `RepositoryRegistry::open` (the constructor is not
/// public, the Rust form of the TS brand); disposed by `RepositoryRegistry::close` (or
/// [`dispose`](Self::dispose), which also removes it from the registry).
///
/// Dereferences to its [`SessionCore`] (`session.lock`, `session.events`, ...).
pub struct RepositorySession {
    core: SessionCore,
    /// The session's refresh scheduler.
    pub refresh: RefreshScheduler,
    on_dispose: Mutex<Option<DisposeHook>>,
    disposing: async_lock::OnceCell<()>,
    watching: AtomicBool,
}

impl fmt::Debug for RepositorySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositorySession")
            .field("id", &self.core.id)
            .field("disposed", &self.disposed())
            .finish_non_exhaustive()
    }
}

impl Deref for RepositorySession {
    type Target = SessionCore;

    fn deref(&self) -> &SessionCore {
        &self.core
    }
}

impl RepositorySession {
    pub(crate) fn new(
        core: SessionCore,
        refresh: RefreshScheduler,
        on_dispose: DisposeHook,
    ) -> Self {
        Self {
            core,
            refresh,
            on_dispose: Mutex::new(Some(on_dispose)),
            disposing: async_lock::OnceCell::new(),
            watching: AtomicBool::new(true),
        }
    }

    /// A session that no registry owns: [`dispose`](Self::dispose) stops `refresh`, empties the
    /// caches, disposes the engine and drops the listeners, with no registry hook.
    ///
    /// Needed by `gitaverse-application-testing` and the test fakes of the modules above this
    /// crate: TS tests build structural fakes of `RepositorySession` (rewrite, integrations,
    /// workspaces, remote fixtures), which Rust builds from real parts with this constructor.
    /// Hosts open sessions with `RepositoryRegistry::open`.
    pub fn unregistered(core: SessionCore, refresh: RefreshScheduler) -> Self {
        Self::new(core, refresh, Box::new(|| Box::pin(async { Ok(()) })))
    }

    /// The session core (also reachable through `Deref`).
    pub fn core(&self) -> &SessionCore {
        &self.core
    }

    /// How visible the session is (see [`SessionCore::visibility`]).
    pub fn visibility(&self) -> SessionVisibility {
        self.core.visibility()
    }

    /// Changes the visibility (see [`SessionCore::set_visibility`]).
    pub fn set_visibility(&self, visibility: SessionVisibility) {
        self.core.set_visibility(visibility);
    }

    /// Whether [`dispose`](Self::dispose) was called.
    pub fn disposed(&self) -> bool {
        self.core.is_disposed()
    }

    /// Whether the file watcher runs for this session (false: refresh on demand only).
    pub(crate) fn watching(&self) -> bool {
        self.watching.load(Ordering::SeqCst)
    }

    pub(crate) fn set_watching(&self, watching: bool) {
        self.watching.store(watching, Ordering::SeqCst);
    }

    /// Stops refresh, runs the registry's hook (releasing watchers and budget), empties the
    /// caches, disposes the engine and drops every listener. Idempotent: concurrent and later
    /// calls wait for the first one. Never fails; a failing hook is logged.
    pub async fn dispose(&self) {
        self.core.mark_disposed();
        self.disposing
            .get_or_init(|| async {
                self.refresh.stop();
                let hook = self
                    .on_dispose
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(hook) = hook
                    && let Err(e) = hook().await
                {
                    tracing::error!(
                        repo_id = %self.core.id,
                        code = e.code().as_str(),
                        "session dispose hook failed"
                    );
                }
                self.core.caches.dispose();
                self.core.engine.dispose().await;
                self.core.events.clear();
            })
            .await;
    }
}

impl GovernedSession for SessionCore {
    fn id(&self) -> &RepoId {
        &self.id
    }

    fn visibility(&self) -> SessionVisibility {
        SessionCore::visibility(self)
    }

    fn events(&self) -> &EventBus<RepoEvent> {
        &self.events
    }

    fn set_visibility(&self, visibility: SessionVisibility) {
        SessionCore::set_visibility(self, visibility);
    }
}

impl GovernedSession for RepositorySession {
    fn id(&self) -> &RepoId {
        &self.core.id
    }

    fn visibility(&self) -> SessionVisibility {
        self.core.visibility()
    }

    fn events(&self) -> &EventBus<RepoEvent> {
        &self.core.events
    }

    fn set_visibility(&self, visibility: SessionVisibility) {
        self.core.set_visibility(visibility);
    }
}

impl WatchedSession for RepositorySession {
    fn id(&self) -> &RepoId {
        &self.core.id
    }

    fn info(&self) -> &RepositoryInfo {
        &self.core.info
    }

    fn visibility(&self) -> SessionVisibility {
        self.core.visibility()
    }

    fn events(&self) -> &EventBus<RepoEvent> {
        &self.core.events
    }

    fn notify(&self, changes: &[RefreshChange]) {
        self.refresh.notify(changes);
    }

    fn set_watched(&self, reason: &str, watched: bool) {
        self.refresh.set_watched(reason, watched);
    }

    fn ignored_directories(&self) -> BoxFuture<'_, Result<Vec<String>>> {
        Box::pin(async move {
            let opts = CallOptions::default();
            self.core
                .engine
                .status
                .ignored_directories(&self.core.info, &opts)
                .await
        })
    }
}

impl MaintainedSession for SessionCore {
    fn id(&self) -> &RepoId {
        &self.id
    }

    fn info(&self) -> &RepositoryInfo {
        &self.info
    }

    fn engine(&self) -> &GitEngine {
        &self.engine
    }

    fn lock(&self) -> &Arc<RepoLock> {
        &self.lock
    }
}

impl MaintainedSession for RepositorySession {
    fn id(&self) -> &RepoId {
        &self.core.id
    }

    fn info(&self) -> &RepositoryInfo {
        &self.core.info
    }

    fn engine(&self) -> &GitEngine {
        &self.core.engine
    }

    fn lock(&self) -> &Arc<RepoLock> {
        &self.core.lock
    }
}

#[cfg(test)]
#[path = "repository_session_tests.rs"]
mod tests;
