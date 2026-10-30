//! The registry of opened repositories: one session per worktree, sharing watchers and the
//! resource budget (Registry pattern, architecture.md §5). Port of
//! `session/repository-registry.ts`.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, Message, Metrics,
    Release, Result, SingleFlight, deferred,
};
use gitaverse_ports::{ClockPort, FileSystemPort, FileWatcherPort, GitEngine};
use serde::Serialize;

use crate::generation_clock::GenerationClock;
use crate::paths::{normalise_path, path_key};
use crate::refresh_scheduler::{
    DEGRADED_WATCH, RefreshScheduler, RefreshSchedulerDeps, RefreshSchedulerOptions,
};
use crate::repo_lock::{RepoLock, RepoLockDeps};
use crate::repository_session::{RepositorySession, SessionCore, SessionCoreInit};
use crate::resource_governor::{GovernedSession, ResourceGovernor};
use crate::session_caches::{SessionCaches, SessionCachesOptions};
use crate::session_types::{RepoEvent, SessionVisibility};
use crate::tasks::BackgroundTasks;
use crate::watcher_hub::{WatchedSession, WatcherHub};

/// Creates engines for repositories. `discover` turns a user path into `RepositoryInfo` (the
/// host binds it to the git CLI engine's `RepositoryDiscoveryPort`), `create` builds the engine
/// for one repository.
pub trait EngineFactory: Send + Sync {
    /// The repository containing `path`.
    ///
    /// # Errors
    ///
    /// `NotARepository` / `NotFound` as `RepositoryDiscoveryPort::discover`.
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>>;

    /// The engine of `repo`.
    ///
    /// # Errors
    ///
    /// Whatever building the engine fails with (`GitNotFound`, ...).
    fn create<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>>;
}

/// One open session as listed by [`RepositoryRegistry::list`] (tabs, worktree grouping).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoSummary {
    /// The session id.
    pub id: RepoId,
    /// Worktree root, or the git dir of a bare repository.
    pub path: String,
    /// The git dir.
    pub git_dir: String,
    /// The common git dir.
    pub common_dir: String,
    /// Sessions with the same group are worktrees of one repository (its common dir).
    pub worktree_group: String,
    /// Bare repository.
    pub is_bare: bool,
    /// A linked worktree (`git worktree add`), not the main one.
    pub is_linked_worktree: bool,
    /// The session's visibility.
    pub visibility: SessionVisibility,
    /// False when the file watcher could not start for this session (e.g. inotify limits):
    /// changes are then seen only through explicit refreshes (`refresh.force_refresh` on
    /// focus).
    pub watching: bool,
}

/// Events of [`RepositoryRegistry::events`] (TS `RegistryEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryEvent {
    /// `repo.opened`.
    Opened {
        /// The new session.
        summary: RepoSummary,
    },
    /// `repo.closed`.
    Closed {
        /// The closed session.
        id: RepoId,
    },
}

impl RegistryEvent {
    /// The TypeScript event name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Opened { .. } => "repo.opened",
            Self::Closed { .. } => "repo.closed",
        }
    }
}

/// Collaborators of [`RepositoryRegistry`].
#[derive(Clone)]
pub struct RepositoryRegistryDeps {
    /// Discovery and engines.
    pub engine_factory: Arc<dyn EngineFactory>,
    /// The file watcher (shared through the registry's `WatcherHub`).
    pub watcher: Arc<dyn FileWatcherPort>,
    /// Fingerprints and `HEAD` for the refresh schedulers.
    pub fs: Arc<dyn FileSystemPort>,
    /// Timers.
    pub clock: Arc<dyn ClockPort>,
    /// `session.opened`, `session.closed` and the lock metrics.
    pub metrics: Arc<dyn Metrics>,
    /// Byte budget and `cat-file` tokens.
    pub governor: Arc<ResourceGovernor>,
    /// Refresh tuning for new sessions (default debounce 150 ms to 2 s).
    pub refresh: RefreshSchedulerOptions,
}

impl fmt::Debug for RepositoryRegistryDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryRegistryDeps")
            .field("refresh", &self.refresh)
            .finish_non_exhaustive()
    }
}

/// Options of [`RepositoryRegistry::open`] (TS `OpenOptions` without its `CallOptions` half).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenOptions {
    /// Initial visibility (default `Visible`).
    pub visibility: Option<SessionVisibility>,
}

#[derive(Default)]
struct RegState {
    /// In opening order.
    sessions: Vec<(RepoId, Arc<RepositorySession>)>,
    by_git_dir: HashMap<String, Arc<RepositorySession>>,
    disposed: bool,
}

