//! One git-dir watcher per common dir, fanned out to every session of that repository
//! (architecture.md §9.5); one worktree watcher per session. Port of `session/watcher-hub.ts`.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Poll, Waker};

use futures_lite::future::poll_fn;
use gitaverse_domain::{ChangeArea, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{AppError, CallOptions, EventBus, Release, Result};
use gitaverse_ports::{FileWatcherPort, WatchBatch, WatchWorktreeOptions};

use crate::path_classifier::PathClassifier;
use crate::paths::path_key;
use crate::refresh_scheduler::RefreshChange;
use crate::session_types::{RepoEvent, SessionVisibility};
use crate::tasks::BackgroundTasks;

/// What the hub needs from a session (TS `Pick<RepositorySession, 'id' | 'info' | 'refresh' |
/// 'events' | 'visibility' | 'logger'>`; `refresh.notify` is [`notify`](Self::notify)).
pub trait WatchedSession: Send + Sync {
    /// The session id.
    fn id(&self) -> &RepoId;
    /// The repository.
    fn info(&self) -> &RepositoryInfo;
    /// The current visibility.
    fn visibility(&self) -> SessionVisibility;
    /// The session's events (`repo.visibilityChanged` is observed, `repo.degraded` emitted).
    fn events(&self) -> &EventBus<RepoEvent>;
    /// Delivers changes to the session's refresh scheduler.
    fn notify(&self, changes: &[RefreshChange]);
}

/// Counters of a [`WatcherHub`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WatcherHubStats {
    /// Active git-dir watches (one per common dir).
    pub git_dir_watches: usize,
    /// Active worktree watches.
    pub worktree_watches: usize,
    /// Attached sessions.
    pub sessions: usize,
}

/// Areas assumed changed when the git-dir watcher reports lost events.
const GIT_DIR_OVERFLOW: [ChangeArea; 6] = [
    ChangeArea::Refs,
    ChangeArea::Head,
    ChangeArea::Index,
    ChangeArea::Stash,
    ChangeArea::Config,
    ChangeArea::OpState,
];

#[derive(Default)]
struct SubState {
    worktree: Option<Release>,
    /// Bumped on every (re)start or stop so a late watch result can be discarded.
    worktree_epoch: u64,
    visibility: Option<Release>,
    released: bool,
}

struct Subscriber {
    session: Arc<dyn WatchedSession>,
    classifier: PathClassifier,
    state: Mutex<SubState>,
}

enum Ready {
    Starting(Vec<Waker>),
    Done(std::result::Result<(), AppError>),
}

struct GitDirEntry {
    subscribers: Mutex<Vec<Arc<Subscriber>>>,
    /// The shared watch, once started.
    watch: Mutex<Option<Release>>,
    /// Settles when the shared watch started (or failed).
    ready: Mutex<Ready>,
}

#[derive(Default)]
struct HubState {
    entries: HashMap<String, Arc<GitDirEntry>>,
    worktree_watches: usize,
}

struct HubInner {
    watcher: Arc<dyn FileWatcherPort>,
    tasks: BackgroundTasks,
    state: Mutex<HubState>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shares one `watch_git_dir(common_dir, common_dir)` among all sessions whose `common_dir` is
/// the same (the main worktree and its linked worktrees): every batch is classified per session
/// with that session's [`PathClassifier`] and delivered to its [`WatchedSession::notify`]. Each
/// session with a worktree also gets its own worktree watch, stopped while its visibility is
/// `Background` (git-dir-only watching) and restarted when it comes back.
///
/// The shared watch starts on the [`BackgroundTasks`] given to [`new`](Self::new) (it outlives
/// any one caller); [`attach`](Self::attach) drives them while it waits, and worktree watches
/// restarted by a visibility change run there too (the host drives them).
pub struct WatcherHub {
    inner: Arc<HubInner>,
}

impl fmt::Debug for WatcherHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WatcherHub")
            .field("stats", &self.stats())
            .finish()
    }
}

impl WatcherHub {
    /// A hub over `watcher`; background work goes to `tasks`.
    pub fn new(watcher: Arc<dyn FileWatcherPort>, tasks: BackgroundTasks) -> Self {
        Self {
            inner: Arc::new(HubInner {
                watcher,
                tasks,
                state: Mutex::default(),
            }),
        }
    }

    /// Counters now.
    pub fn stats(&self) -> WatcherHubStats {
        let state = lock(&self.inner.state);
        let mut stats = WatcherHubStats {
            worktree_watches: state.worktree_watches,
            ..WatcherHubStats::default()
        };
        for entry in state.entries.values() {
            stats.sessions += lock(&entry.subscribers).len();
            if lock(&entry.watch).is_some() {
                stats.git_dir_watches += 1;
            }
        }
        stats
    }

