//! Turns watcher notifications and lock events into generation bumps, cache invalidation and
//! `repo.changed` events (architecture.md §9.4). Port of `session/refresh-scheduler.ts`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use gitaverse_domain::{CHANGE_AREAS, ChangeArea, RefName, StatusCode, UntrackedMode};
use gitaverse_kernel::{
    CallOptions, CancellationToken, ErrorCode, Priority, Release, Result, TimerSource,
};
use gitaverse_ports::{ClockPort, FileSystemPort, StatusOptions};
use serde::{Deserialize, Serialize};

use crate::fingerprint::{
    Fingerprint, HeadTarget, WatchedFile, base_files, fingerprint_paths, index_path, is_known,
    read_head_target, remember, stash_log_path,
};
use crate::path_classifier::PathClassification;
use crate::paths::path_key;
use crate::repo_lock::RepoWriteOptions;
use crate::repository_session::SessionCore;
use crate::session_caches::{SessionCacheName, session_cache_areas};
use crate::session_types::{
    RefreshCause, RepoChanged, RepoEvent, RepoLockEvent, SessionVisibility,
};
use crate::tasks::BackgroundTasks;

/// Collaborators of [`RefreshScheduler`] (TS `RefreshSchedulerDeps`; the logger is the
/// `tracing` facade).
#[derive(Clone)]
pub struct RefreshSchedulerDeps {
    /// Debounce and idle timers, refresh durations.
    pub clock: Arc<dyn ClockPort>,
    /// Fingerprints and `HEAD`.
    pub fs: Arc<dyn FileSystemPort>,
    /// Where refreshes started by timers and events, status reloads and the idle
    /// `update-index --refresh` run (Rust addition: the host drives it, see
    /// [`RefreshScheduler::run`]).
    pub tasks: BackgroundTasks,
}

impl fmt::Debug for RefreshSchedulerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RefreshSchedulerDeps")
            .field("tasks", &self.tasks)
            .finish_non_exhaustive()
    }
}

/// Tuning of [`RefreshScheduler`]. `Default` is the registry's: 150 ms to 2 s, everything else
/// at its default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshSchedulerOptions {
    /// Lower bound of the adaptive debounce (architecture: 150 ms).
    pub min_wait: Duration,
    /// Upper bound of the adaptive debounce, and the longest a pending change waits (2 s).
    pub max_wait: Duration,
    /// Untracked entries above which status degrades to `untracked: no` and `repo.degraded` is
    /// emitted (default 20 000).
    pub untracked_threshold: Option<usize>,
    /// Untracked mode used until degraded (default `All`).
    pub untracked_mode: Option<UntrackedMode>,
    /// Quiet time after which `git update-index --refresh` runs once (default 30 s; zero
    /// disables). Needs `engine.ref_update`.
    pub idle_refresh_index: Option<Duration>,
    /// Reload status into the cache after a status-relevant change (default true).
    pub prefetch_status: Option<bool>,
    /// How long status stays degraded to `untracked: no` before a status reload counts the
    /// untracked files again (default 5 min).
    pub untracked_retry: Option<Duration>,
}

impl Default for RefreshSchedulerOptions {
    fn default() -> Self {
        Self {
            min_wait: Duration::from_millis(150),
            max_wait: Duration::from_millis(2000),
            untracked_threshold: None,
            untracked_mode: None,
            idle_refresh_index: None,
            prefetch_status: None,
            untracked_retry: None,
        }
    }
}

/// Counters and state of a [`RefreshScheduler`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshStats {
    /// `repo.changed` events emitted.
    pub refreshes: u64,
    /// Duration of the last refresh including its status reload (TS `lastRefreshMs`).
    pub last_refresh: Duration,
    /// The current debounce: clamp(2 × `last_refresh`, `min_wait`, `max_wait`) (TS
    /// `nextWaitMs`).
    pub next_wait: Duration,
    /// Refreshes skipped (fully or partly) because their files' state was already known.
    pub deduped_echoes: u64,
    /// Notifications buffered because a write was in progress.
    pub buffered_during_write: u64,
    /// Background reads that failed (`refresh.failed`).
    pub failures: u64,
    /// Areas waiting for the debounce.
    pub pending: Vec<ChangeArea>,
    /// Areas held back while the session is not visible.
    pub paused: Vec<ChangeArea>,
    /// A write is in progress.
    pub writing: bool,
    /// The untracked mode status reads use.
    pub untracked_mode: UntrackedMode,
}

/// `repo.degraded` reason: untracked files above the threshold; status reads `untracked: no`.
pub const DEGRADED_UNTRACKED: &str = "untrackedFilesOverThreshold";
/// `repo.degraded` reason: the worktree watch could not start.
pub const DEGRADED_WORKTREE_WATCH: &str = "worktreeWatchUnavailable";
/// `repo.degraded` reason: the git-dir watch could not start (nothing is watched).
pub const DEGRADED_WATCH: &str = "watchUnavailable";

/// One change reported to [`RefreshScheduler::notify`]. `path` (the native path the watcher
/// reported) makes the change eligible for echo detection; changes without one (overflow,
/// resumed areas) always refresh.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshChange {
    /// The changed area.
    pub area: ChangeArea,
    /// The loose ref that changed (TS `ref`).
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<RefName>,
    /// The native path the watcher reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl RefreshChange {
    /// A change of `area` without ref or path.
    pub const fn area(area: ChangeArea) -> Self {
        Self {
            area,
            ref_name: None,
            path: None,
        }
    }

    /// `classification` reported for `path`.
    pub fn classified(classification: PathClassification, path: impl Into<String>) -> Self {
        Self {
            area: classification.area,
            ref_name: classification.ref_name,
            path: Some(path.into()),
        }
    }

    /// This change with `path`.
    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// This change naming `ref_name`.
    #[must_use]
    pub fn with_ref(mut self, ref_name: RefName) -> Self {
        self.ref_name = Some(ref_name);
        self
    }
}