struct RegInner {
    deps: RepositoryRegistryDeps,
    hub: WatcherHub,
    tasks: BackgroundTasks,
    events: EventBus<RegistryEvent>,
    state: Mutex<RegState>,
    open_path: SingleFlight<String, Arc<RepositorySession>>,
    creating: SingleFlight<String, Arc<RepositorySession>>,
}

fn lock(m: &Mutex<RegState>) -> MutexGuard<'_, RegState> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens, finds and closes repository sessions.
///
/// - [`open`](Self::open) discovers the repository containing `path`; a second open of any path
///   in the same worktree returns the existing session (concurrent opens share one attempt).
/// - Each worktree is its own session; worktrees of one repository share one git-dir watcher
///   (`WatcherHub`) and are grouped by `RepoSummary::worktree_group`. A session's id is the
///   engine's `RepositoryInfo::id`, suffixed with the worktree name when another worktree of
///   the same repository already uses it.
/// - A session whose watcher cannot start stays usable (`RepoSummary::watching` is false);
///   hosts then refresh on focus.
///
/// Background work of every session (debounced refreshes, status reloads, watch restarts) runs
/// on the registry's [`BackgroundTasks`]: the host spawns [`run`](Self::run) (Rust addition).
pub struct RepositoryRegistry {
    inner: Arc<RegInner>,
    /// `repo.opened` and `repo.closed`.
    pub events: EventBus<RegistryEvent>,
}

impl fmt::Debug for RepositoryRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryRegistry")
            .field("sessions", &lock(&self.inner.state).sessions.len())
            .finish_non_exhaustive()
    }
}

fn disposed_error() -> AppError {
    AppError::new(
        ErrorCode::PreconditionFailed,
        Message::new(
            "session.registry.disposed",
            "The repository registry was shut down.",
        ),
    )
}

/// The session was closed (by `close` or `dispose`) before `open` could return it.
fn closed_while_opening_error() -> AppError {
    AppError::new(
        ErrorCode::PreconditionFailed,
        Message::new(
            "session.registry.closedWhileOpening",
            "The repository was closed while it was being opened.",
        ),
    )
}

fn with_cancel(token: &CancellationToken) -> CallOptions {
    CallOptions::with_cancel(token.clone())
}

impl RepositoryRegistry {
    /// An empty registry.
    pub fn new(deps: RepositoryRegistryDeps) -> Self {
        let tasks = BackgroundTasks::new();
        let events = EventBus::new();
        Self {
            inner: Arc::new(RegInner {
                hub: WatcherHub::new(Arc::clone(&deps.watcher), tasks.clone()),
                deps,
                tasks,
                events: events.clone(),
                state: Mutex::default(),
                open_path: SingleFlight::new(),
                creating: SingleFlight::new(),
            }),
            events,
        }
    }

    /// The background work of every session (see the type docs).
    pub fn tasks(&self) -> &BackgroundTasks {
        &self.inner.tasks
    }

    /// Drives the sessions' background work until `cancel` is cancelled; what a host spawns.
    pub async fn run(&self, cancel: CancellationToken) {
        self.inner.tasks.run(cancel).await;
    }

    /// Opens the repository containing `path` (or returns the open session of that worktree).
    ///
    /// # Errors
    ///
    /// The error of `EngineFactory::discover`/`create` (`NotARepository`, `NotFound`, ...),
    /// `Cancelled`/`Timeout` from `opts`, `PreconditionFailed` after
    /// [`dispose`](Self::dispose) or when the session was closed while it was being opened.
    pub async fn open(
        &self,
        path: &Path,
        open: OpenOptions,
        opts: &CallOptions,
    ) -> Result<Arc<RepositorySession>> {
        if lock(&self.inner.state).disposed {
            return Err(disposed_error());
        }
        let key = path_key(&path.to_string_lossy());
        let inner = Arc::clone(&self.inner);
        let path = path.to_path_buf();
        let visibility = open.visibility.unwrap_or(SessionVisibility::Visible);
        let tasks = self.inner.tasks.clone();
        // The open runs as a background task, as the TS promise does: a caller that goes away
        // does not stop it, so a half-made session is always cleaned up. The caller drives the
        // tasks while it waits, so no runner is needed.
        let flight = self.inner.open_path.run(key, opts, move |token| {
            let (resolve, outcome) = deferred::<Result<Arc<RepositorySession>>>();
            tasks.spawn(async move {
                resolve.resolve(inner.open(path, visibility, token).await);
            });
            async move {
                outcome
                    .await
                    .unwrap_or_else(|| Err(AppError::internal("repository open task dropped")))
            }
        });
        self.inner.tasks.drive_until(flight).await
    }