    /// Starts delivering changes to `session`. The git-dir watch of its common dir is started on
    /// the first attach and shared afterwards; a failing worktree watch only degrades the session
    /// (`repo.degraded`, reason `worktreeWatchUnavailable`).
    ///
    /// Returns a [`Release`] that detaches the session (the shared watch stops with the last
    /// one).
    ///
    /// # Errors
    ///
    /// `Cancelled` when `opts.cancel` is cancelled before the attach or while the shared watch
    /// starts; the error of `FileWatcherPort::watch_git_dir` (`NotFound`, `Io`) when the git-dir
    /// watch cannot start.
    pub async fn attach(
        &self,
        session: Arc<dyn WatchedSession>,
        opts: &CallOptions,
    ) -> Result<Release> {
        opts.cancel.check()?;
        let inner = &self.inner;
        let key = path_key(session.info().common_dir.as_str());
        let sub = Arc::new(Subscriber {
            classifier: PathClassifier::new(session.info()),
            session: Arc::clone(&session),
            state: Mutex::default(),
        });
        let entry = {
            let mut state = lock(&inner.state);
            let entry = if let Some(entry) = state.entries.get(&key) {
                Arc::clone(entry)
            } else {
                let entry = Arc::new(GitDirEntry {
                    subscribers: Mutex::default(),
                    watch: Mutex::default(),
                    ready: Mutex::new(Ready::Starting(Vec::new())),
                });
                state.entries.insert(key.clone(), Arc::clone(&entry));
                inner.start_git_dir(&key, &entry, session.info().common_dir.as_str());
                entry
            };
            // Subscribe before the watch is ready so no batch is missed in between.
            lock(&entry.subscribers).push(Arc::clone(&sub));
            entry
        };
        let started = inner.tasks.drive_until(wait_ready(&entry)).await;
        if let Err(e) = started {
            lock(&entry.subscribers).retain(|s| !Arc::ptr_eq(s, &sub));
            return Err(e);
        }
        if let Err(e) = opts.cancel.check() {
            inner.detach(&key, &entry, &sub);
            return Err(e);
        }
        let weak_inner = Arc::downgrade(inner);
        let weak_sub = Arc::downgrade(&sub);
        let visibility = session.events().on(move |e| {
            let RepoEvent::VisibilityChanged { visibility } = e else {
                return;
            };
            let (Some(inner), Some(sub)) = (weak_inner.upgrade(), weak_sub.upgrade()) else {
                return;
            };
            if *visibility == SessionVisibility::Background {
                inner.stop_worktree(&sub);
            } else if let Some((epoch, root)) = HubInner::begin_worktree(&sub) {
                let task_inner = Arc::clone(&inner);
                inner.tasks.spawn(async move {
                    task_inner.finish_worktree(&sub, epoch, root).await;
                });
            }
        });
        lock(&sub.state).visibility = Some(visibility);
        if session.visibility() != SessionVisibility::Background {
            inner.start_worktree(&sub).await;
        }
        let weak_inner = Arc::downgrade(inner);
        Ok(Release::new(move || {
            if let Some(inner) = weak_inner.upgrade() {
                inner.detach(&key, &entry, &sub);
            }
        }))
    }
}

/// Resolves with the outcome of the shared watch start.
fn wait_ready(entry: &GitDirEntry) -> impl Future<Output = Result<()>> + '_ {
    poll_fn(move |cx| match &mut *lock(&entry.ready) {
        Ready::Done(r) => Poll::Ready(r.clone()),
        Ready::Starting(wakers) => {
            wakers.push(cx.waker().clone());
            Poll::Pending
        }
    })
}

impl HubInner {
    fn start_git_dir(self: &Arc<Self>, key: &str, entry: &Arc<GitDirEntry>, common_dir: &str) {
        let me = Arc::clone(self);
        let entry = Arc::clone(entry);
        let key = key.to_owned();
        let common_dir = common_dir.to_owned();
        self.tasks.spawn(async move {
            let weak_entry: Weak<GitDirEntry> = Arc::downgrade(&entry);
            let callback = Box::new(move |batch: WatchBatch| {
                if let Some(entry) = weak_entry.upgrade() {
                    dispatch_git_dir(&entry, &batch);
                }
            });
            let dir = Path::new(&common_dir);
            // The shared watch outlives any one caller, so it does not take the caller's token.
            let result = me
                .watcher
                .watch_git_dir(dir, dir, callback, &CallOptions::default())
                .await;
            let outcome = match result {
                Err(e) => {
                    {
                        let mut state = lock(&me.state);
                        if state
                            .entries
                            .get(&key)
                            .is_some_and(|current| Arc::ptr_eq(current, &entry))
                        {
                            state.entries.remove(&key);
                        }
                    }
                    tracing::warn!(
                        component = "WatcherHub",
                        common_dir = %common_dir,
                        code = e.code().as_str(),
                        "git dir watch failed"
                    );
                    Err(e)
                }
                Ok(release) => {
                    let orphan = {
                        let mut state = lock(&me.state);
                        let current = state
                            .entries
                            .get(&key)
                            .is_some_and(|current| Arc::ptr_eq(current, &entry));
                        if !current || lock(&entry.subscribers).is_empty() {
                            // Every subscriber left while the watch was starting.
                            if current {
                                state.entries.remove(&key);
                            }
                            Some(release)
                        } else {
                            *lock(&entry.watch) = Some(release);
                            None
                        }
                    };
                    drop(orphan);
                    Ok(())
                }
            };
            let wakers = match std::mem::replace(&mut *lock(&entry.ready), Ready::Done(outcome)) {
                Ready::Starting(wakers) => wakers,
                Ready::Done(_) => Vec::new(),
            };
            for waker in wakers {
                waker.wake();
            }
        });
    }