/// Changed paths kept per pending area for echo detection. A wider change (a fetch creating
/// thousands of refs) is never the echo of our own write, so it is refreshed without
/// fingerprinting every file.
pub const MAX_ECHO_PATHS_PER_AREA: usize = 256;

/// A pending area: last sequence number and the paths that changed (`None`: not dedupable).
#[derive(Debug, Clone)]
struct PendingArea {
    seq: u64,
    paths: Option<BTreeSet<String>>,
}

type AreaMap = BTreeMap<ChangeArea, PendingArea>;

struct Job {
    id: u64,
    forced: Vec<ChangeArea>,
    checked: AreaMap,
    cause: RefreshCause,
}

struct State {
    started: bool,
    stop: CancellationToken,
    subscriptions: Vec<Release>,
    seq: u64,
    pending: AreaMap,
    first_pending_at: Option<Duration>,
    timer: Option<Release>,
    writing: u32,
    buffered: AreaMap,
    /// Sequence number at which a forced refresh of an area started during the current write.
    forced_during_write: BTreeMap<ChangeArea, u64>,
    paused: BTreeSet<ChangeArea>,
    head_target: HeadTarget,
    remembered: Fingerprint,
    prefetch: Option<CancellationToken>,
    idle_timer: Option<Release>,
    idle_write: bool,
    untracked_mode: UntrackedMode,
    /// When status was last found above the untracked threshold (degraded since then).
    untracked_degraded_at: Option<Duration>,
    /// Why the watcher does not cover the session ([`DEGRADED_WATCH`],
    /// [`DEGRADED_WORKTREE_WATCH`]); [`RefreshScheduler::check`] reads status while not empty.
    unwatched: BTreeSet<String>,
    refreshes: u64,
    last_refresh: Duration,
    deduped: u64,
    buffered_count: u64,
    failures: u64,
}

impl State {
    fn degraded(&self) -> Vec<String> {
        let mut out: Vec<String> = self.unwatched.iter().cloned().collect();
        if self.untracked_degraded_at.is_some() {
            out.push(DEGRADED_UNTRACKED.to_owned());
        }
        out.sort();
        out
    }
}

struct Inner {
    session: SessionCore,
    clock: Arc<dyn ClockPort>,
    fs: Arc<dyn FileSystemPort>,
    tasks: BackgroundTasks,
    min: Duration,
    max: Duration,
    untracked_threshold: usize,
    idle: Duration,
    prefetch_status: bool,
    /// The untracked mode configured (status reads go back to it when no longer degraded).
    untracked_mode: UntrackedMode,
    untracked_retry: Duration,
    state: Mutex<State>,
    jobs: Mutex<VecDeque<Job>>,
    /// Refreshes run one at a time, in order (TS `#chain`).
    chain: async_lock::Mutex<()>,
    next_job: AtomicU64,
}

/// Debounced, write-aware refresh of one session.
///
/// - [`notify`](Self::notify) collects changes and refreshes on the trailing edge after
///   clamp(2 × last refresh, `min_wait`, `max_wait`), never later than `max_wait` after the
///   first pending change.
/// - Between the lock's `WriteStart` and `WriteEnd`, notifications are buffered and coalesced,
///   never dropped. On `WriteEnd`, the write's `touches` plus the buffered areas are refreshed at
///   once, except areas a [`force_refresh`](Self::force_refresh) already covered during the
///   write.
/// - A git-dir change whose files are in a state already refreshed (the fingerprint taken when
///   their area was last refreshed, or by [`record_fingerprint`](Self::record_fingerprint)) is
///   an echo and refreshes nothing. Working-tree changes are always refreshed.
/// - While the session is not visible, working-tree changes are held back and refreshed when it
///   becomes visible again.
/// - After a status-relevant refresh, status is reloaded into `caches.status` (compare-and-set)
///   through `lock.worktree_read`; above `untracked_threshold` untracked entries the untracked
///   mode degrades to `No` with `repo.degraded`. Failures emit `refresh.failed`.
///   After `untracked_retry`, a status reload counts them again and leaves the degraded mode
///   when they went below it.
/// - After `idle_refresh_index` without refreshes, `update-index --refresh` runs once under the
///   write lock (stat data only; its echo is recognised by fingerprint).
/// - [`check`](Self::check) is the safety net for lost watcher events (the window gains focus,
///   the UI's slow poll): it re-fingerprints HEAD, the index and the refs files and reports
///   what differs through [`notify`](Self::notify), so echoes are still dropped; while the
///   watcher does not cover the worktree ([`set_watched`](Self::set_watched)), it also reads
///   status and reports a worktree change when status differs from the cached one.
///
/// Work started by a timer or an event (debounced refreshes, the refresh after `WriteEnd`,
/// status reloads, the idle write) runs on the [`BackgroundTasks`] of the deps, which the host
/// drives ([`run`](Self::run)). [`force_refresh`](Self::force_refresh) runs its refresh (and
/// any queued before it) itself. Cloning shares the scheduler.
#[derive(Clone)]
pub struct RefreshScheduler {
    inner: Arc<Inner>,
}