    /// The open session with `id`.
    pub fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        lock(&self.inner.state)
            .sessions
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, s)| Arc::clone(s))
    }

    /// Disposes the session with `id`; a no-op when it is not open. Never fails.
    ///
    /// Closing is not cancellable (`opts` is accepted for uniformity): a half-closed session
    /// would leak watchers and processes.
    pub async fn close(&self, id: &RepoId, opts: &CallOptions) {
        if opts.cancel.is_cancelled() {
            tracing::debug!(component = "RepositoryRegistry", id = %id, "close ignores cancellation");
        }
        if let Some(session) = self.get(id) {
            session.dispose().await;
        }
    }

    /// Summaries of the open sessions, in opening order.
    pub fn list(&self) -> Vec<RepoSummary> {
        let sessions: Vec<Arc<RepositorySession>> = lock(&self.inner.state)
            .sessions
            .iter()
            .map(|(_, s)| Arc::clone(s))
            .collect();
        sessions.iter().map(|s| summarise(s)).collect()
    }

    /// Closes every session; later `open` calls fail with `PreconditionFailed`. Idempotent.
    pub async fn dispose(&self) {
        let sessions: Vec<Arc<RepositorySession>> = {
            let mut state = lock(&self.inner.state);
            state.disposed = true;
            state.sessions.iter().map(|(_, s)| Arc::clone(s)).collect()
        };
        for session in sessions {
            session.dispose().await;
        }
    }
}

impl RegInner {
    fn is_disposed(&self) -> bool {
        lock(&self.state).disposed
    }

    async fn open(
        self: Arc<Self>,
        path: PathBuf,
        visibility: SessionVisibility,
        token: CancellationToken,
    ) -> Result<Arc<RepositorySession>> {
        loop {
            let info = self
                .deps
                .engine_factory
                .discover(&path, &with_cancel(&token))
                .await?;
            token.check()?;
            let git_dir_key = path_key(info.git_dir.as_str());
            if let Some(existing) = lock(&self.state).by_git_dir.get(&git_dir_key) {
                return Ok(Arc::clone(existing));
            }
            let me = Arc::clone(&self);
            let creator = token.clone();
            // Joiners never cancel the creation: it runs with the token of the open that
            // started it, as in TS.
            let outcome = self
                .creating
                .run(git_dir_key, &CallOptions::default(), move |_| {
                    me.create(info, visibility, creator)
                })
                .await;
            // Another open of the same worktree was cancelled by its own callers: try once more.
            if let Err(e) = &outcome
                && e.code() == ErrorCode::Cancelled
                && !token.is_cancelled()
                && !self.is_disposed()
            {
                continue;
            }
            return outcome;
        }
    }