    fn detach(&self, key: &str, entry: &Arc<GitDirEntry>, sub: &Arc<Subscriber>) {
        let visibility = {
            let mut st = lock(&sub.state);
            if st.released {
                return;
            }
            st.released = true;
            st.visibility.take()
        };
        drop(visibility);
        self.stop_worktree(sub);
        let watch = {
            let mut subscribers = lock(&entry.subscribers);
            subscribers.retain(|s| !Arc::ptr_eq(s, sub));
            if !subscribers.is_empty() {
                return;
            }
            drop(subscribers);
            let mut state = lock(&self.state);
            if state
                .entries
                .get(key)
                .is_some_and(|current| Arc::ptr_eq(current, entry))
            {
                state.entries.remove(key);
            }
            lock(&entry.watch).take()
        };
        drop(watch);
    }

    async fn start_worktree(&self, sub: &Arc<Subscriber>) {
        if let Some((epoch, root)) = Self::begin_worktree(sub) {
            self.finish_worktree(sub, epoch, root).await;
        }
    }

    /// The synchronous half of a worktree watch start (TS runs it before the first `await`):
    /// claims a new epoch, so a stop or restart before the watch is up discards it.
    fn begin_worktree(sub: &Subscriber) -> Option<(u64, RepoPath)> {
        let root = sub.session.info().worktree.clone()?;
        let mut st = lock(&sub.state);
        if st.released || st.worktree.is_some() {
            return None;
        }
        st.worktree_epoch += 1;
        Some((st.worktree_epoch, root))
    }

    async fn finish_worktree(&self, sub: &Arc<Subscriber>, epoch: u64, root: RepoPath) {
        let weak_sub = Arc::downgrade(sub);
        let callback = Box::new(move |batch: WatchBatch| {
            if let Some(sub) = weak_sub.upgrade() {
                dispatch_worktree(&sub, &batch);
            }
        });
        let result = self
            .watcher
            .watch_worktree(
                Path::new(root.as_str()),
                &WatchWorktreeOptions { ignore: Vec::new() },
                callback,
                &CallOptions::default(),
            )
            .await;
        match result {
            Err(e) => {
                tracing::warn!(
                    component = "WatcherHub",
                    root = %root,
                    code = e.code().as_str(),
                    "worktree watch failed"
                );
                sub.session.events().emit(&RepoEvent::Degraded {
                    reason: "worktreeWatchUnavailable".to_owned(),
                });
            }
            Ok(release) => {
                let stale = {
                    let mut st = lock(&sub.state);
                    if st.released || st.worktree_epoch != epoch || st.worktree.is_some() {
                        // Stopped (or restarted) while starting.
                        Some(release)
                    } else {
                        st.worktree = Some(release);
                        None
                    }
                };
                match stale {
                    Some(release) => drop(release),
                    None => lock(&self.state).worktree_watches += 1,
                }
            }
        }
    }

    fn stop_worktree(&self, sub: &Subscriber) {
        let release = {
            let mut st = lock(&sub.state);
            st.worktree_epoch += 1;
            st.worktree.take()
        };
        if let Some(release) = release {
            drop(release);
            let mut state = lock(&self.state);
            state.worktree_watches = state.worktree_watches.saturating_sub(1);
        }
    }
}

fn dispatch_git_dir(entry: &GitDirEntry, batch: &WatchBatch) {
    let subscribers: Vec<Arc<Subscriber>> = lock(&entry.subscribers).clone();
    for sub in subscribers {
        if lock(&sub.state).released {
            continue;
        }
        if batch.overflow {
            let changes: Vec<RefreshChange> = GIT_DIR_OVERFLOW
                .iter()
                .map(|a| RefreshChange::area(*a))
                .collect();
            deliver(&sub, &changes);
            continue;
        }
        deliver(&sub, &classify_all(&sub.classifier, batch));
    }
}

fn dispatch_worktree(sub: &Subscriber, batch: &WatchBatch) {
    if lock(&sub.state).released {
        return;
    }
    if batch.overflow {
        deliver(sub, &[RefreshChange::area(ChangeArea::Worktree)]);
        return;
    }
    deliver(sub, &classify_all(&sub.classifier, batch));
}

fn classify_all(classifier: &PathClassifier, batch: &WatchBatch) -> Vec<RefreshChange> {
    batch
        .paths
        .iter()
        .filter_map(|p| {
            let path = p.to_string_lossy();
            classifier
                .classify(&path)
                .map(|c| RefreshChange::classified(c, path.into_owned()))
        })
        .collect()
}

fn deliver(sub: &Subscriber, changes: &[RefreshChange]) {
    if !changes.is_empty() {
        sub.session.notify(changes);
    }
}

#[cfg(test)]
#[path = "watcher_hub_tests.rs"]
mod tests;