impl fmt::Debug for RefreshScheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RefreshScheduler")
            .field("session", &self.inner.session.id)
            .field("stats", &self.stats())
            .finish()
    }
}

fn ordered(areas: impl IntoIterator<Item = ChangeArea>) -> Vec<ChangeArea> {
    let set: BTreeSet<ChangeArea> = areas.into_iter().collect();
    CHANGE_AREAS
        .iter()
        .copied()
        .filter(|a| set.contains(a))
        .collect()
}

fn call(cancel: &CancellationToken, priority: Option<Priority>) -> CallOptions {
    CallOptions {
        cancel: cancel.clone(),
        priority,
        ..CallOptions::default()
    }
}

impl RefreshScheduler {
    /// A stopped scheduler of `session`.
    pub fn new(
        session: SessionCore,
        deps: RefreshSchedulerDeps,
        opts: &RefreshSchedulerOptions,
    ) -> Self {
        let min = opts.min_wait;
        let max = opts.max_wait.max(min);
        let untracked_mode = opts.untracked_mode.unwrap_or(UntrackedMode::All);
        Self {
            inner: Arc::new(Inner {
                session,
                clock: deps.clock,
                fs: deps.fs,
                tasks: deps.tasks,
                min,
                max,
                untracked_threshold: opts.untracked_threshold.unwrap_or(20_000),
                idle: opts.idle_refresh_index.unwrap_or(Duration::from_secs(30)),
                prefetch_status: opts.prefetch_status.unwrap_or(true),
                untracked_mode,
                untracked_retry: opts.untracked_retry.unwrap_or(Duration::from_mins(5)),
                state: Mutex::new(State {
                    started: false,
                    stop: CancellationToken::new(),
                    subscriptions: Vec::new(),
                    seq: 0,
                    pending: AreaMap::new(),
                    first_pending_at: None,
                    timer: None,
                    writing: 0,
                    buffered: AreaMap::new(),
                    forced_during_write: BTreeMap::new(),
                    paused: BTreeSet::new(),
                    head_target: HeadTarget::Unknown,
                    remembered: Fingerprint::new(),
                    prefetch: None,
                    idle_timer: None,
                    idle_write: false,
                    untracked_mode,
                    untracked_degraded_at: None,
                    unwatched: BTreeSet::new(),
                    refreshes: 0,
                    last_refresh: Duration::ZERO,
                    deduped: 0,
                    buffered_count: 0,
                    failures: 0,
                }),
                jobs: Mutex::new(VecDeque::new()),
                chain: async_lock::Mutex::new(()),
                next_job: AtomicU64::new(0),
            }),
        }
    }

    /// Untracked-files mode status reads should use (the cached status was read with it).
    pub fn untracked_mode(&self) -> UntrackedMode {
        self.inner.state().untracked_mode
    }

    /// Why the session does less than usual now (`repo.degraded` reasons, sorted): the watcher
    /// does not cover it, or status reads skip untracked files.
    pub fn degraded(&self) -> Vec<String> {
        self.inner.state().degraded()
    }

    /// Records whether the watcher covers the session; `reason` ([`DEGRADED_WATCH`],
    /// [`DEGRADED_WORKTREE_WATCH`]) says what does not run while it does not.
    pub fn set_watched(&self, reason: &str, watched: bool) {
        let mut st = self.inner.state();
        if watched {
            st.unwatched.remove(reason);
        } else {
            st.unwatched.insert(reason.to_owned());
        }
    }