    async fn create(
        self: Arc<Self>,
        info: RepositoryInfo,
        visibility: SessionVisibility,
        token: CancellationToken,
    ) -> Result<Arc<RepositorySession>> {
        let deps = &self.deps;
        let engine = deps
            .engine_factory
            .create(&info, &with_cancel(&token))
            .await?;
        if self.is_disposed() || token.is_cancelled() {
            engine.dispose().await;
            return Err(if self.is_disposed() {
                disposed_error()
            } else {
                token.reason().unwrap_or_else(AppError::cancelled)
            });
        }
        let id = self.session_id(&info);
        let generations = Arc::new(GenerationClock::new());
        let caches = Arc::new(SessionCaches::new(
            Arc::clone(&generations),
            &deps.governor.budget_for(id.as_str()),
            SessionCachesOptions::default(),
        ));
        let lock_handle = Arc::new(RepoLock::new(RepoLockDeps {
            clock: Arc::clone(&deps.clock),
            metrics: Arc::clone(&deps.metrics),
        }));
        let git_dir_key = path_key(info.git_dir.as_str());
        let core = SessionCore::new(SessionCoreInit {
            id: id.clone(),
            info,
            engine,
            lock: lock_handle,
            caches,
            generations,
            visibility,
        });
        let refresh = RefreshScheduler::new(
            core.clone(),
            RefreshSchedulerDeps {
                clock: Arc::clone(&deps.clock),
                fs: Arc::clone(&deps.fs),
                tasks: self.tasks.clone(),
            },
            &deps.refresh,
        );
        let releases: Arc<Mutex<Vec<Release>>> = Arc::default();
        let hook = {
            let weak: Weak<Self> = Arc::downgrade(&self);
            let releases = Arc::clone(&releases);
            let serial = core.serial();
            let id = id.clone();
            let git_dir_key = git_dir_key.clone();
            Box::new(move || -> BoxFuture<'static, Result<()>> {
                Box::pin(async move {
                    let drained: Vec<Release> = std::mem::take(
                        &mut *releases.lock().unwrap_or_else(PoisonError::into_inner),
                    );
                    for r in drained.into_iter().rev() {
                        r.release();
                    }
                    if let Some(me) = weak.upgrade() {
                        {
                            let mut state = lock(&me.state);
                            state.sessions.retain(|(_, s)| s.serial() != serial);
                            if state
                                .by_git_dir
                                .get(&git_dir_key)
                                .is_some_and(|s| s.serial() == serial)
                            {
                                state.by_git_dir.remove(&git_dir_key);
                            }
                        }
                        me.events.emit(&RegistryEvent::Closed { id });
                        me.deps.metrics.counter("session.closed", &[]).inc();
                    }
                    Ok(())
                })
            })
        };
        let session = Arc::new(RepositorySession::new(core, refresh, hook));
        // Registered now so that dispose() (of the registry or of the session) finds it; get()
        // and list() may therefore see the session before its watcher is attached.
        {
            let mut state = lock(&self.state);
            state.sessions.push((id.clone(), Arc::clone(&session)));
            state.by_git_dir.insert(git_dir_key, Arc::clone(&session));
        }
        let governed: Arc<dyn GovernedSession> = Arc::clone(&session) as Arc<dyn GovernedSession>;
        let registration = deps.governor.register(&governed);
        lock_releases(&releases).push(registration);
        session.refresh.start().await?;
        let watch = if session.disposed() {
            None
        } else {
            let watched: Arc<dyn WatchedSession> = Arc::clone(&session) as Arc<dyn WatchedSession>;
            Some(self.hub.attach(watched, &with_cancel(&token)).await)
        };
        match watch {
            Some(Ok(release)) => {
                // Disposed while the watch was starting: the hook already drained `releases`.
                if session.disposed() {
                    release.release();
                } else {
                    lock_releases(&releases).push(release);
                }
            }
            Some(Err(e)) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                session.dispose().await;
                return Err(e);
            }
            Some(Err(e)) => {
                tracing::warn!(
                    component = "RepositoryRegistry",
                    repo_id = %id,
                    code = e.code().as_str(),
                    "repository watcher unavailable; refresh on demand only"
                );
                session.set_watching(false);
                session.refresh.set_watched(DEGRADED_WATCH, false);
                session.events.emit(&RepoEvent::Degraded {
                    reason: DEGRADED_WATCH.to_owned(),
                });
            }
            None => {}
        }
        if session.disposed() || self.is_disposed() || token.is_cancelled() {
            session.dispose().await;
            if self.is_disposed() {
                return Err(disposed_error());
            }
            return Err(match token.reason() {
                Some(reason) => reason,
                None => closed_while_opening_error(),
            });
        }
        self.deps.metrics.counter("session.opened", &[]).inc();
        self.events.emit(&RegistryEvent::Opened {
            summary: summarise(&session),
        });
        Ok(session)
    }

    /// `info.id`, or `info.id~<worktree name>` when another worktree already uses it.
    fn session_id(&self, info: &RepositoryInfo) -> RepoId {
        let state = lock(&self.state);
        let taken = |id: &str| state.sessions.iter().any(|(i, _)| i.as_str() == id);
        if !taken(info.id.as_str()) {
            return info.id.clone();
        }
        let name = sanitise(&last_segment(info.git_dir.as_str()));
        let name = if name.is_empty() {
            "worktree".to_owned()
        } else {
            name
        };
        let mut n: u64 = 1;
        loop {
            let candidate = if n == 1 {
                format!("{}~{name}", info.id)
            } else {
                format!("{}~{name}~{n}", info.id)
            };
            if let Ok(id) = RepoId::parse(&candidate)
                && !taken(id.as_str())
            {
                return id;
            }
            n += 1;
        }
    }
}

fn lock_releases(m: &Mutex<Vec<Release>>) -> MutexGuard<'_, Vec<Release>> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Replaces runs of white space and control characters (`/[\s\p{Cc}]+/gu`) with `_`.
fn sanitise(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut in_run = false;
    for c in name.chars() {
        if c.is_whitespace() || c.is_control() || c == '\u{feff}' {
            if !in_run {
                out.push('_');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

fn summarise(s: &RepositorySession) -> RepoSummary {
    let info = &s.info;
    RepoSummary {
        id: s.id.clone(),
        path: info
            .worktree
            .as_ref()
            .unwrap_or(&info.git_dir)
            .as_str()
            .to_owned(),
        git_dir: info.git_dir.as_str().to_owned(),
        common_dir: info.common_dir.as_str().to_owned(),
        worktree_group: info.common_dir.as_str().to_owned(),
        is_bare: info.is_bare,
        is_linked_worktree: path_key(info.git_dir.as_str()) != path_key(info.common_dir.as_str()),
        visibility: s.visibility(),
        watching: s.watching(),
    }
}

fn last_segment(path: &str) -> String {
    let text = normalise_path(path).text;
    text.rsplit('/').next().unwrap_or_default().to_owned()
}

#[cfg(test)]
#[path = "repository_registry_tests.rs"]
mod tests;
