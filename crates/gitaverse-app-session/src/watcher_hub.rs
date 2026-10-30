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
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, EventBus, Release, Result};
use gitaverse_ports::{FileWatcherPort, WatchBatch, WatchWorktreeOptions};

use crate::path_classifier::PathClassifier;
use crate::paths::path_key;
use crate::refresh_scheduler::{DEGRADED_WORKTREE_WATCH, RefreshChange};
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

    /// Records whether the watcher covers the session; `reason` names what does not run (see
    /// `RefreshScheduler::set_watched`). Defaults to nothing.
    fn set_watched(&self, _reason: &str, _watched: bool) {}

    /// The directories git ignores in the worktree (`StatusPort::ignored_directories`: relative,
    /// with a trailing `/`); the worktree watch skips them. Defaults to none.
    ///
    /// # Errors
    ///
    /// Whatever listing them fails with; the watch then skips nothing.
    fn ignored_directories(&self) -> BoxFuture<'_, Result<Vec<String>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }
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
    /// The ignored directories the active worktree watch skips.
    ignored: Vec<String>,
    /// Bumped on every (re)start or stop so a late watch result can be discarded.
    worktree_epoch: u64,
    /// An ignore check is running; `ignore_check_again`: another was asked for meanwhile and
    /// runs after it (one at a time, however many batches ask).
    ignore_check_running: bool,
    ignore_check_again: bool,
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
/// A worktree watch skips the directories git ignores ([`WatchedSession::ignored_directories`],
/// listed again on every start): a build output tree would otherwise cost one OS watch per
/// directory, and a refresh per write. A batch with a `.gitignore` or with directories that
/// appeared (`WatchBatch::created_dirs`) lists them again and restarts the watch when they
/// changed; `info/exclude` and `core.excludesFile` are read on the next listing.
///
/// The shared watch starts on the [`BackgroundTasks`] given to [`new`](Self::new) (it outlives
/// any one caller); [`attach`](Self::attach) drives them while it waits. Worktree watches start
/// there too (the host drives them), so an attach does not wait for a large worktree.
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
    /// the first attach and shared afterwards, and is up when this returns. The worktree watch
    /// starts in the background; once it is up, the session gets one worktree change for
    /// whatever changed while it was starting. A failing worktree watch only degrades the
    /// session (`repo.degraded`, reason `worktreeWatchUnavailable`, and
    /// [`WatchedSession::set_watched`]: the session's checks read status instead).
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
            } else {
                inner.spawn_worktree(&sub, false);
            }
        });
        lock(&sub.state).visibility = Some(visibility);
        if session.visibility() != SessionVisibility::Background {
            inner.spawn_worktree(&sub, true);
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

    /// Starts the worktree watch of `sub` in the background; `catch_up` delivers one worktree
    /// change once it is up (changes made while it was starting were not seen).
    fn spawn_worktree(self: &Arc<Self>, sub: &Arc<Subscriber>, catch_up: bool) {
        if let Some((epoch, root)) = Self::begin_worktree(sub) {
            let (me, sub) = (Arc::clone(self), Arc::clone(sub));
            self.tasks.spawn(async move {
                let ignored = list_ignored(&sub).await.unwrap_or_default();
                me.finish_worktree(&sub, epoch, root, ignored, catch_up)
                    .await;
            });
        }
    }

    /// Lists the ignored directories of `sub` again (a `.gitignore` changed, or directories
    /// appeared: a fresh `target/` or `node_modules/` is watched until then) and restarts its
    /// worktree watch when they differ from the ones it skips; when listing fails, the watch
    /// is kept. Checks run one at a time: asks while one runs fold into one more after it.
    fn spawn_ignore_check(self: &Arc<Self>, sub: &Arc<Subscriber>) {
        {
            let mut st = lock(&sub.state);
            if st.ignore_check_running {
                st.ignore_check_again = true;
                return;
            }
            st.ignore_check_running = true;
        }
        let (me, sub) = (Arc::clone(self), Arc::clone(sub));
        self.tasks.spawn(async move {
            loop {
                me.check_ignored(&sub).await;
                let mut st = lock(&sub.state);
                if st.released || !std::mem::take(&mut st.ignore_check_again) {
                    st.ignore_check_running = false;
                    return;
                }
            }
        });
    }

    async fn check_ignored(self: &Arc<Self>, sub: &Arc<Subscriber>) {
        let epoch = lock(&sub.state).worktree_epoch;
        let Some(ignored) = list_ignored(sub).await else {
            return;
        };
        {
            let st = lock(&sub.state);
            // Stopped or restarted meanwhile (a restart lists them itself), or unchanged.
            if st.released
                || st.worktree_epoch != epoch
                || st.worktree.is_none()
                || st.ignored == ignored
            {
                return;
            }
        }
        self.stop_worktree(sub);
        if let Some((epoch, root)) = Self::begin_worktree(sub) {
            self.finish_worktree(sub, epoch, root, ignored, true).await;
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

    async fn finish_worktree(
        self: &Arc<Self>,
        sub: &Arc<Subscriber>,
        epoch: u64,
        root: RepoPath,
        ignored: Vec<String>,
        catch_up: bool,
    ) {
        {
            let st = lock(&sub.state);
            if st.released || st.worktree_epoch != epoch {
                // Stopped (or restarted) while the ignored directories were listed.
                return;
            }
        }
        let (weak_inner, weak_sub) = (Arc::downgrade(self), Arc::downgrade(sub));
        let callback = Box::new(move |batch: WatchBatch| {
            if let Some(sub) = weak_sub.upgrade() {
                dispatch_worktree(&sub, &batch);
                if (touches_gitignore(&batch) || !batch.created_dirs.is_empty())
                    && let Some(inner) = weak_inner.upgrade()
                {
                    inner.spawn_ignore_check(&sub);
                }
            }
        });
        let watch = WatchWorktreeOptions {
            ignore: ignore_patterns(&ignored),
        };
        let result = self
            .watcher
            .watch_worktree(
                Path::new(root.as_str()),
                &watch,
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
                sub.session.set_watched(DEGRADED_WORKTREE_WATCH, false);
                sub.session.events().emit(&RepoEvent::Degraded {
                    reason: DEGRADED_WORKTREE_WATCH.to_owned(),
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
                        st.ignored = ignored;
                        None
                    }
                };
                if let Some(release) = stale {
                    drop(release);
                    return;
                }
                lock(&self.state).worktree_watches += 1;
                sub.session.set_watched(DEGRADED_WORKTREE_WATCH, true);
                if catch_up {
                    deliver(sub, &[RefreshChange::area(ChangeArea::Worktree)]);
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

/// The ignored directories of `sub`, sorted; `None` when listing them failed (a start then
/// watches the whole worktree).
async fn list_ignored(sub: &Subscriber) -> Option<Vec<String>> {
    match sub.session.ignored_directories().await {
        Ok(mut dirs) => {
            dirs.sort();
            Some(dirs)
        }
        Err(e) => {
            tracing::debug!(
                component = "WatcherHub",
                code = e.code().as_str(),
                "ignored directories unavailable; watching the whole worktree"
            );
            None
        }
    }
}

/// Ignore patterns for `dirs`. The watcher reads `*` and `?` as globs and has no escape, so a
/// directory whose name has one is watched rather than risk skipping a sibling.
fn ignore_patterns(dirs: &[String]) -> Vec<String> {
    dirs.iter()
        .filter(|d| !d.contains(['*', '?']))
        .cloned()
        .collect()
}

/// Whether `batch` reports a `.gitignore` (one that changed, appeared or went away).
fn touches_gitignore(batch: &WatchBatch) -> bool {
    batch
        .paths
        .iter()
        .any(|p| p.file_name().is_some_and(|n| n == ".gitignore"))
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