    /// Looks for changes the watcher may have missed (window focus, a slow poll): HEAD, the
    /// index, packed-refs, the reftable list and the branch HEAD points at are fingerprinted
    /// again, and a file whose state differs from the one last refreshed is reported to
    /// [`notify`](Self::notify) (debounced and echo-checked like a watcher change). While the
    /// watcher does not cover the worktree, status is read too and a worktree change is reported
    /// when it differs from the cached status. Nothing runs git when nothing changed and the
    /// worktree is watched. Resolves to [`degraded`](Self::degraded).
    pub fn check(&self) -> impl Future<Output = Vec<String>> + Send + 'static {
        let inner = Arc::clone(&self.inner);
        async move {
            inner.check().await;
            inner.state().degraded()
        }
    }

    /// Counters and state now.
    pub fn stats(&self) -> RefreshStats {
        let st = self.inner.state();
        RefreshStats {
            refreshes: st.refreshes,
            last_refresh: st.last_refresh,
            next_wait: self.inner.wait(&st),
            deduped_echoes: st.deduped,
            buffered_during_write: st.buffered_count,
            failures: st.failures,
            pending: ordered(st.pending.keys().copied()),
            paused: ordered(st.paused.iter().copied()),
            writing: st.writing > 0,
            untracked_mode: st.untracked_mode,
        }
    }

    /// Drives the background work of this scheduler (and of everything else sharing its
    /// [`BackgroundTasks`]) until `cancel` is cancelled; what a host spawns.
    pub async fn run(&self, cancel: CancellationToken) {
        self.inner.tasks.run(cancel).await;
    }

    /// Subscribes to the lock and visibility, reads where HEAD points and records the initial
    /// fingerprint. Idempotent; a stopped scheduler can be started again.
    ///
    /// # Errors
    ///
    /// None today (TS returns `ok` always); the `Result` keeps the TS signature.
    pub async fn start(&self) -> Result<()> {
        let inner = &self.inner;
        let stop = {
            let mut st = inner.state();
            if st.started {
                return Ok(());
            }
            st.started = true;
            st.stop = CancellationToken::new();
            st.stop.clone()
        };
        let weak = Arc::downgrade(inner);
        let lock_events = inner.session.lock.events.on(move |e| {
            let Some(me) = weak.upgrade() else { return };
            match e {
                RepoLockEvent::WriteStart { .. } => me.on_write_start(),
                RepoLockEvent::WriteEnd { touches } => me.on_write_end(touches),
            }
        });
        let weak = Arc::downgrade(inner);
        let visibility = inner.session.events.on(move |e| {
            if let RepoEvent::VisibilityChanged {
                visibility: SessionVisibility::Visible,
            } = e
                && let Some(me) = weak.upgrade()
            {
                me.resume();
            }
        });
        inner.state().subscriptions = vec![lock_events, visibility];
        let head = read_head_target(&*inner.fs, &inner.session.info, &call(&stop, None)).await;
        inner.state().head_target = head;
        inner.record_fingerprint().await;
        inner.arm_idle();
        Ok(())
    }

    /// Stops timers, subscriptions and any status reload; pending changes are dropped.
    pub fn stop(&self) {
        self.inner.stop();
    }

    /// Reports changed areas (from the watcher hub). Buffered during writes, debounced otherwise.
    /// Ignored while stopped.
    pub fn notify(&self, changes: &[RefreshChange]) {
        self.inner.notify(changes);
    }

    /// Refreshes `areas` now, without debounce or echo check, together with any pending areas.
    /// The returned future resolves when generations were bumped and `repo.changed` emitted (the
    /// status reload continues in the background); it runs that refresh itself, after the ones
    /// queued before it. The request is taken when this is called, not when it is first
    /// polled. Safe to await inside `lock.write`. Dropping the future before it finished (fire
    /// and forget, TS `void forceRefresh(...)`) hands the refresh to a background task, so the
    /// forced areas and the pending changes it took are never left waiting.
    pub fn force_refresh(
        &self,
        areas: &[ChangeArea],
        cause: RefreshCause,
    ) -> impl Future<Output = ()> + Send + 'static {
        let mut forced = ForcedJob {
            inner: Arc::clone(&self.inner),
            job: self.inner.request_forced(areas, cause),
        };
        async move {
            if let Some(id) = forced.job {
                forced.inner.drain(Some(id)).await;
            }
            forced.finish();
        }
    }

    /// Remembers the current state of HEAD, the index, packed-refs, the reftable list and the
    /// branch HEAD points at, so the late watcher echo of a change already refreshed is a no-op.
    /// Files of areas with a pending or buffered change are skipped: their change is not
    /// refreshed yet and must not be mistaken for an echo.
    pub async fn record_fingerprint(&self) {
        self.inner.record_fingerprint().await;
    }
}

/// A forced refresh job requested by [`RefreshScheduler::force_refresh`]; dropped before its
/// future ran it, it has a background task run it.
struct ForcedJob {
    inner: Arc<Inner>,
    /// The job still to run (`None` once run, or when nothing was requested).
    job: Option<u64>,
}

impl ForcedJob {
    /// The job ran (or there was none): nothing is left for a background task.
    fn finish(&mut self) {
        self.job = None;
    }
}

impl Drop for ForcedJob {
    fn drop(&mut self) {
        if let Some(id) = self.job.take() {
            let me = Arc::clone(&self.inner);
            self.inner
                .tasks
                .spawn(async move { me.drain(Some(id)).await });
        }
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait(&self, st: &State) -> Duration {
        (st.last_refresh * 2).clamp(self.min, self.max)
    }

    fn stop(&self) {
        let (stop, released) = {
            let mut st = self.state();
            if !st.started {
                return;
            }
            st.started = false;
            let mut released: Vec<Release> = std::mem::take(&mut st.subscriptions);
            released.extend(st.timer.take());
            released.extend(st.idle_timer.take());
            st.pending.clear();
            st.first_pending_at = None;
            st.buffered.clear();
            st.forced_during_write.clear();
            st.paused.clear();
            st.writing = 0;
            (st.stop.clone(), released)
        };
        stop.cancel();
        drop(released);
    }

    fn notify(self: &Arc<Self>, changes: &[RefreshChange]) {
        let old_timer = {
            let mut st = self.state();
            if !st.started || changes.is_empty() {
                return;
            }
            let writing = st.writing > 0;
            for c in changes {
                for area in expand(&st.head_target, c) {
                    add(&mut st, writing, area, c.path.as_deref());
                }
            }
            if writing {
                st.buffered_count += changes.len() as u64;
                return;
            }
            self.schedule(&mut st)
        };
        drop(old_timer);
    }

    /// Arms the debounce timer; returns the previous one for the caller to drop unlocked.
    fn schedule(self: &Arc<Self>, st: &mut State) -> Option<Release> {
        let now = self.clock.monotonic();
        let first = *st.first_pending_at.get_or_insert(now);
        let due = (now + self.wait(st)).min(first + self.max);
        let weak = Arc::downgrade(self);
        let clock: &dyn TimerSource = &*self.clock;
        let timer = clock.set_timeout(
            due.saturating_sub(now),
            Box::new(move || {
                if let Some(me) = weak.upgrade() {
                    me.fire();
                }
            }),
        );
        st.timer.replace(timer)
    }

    fn fire(self: &Arc<Self>) {
        let (checked, timer) = {
            let mut st = self.state();
            let timer = st.timer.take();
            if st.pending.is_empty() {
                (None, timer)
            } else {
                st.first_pending_at = None;
                (Some(std::mem::take(&mut st.pending)), timer)
            }
        };
        drop(timer);
        if let Some(checked) = checked {
            self.enqueue(Vec::new(), checked, RefreshCause::Watcher);
        }
    }

    /// Queues a refresh and has a background task run the queue.
    fn enqueue(self: &Arc<Self>, forced: Vec<ChangeArea>, checked: AreaMap, cause: RefreshCause) {
        self.push_job(forced, checked, cause);
        let me = Arc::clone(self);
        self.tasks.spawn(async move { me.drain(None).await });
    }

    fn push_job(&self, forced: Vec<ChangeArea>, checked: AreaMap, cause: RefreshCause) -> u64 {
        let id = self.next_job.fetch_add(1, Ordering::Relaxed);
        self.jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(Job {
                id,
                forced,
                checked,
                cause,
            });
        id
    }

    /// Runs queued refreshes in order, one at a time: all of them, or up to and including job
    /// `until` (nothing when another runner already ran it).
    async fn drain(self: &Arc<Self>, until: Option<u64>) {
        let _chain = self.chain.lock().await;
        loop {
            let job = {
                let mut jobs = self.jobs.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(id) = until
                    && !jobs.iter().any(|j| j.id == id)
                {
                    break;
                }
                match jobs.pop_front() {
                    Some(job) => job,
                    None => break,
                }
            };
            let last = Some(job.id) == until;
            self.refresh(job.forced, job.checked, job.cause).await;
            if last {
                break;
            }
        }
    }

    fn request_forced(&self, areas: &[ChangeArea], cause: RefreshCause) -> Option<u64> {
        let (checked, timer) = {
            let mut st = self.state();
            if !st.started {
                return None;
            }
            if st.writing > 0 {
                let seq = st.seq;
                for a in areas {
                    st.forced_during_write.insert(*a, seq);
                }
                (AreaMap::new(), None)
            } else {
                st.first_pending_at = None;
                (std::mem::take(&mut st.pending), st.timer.take())
            }
        };
        drop(timer);
        let mut forced: Vec<ChangeArea> = Vec::new();
        for a in areas {
            if !forced.contains(a) {
                forced.push(*a);
            }
        }
        Some(self.push_job(forced, checked, cause))
    }

    async fn record_fingerprint(&self) {
        let (files, stop) = {
            let st = self.state();
            let unsettled: BTreeSet<ChangeArea> = st
                .pending
                .keys()
                .chain(st.buffered.keys())
                .copied()
                .collect();
            let files: Vec<String> = base_files(&self.session.info, &st.head_target, &[])
                .into_iter()
                .filter(|f| f.areas.iter().all(|a| !unsettled.contains(a)))
                .map(|f| f.path)
                .collect();
            (files, st.stop.clone())
        };
        let fp = fingerprint_paths(
            &*self.fs,
            files.iter().map(String::as_str),
            &call(&stop, None),
        )
        .await;
        if let Some(fp) = fp {
            remember(&mut self.state().remembered, &fp);
        }
    }

    fn on_write_start(&self) {
        let released = {
            let mut st = self.state();
            st.writing += 1;
            if st.writing > 1 {
                return;
            }
            // A debounced refresh waiting now would run during the write: fold it into the buffer.
            let pending = std::mem::take(&mut st.pending);
            for (area, entry) in pending {
                st.buffered.insert(area, entry);
            }
            st.first_pending_at = None;
            st.forced_during_write.clear();
            [st.timer.take(), st.idle_timer.take()]
        };
        drop(released);
    }

    fn on_write_end(self: &Arc<Self>, touches: &[ChangeArea]) {
        let (forced, checked, idle_write) = {
            let mut st = self.state();
            if st.writing == 0 {
                return;
            }
            st.writing -= 1;
            if st.writing > 0 {
                return;
            }
            let forced_at = std::mem::take(&mut st.forced_during_write);
            let forced: Vec<ChangeArea> = touches
                .iter()
                .copied()
                .filter(|a| !forced_at.contains_key(a))
                .collect();
            let buffered = std::mem::take(&mut st.buffered);
            let checked: AreaMap = buffered
                .into_iter()
                // A forced refresh that started after the change already covered it.
                .filter(|(area, entry)| forced_at.get(area).is_none_or(|at| *at < entry.seq))
                .collect();
            (forced, checked, st.idle_write)
        };
        if forced.is_empty() && checked.is_empty() {
            // The idle refresh's own write is not activity that should schedule another one.
            if !idle_write {
                self.arm_idle();
            }
            return;
        }
        let cause = if forced.is_empty() {
            RefreshCause::Watcher
        } else {
            RefreshCause::Command
        };
        self.enqueue(forced, checked, cause);
    }

    fn resume(self: &Arc<Self>) {
        let areas = {
            let mut st = self.state();
            if !st.started || st.paused.is_empty() {
                return;
            }
            std::mem::take(&mut st.paused)
        };
        let changes: Vec<RefreshChange> = areas.into_iter().map(RefreshChange::area).collect();
        self.notify(&changes);
    }

    fn stopped(&self) -> bool {
        !self.state().started
    }

    /// Refreshes `forced` areas unconditionally and `checked` areas unless every changed file of
    /// the area is in a state already refreshed.
    async fn refresh(
        self: &Arc<Self>,
        forced: Vec<ChangeArea>,
        checked: AreaMap,
        cause: RefreshCause,
    ) {
        let stop = {
            let st = self.state();
            if !st.started {
                return;
            }
            st.stop.clone()
        };
        let opts = call(&stop, None);
        let start = self.clock.monotonic();
        let mut areas: BTreeSet<ChangeArea> = forced
            .iter()
            .copied()
            .chain(checked.keys().copied())
            .collect();
        if self.session.visibility() != SessionVisibility::Visible
            && areas.remove(&ChangeArea::Worktree)
        {
            self.state().paused.insert(ChangeArea::Worktree);
        }

        // Echo detection over the files that changed (a stash change includes its reflog).
        let stash_log = stash_log_path(&self.session.info);
        let changed_paths: Vec<(ChangeArea, Vec<String>)> = checked
            .iter()
            .filter(|(area, _)| !forced.contains(area))
            .filter_map(|(area, entry)| {
                entry.paths.as_ref().map(|paths| {
                    let mut paths: Vec<String> = paths.iter().cloned().collect();
                    if *area == ChangeArea::Stash && !paths.contains(&stash_log) {
                        paths.push(stash_log.clone());
                    }
                    (*area, paths)
                })
            })
            .collect();
        let all_changed: Vec<&str> = changed_paths
            .iter()
            .flat_map(|(_, paths)| paths.iter().map(String::as_str))
            .collect();
        let changed_fp = if all_changed.is_empty() {
            Some(Fingerprint::new())
        } else {
            fingerprint_paths(&*self.fs, all_changed, &opts).await
        };
        if self.stopped() {
            return;
        }
        if let Some(fp) = &changed_fp
            && !changed_paths.is_empty()
        {
            let mut st = self.state();
            let mut skipped = false;
            for (area, paths) in &changed_paths {
                let known = paths.iter().all(|p| {
                    let key = path_key(p);
                    st.remembered.get(&key) == fp.get(&key)
                });
                if known {
                    areas.remove(area);
                    skipped = true;
                }
            }
            if skipped {
                st.deduped += 1;
            }
        }
        if areas.is_empty() {
            self.arm_idle();
            return;
        }

        if areas.contains(&ChangeArea::Head) || areas.contains(&ChangeArea::Refs) {
            let head = read_head_target(&*self.fs, &self.session.info, &opts).await;
            if self.stopped() {
                return;
            }
            self.state().head_target = head;
        }
        // Remember the state being refreshed (taken before the bump: a later change produces a
        // new notification with a different fingerprint).
        let head_target = self.state().head_target.clone();
        let files: Vec<WatchedFile> = base_files(&self.session.info, &head_target, &[])
            .into_iter()
            .filter(|f| f.areas.iter().any(|a| areas.contains(a)))
            .collect();
        let base_fp =
            fingerprint_paths(&*self.fs, files.iter().map(|f| f.path.as_str()), &opts).await;
        if self.stopped() {
            return;
        }
        {
            let mut st = self.state();
            // A file whose change is still pending for an area this refresh does not cover must
            // not be remembered, or that change would later look like an echo (the TS code
            // remembers it; the ported property found the gap, see PARITY.md).
            // Unsettled: pending, buffered, or checked by a refresh queued after this one.
            let queued: Vec<(ChangeArea, PendingArea)> = self
                .jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .flat_map(|job| job.checked.iter().map(|(a, e)| (*a, e.clone())))
                .collect();
            let mut unsettled: Vec<(ChangeArea, Option<BTreeSet<String>>)> = Vec::new();
            for (area, entry) in st
                .pending
                .iter()
                .chain(st.buffered.iter())
                .chain(queued.iter().map(|(a, e)| (a, e)))
            {
                if areas.contains(area) {
                    continue;
                }
                let keys = entry
                    .paths
                    .as_ref()
                    .map(|paths| paths.iter().map(|p| path_key(p)).collect());
                unsettled.push((*area, keys));
            }
            if let Some(base) = &base_fp {
                let settled: Fingerprint = files
                    .iter()
                    .filter(|f| {
                        f.areas
                            .iter()
                            .all(|a| unsettled.iter().all(|(u, _)| u != a))
                    })
                    .filter_map(|f| {
                        let key = path_key(&f.path);
                        base.get(&key).map(|v| (key, v.clone()))
                    })
                    .collect();
                remember(&mut st.remembered, &settled);
            }
            if let Some(fp) = &changed_fp {
                let mut refreshed_paths = Fingerprint::new();
                for (area, paths) in &changed_paths {
                    if !areas.contains(area) {
                        continue;
                    }
                    for p in paths {
                        let key = path_key(p);
                        let pending_elsewhere = unsettled
                            .iter()
                            .any(|(_, keys)| keys.as_ref().is_some_and(|k| k.contains(&key)));
                        if pending_elsewhere {
                            continue;
                        }
                        if let Some(value) = fp.get(&key) {
                            refreshed_paths.insert(key, value.clone());
                        }
                    }
                }
                remember(&mut st.remembered, &refreshed_paths);
            }
        }

        let list = ordered(areas.iter().copied());
        let generations = self.session.generations.bump(&list);
        self.session.caches.invalidate(&list);
        {
            let mut st = self.state();
            st.refreshes += 1;
            st.last_refresh = self.clock.monotonic().saturating_sub(start);
        }
        let status_relevant = list
            .iter()
            .any(|a| session_cache_areas(SessionCacheName::Status).contains(a));
        self.session.events.emit(&RepoEvent::Changed(RepoChanged {
            areas: list,
            generations,
            cause,
        }));
        if self.prefetch_status && status_relevant {
            self.reload_status(start);
        }
        self.arm_idle();
    }

    /// Reloads status into the cache in the background; a newer reload supersedes it.
    fn reload_status(self: &Arc<Self>, refresh_start: Duration) {
        let session = &self.session;
        if session.info.is_bare || session.visibility() != SessionVisibility::Visible {
            return;
        }
        let controller = CancellationToken::new();
        let (previous, stop, mode) = {
            let mut st = self.state();
            // Degraded long enough: count the untracked files again.
            let now = self.clock.monotonic();
            let retry = st
                .untracked_degraded_at
                .is_some_and(|at| now.saturating_sub(at) >= self.untracked_retry);
            (
                st.prefetch.replace(controller.clone()),
                st.stop.clone(),
                if retry {
                    self.untracked_mode
                } else {
                    st.untracked_mode
                },
            )
        };
        if let Some(previous) = previous {
            previous.cancel();
        }
        let me = Arc::clone(self);
        self.tasks.spawn(async move {
            let linked = CancellationToken::linked(&[&controller, &stop]);
            let signal = linked.token().clone();
            let session = &me.session;
            let result = session
                .caches
                .load_status(mode, || {
                    let lock = Arc::clone(&session.lock);
                    let engine = session.engine.clone();
                    let info = session.info.clone();
                    let signal = signal.clone();
                    async move {
                        lock.worktree_read(
                            |s| {
                                let engine = engine.clone();
                                let info = info.clone();
                                async move {
                                    let status = StatusOptions {
                                        untracked: mode,
                                        ignored: false,
                                        paths: Vec::new(),
                                    };
                                    engine
                                        .status
                                        .status(&info, &status, &call(&s, Some(Priority::Visible)))
                                        .await
                                }
                            },
                            &call(&signal, Some(Priority::Visible)),
                        )
                        .await
                    }
                })
                .await;
            {
                let mut st = me.state();
                if st.prefetch.as_ref().is_some_and(|p| p.same_as(&controller)) {
                    st.prefetch = None;
                }
            }
            let status = match result {
                Ok(status) => status,
                Err(error) => {
                    if error.code() != ErrorCode::Cancelled && !signal.is_cancelled() {
                        me.state().failures += 1;
                        session.events.emit(&RepoEvent::RefreshFailed { error });
                    }
                    return;
                }
            };
            if signal.is_cancelled() {
                return;
            }
            me.state().last_refresh = me.clock.monotonic().saturating_sub(refresh_start);
            if mode == UntrackedMode::No {
                return;
            }
            let untracked = status
                .entries
                .iter()
                .filter(|e| e.index == StatusCode::Untracked)
                .count();
            if untracked <= me.untracked_threshold {
                let recovered = {
                    let mut st = me.state();
                    st.untracked_mode = me.untracked_mode;
                    st.untracked_degraded_at.take().is_some()
                };
                if recovered {
                    tracing::info!(
                        component = "RefreshScheduler",
                        repo_id = %session.id,
                        untracked,
                        "untracked files below threshold again; status no longer degraded"
                    );
                }
                return;
            }
            let first = {
                let mut st = me.state();
                st.untracked_mode = UntrackedMode::No;
                st.untracked_degraded_at
                    .replace(me.clock.monotonic())
                    .is_none()
            };
            if first {
                tracing::warn!(
                    component = "RefreshScheduler",
                    repo_id = %session.id,
                    untracked,
                    threshold = me.untracked_threshold,
                    "untracked files above threshold; status degraded"
                );
                session.events.emit(&RepoEvent::Degraded {
                    reason: DEGRADED_UNTRACKED.to_owned(),
                });
            }
        });
    }

    /// See [`RefreshScheduler::check`].
    async fn check(self: &Arc<Self>) {
        let (stop, files, worktree) = {
            let st = self.state();
            if !st.started {
                return;
            }
            let worktree = !st.unwatched.is_empty()
                && !self.session.info.is_bare
                && self.session.visibility() == SessionVisibility::Visible;
            (
                st.stop.clone(),
                base_files(&self.session.info, &st.head_target, &[]),
                worktree,
            )
        };
        let opts = call(&stop, None);
        let mut changes: Vec<RefreshChange> = Vec::new();
        let fp = fingerprint_paths(&*self.fs, files.iter().map(|f| f.path.as_str()), &opts).await;
        if let Some(fp) = fp {
            let st = self.state();
            for f in &files {
                let key = path_key(&f.path);
                // A file never refreshed has nothing to differ from.
                let differs = st
                    .remembered
                    .get(&key)
                    .is_some_and(|known| fp.get(&key) != Some(known));
                if differs {
                    changes.extend(f.areas.iter().map(|a| RefreshChange {
                        area: *a,
                        ref_name: None,
                        path: Some(f.path.clone()),
                    }));
                }
            }
        }
        if worktree && self.worktree_differs(&stop).await {
            changes.push(RefreshChange::area(ChangeArea::Worktree));
        }
        self.notify(&changes);
    }

    /// Reads status and compares it with the cached one (no cached status counts as a
    /// difference); a failed read is no difference.
    async fn worktree_differs(&self, stop: &CancellationToken) -> bool {
        let session = &self.session;
        let mode = self.state().untracked_mode;
        let engine = session.engine.clone();
        let info = session.info.clone();
        let read = session
            .lock
            .worktree_read(
                |s| {
                    let (engine, info) = (engine.clone(), info.clone());
                    async move {
                        let status = StatusOptions {
                            untracked: mode,
                            ignored: false,
                            paths: Vec::new(),
                        };
                        engine
                            .status
                            .status(&info, &status, &call(&s, Some(Priority::Background)))
                            .await
                    }
                },
                &call(stop, Some(Priority::Background)),
            )
            .await;
        match read {
            Ok(status) => session
                .caches
                .status
                .get()
                .is_none_or(|cached| cached.value != status),
            Err(e) => {
                tracing::debug!(
                    component = "RefreshScheduler",
                    repo_id = %session.id,
                    code = e.code().as_str(),
                    "status check failed"
                );
                false
            }
        }
    }

    /// Arms the one-shot idle `update-index --refresh`.
    fn arm_idle(self: &Arc<Self>) {
        let old = {
            let mut st = self.state();
            let old = st.idle_timer.take();
            let armed = st.started
                && !self.idle.is_zero()
                && self.session.engine.ref_update.is_some()
                && !self.session.info.is_bare;
            if armed {
                let weak: Weak<Self> = Arc::downgrade(self);
                let clock: &dyn TimerSource = &*self.clock;
                st.idle_timer = Some(clock.set_timeout(
                    self.idle,
                    Box::new(move || {
                        if let Some(me) = weak.upgrade() {
                            me.idle_fire();
                        }
                    }),
                ));
            }
            old
        };
        drop(old);
    }

    fn idle_fire(self: &Arc<Self>) {
        let (stop, timer) = {
            let mut st = self.state();
            let timer = st.idle_timer.take();
            if self.session.visibility() != SessionVisibility::Visible
                || st.writing > 0
                || !st.pending.is_empty()
            {
                drop(st);
                drop(timer);
                return;
            }
            st.idle_write = true;
            (st.stop.clone(), timer)
        };
        drop(timer);
        let Some(port) = self.session.engine.ref_update.clone() else {
            self.state().idle_write = false;
            return;
        };
        let me = Arc::clone(self);
        self.tasks.spawn(async move {
            let lock = Arc::clone(&me.session.lock);
            let result = lock
                .write(
                    |s| {
                        let me = Arc::clone(&me);
                        async move {
                            let session = &me.session;
                            let opts = call(&s, None);
                            // Only a restat of an index we already refreshed may be remembered;
                            // otherwise an external change racing with it would be mistaken for
                            // our echo.
                            let index = index_path(&session.info);
                            let before = fingerprint_paths(&*me.fs, [index.as_str()], &opts).await;
                            let known =
                                before.is_some_and(|b| is_known(&b, &me.state().remembered));
                            let r = port
                                .update_index_refresh(
                                    &session.info,
                                    &call(&s, Some(Priority::Background)),
                                )
                                .await;
                            if r.is_ok() && known {
                                let after =
                                    fingerprint_paths(&*me.fs, [index.as_str()], &opts).await;
                                if let Some(after) = after {
                                    remember(&mut me.state().remembered, &after);
                                }
                            }
                            r
                        }
                    },
                    &RepoWriteOptions::default(),
                    &call(&stop, Some(Priority::Background)),
                )
                .await;
            if let Err(e) = &result
                && e.code() != ErrorCode::Cancelled
            {
                tracing::debug!(
                    component = "RefreshScheduler",
                    repo_id = %me.session.id,
                    code = e.code().as_str(),
                    "idle update-index --refresh failed"
                );
            }
            me.state().idle_write = false;
        });
    }
}

/// The change's area plus implied areas, and HEAD when the branch it points at moved.
fn expand(head: &HeadTarget, c: &RefreshChange) -> Vec<ChangeArea> {
    let mut out = vec![c.area];
    // `refs/stash` is a ref; ref listings include it.
    if c.area == ChangeArea::Stash {
        out.push(ChangeArea::Refs);
    }
    if matches!(c.area, ChangeArea::Refs | ChangeArea::Stash) {
        let moves_head = match &c.ref_name {
            // Unknown HEAD: any branch may be the current one.
            Some(r) => match head {
                HeadTarget::Branch(h) => h == r,
                HeadTarget::Unknown => r.as_str().starts_with("refs/heads/"),
                HeadTarget::Detached => false,
            },
            // packed-refs, reftable or another worktree: the current branch may be among them.
            None => c.area == ChangeArea::Refs && *head != HeadTarget::Detached,
        };
        if moves_head {
            out.push(ChangeArea::Head);
        }
    }
    out
}

fn add(st: &mut State, writing: bool, area: ChangeArea, path: Option<&str>) {
    st.seq += 1;
    let seq = st.seq;
    let target = if writing {
        &mut st.buffered
    } else {
        &mut st.pending
    };
    let dedupable = path.filter(|_| area != ChangeArea::Worktree);
    let Some(entry) = target.get_mut(&area) else {
        target.insert(
            area,
            PendingArea {
                seq,
                paths: dedupable.map(|p| BTreeSet::from([p.to_owned()])),
            },
        );
        return;
    };
    entry.seq = seq;
    match (dedupable, entry.paths.as_mut()) {
        (Some(p), Some(paths)) => {
            paths.insert(p.to_owned());
            if paths.len() > MAX_ECHO_PATHS_PER_AREA {
                entry.paths = None;
            }
        }
        _ => entry.paths = None,
    }
}

#[cfg(test)]
#[path = "refresh_scheduler_tests.rs"]
mod tests;
