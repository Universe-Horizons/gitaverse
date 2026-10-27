//! `AutoFetchScheduler` (F-074): background fetch of every remote on a per-repository interval
//! (0–60 minutes, 0 = off), with exponential backoff after failures, pauses (offline, user,
//! host-defined reasons) and deferral while a repository write is running. Port of
//! `remote/auto-fetch.ts`.
//!
//! Auto-fetches run with `Priority::Background` (the process scheduler serves interactive work
//! first), outside the repository write lock (so they never block reads such as diffs) and are
//! not journaled (`record: false`), so they do not fill the undo history.
//!
//! The fetches are background futures (TS `void this.#run(entry)`): the scheduler never spawns
//! (rust-coding-standards.md §13.2), the host drives them with [`AutoFetchScheduler::run`].

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures_lite::FutureExt;
use gitaverse_app_commands::RunOptions;
use gitaverse_app_session::{BackgroundTasks, RepoLockEvent, RepositorySession};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, EventBus, Priority, Release, Result,
};
use gitaverse_ports::{ClockPort, FetchRemotes};

use crate::services::{
    FetchCallOptions, FetchOutcome, FetchRequest, NetworkCallOptions, RemoteFetcher,
};
use crate::support::remote_error;

const MINUTE_MS: f64 = 60_000.0;
const MAX_INTERVAL_MIN: f64 = 60.0;
const DEFAULT_MAX_BACKOFF: Duration = Duration::from_hours(1);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Events of [`AutoFetchScheduler::events`] (TS `AutoFetchEvents`).
#[derive(Debug, Clone, PartialEq)]
pub enum AutoFetchEvent {
    /// `autoFetch.started`.
    Started {
        /// The repository.
        repo_id: String,
    },
    /// `autoFetch.finished`.
    Finished {
        /// The repository.
        repo_id: String,
        /// Number of refs the fetch changed.
        updates: usize,
    },
    /// `autoFetch.failed`.
    Failed {
        /// The repository.
        repo_id: String,
        /// Why.
        error: AppError,
        /// Delay before the next attempt (backoff); `None` when auto-fetch stopped for the
        /// repository (TS `retryInMs: -1`).
        retry_in: Option<Duration>,
    },
}

impl AutoFetchEvent {
    /// The TS event name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Started { .. } => "autoFetch.started",
            Self::Finished { .. } => "autoFetch.finished",
            Self::Failed { .. } => "autoFetch.failed",
        }
    }
}

/// Dependencies of [`AutoFetchScheduler`].
#[derive(Clone)]
pub struct AutoFetchSchedulerDeps {
    /// Runs the fetches (the fetch service).
    pub fetch: Arc<dyn RemoteFetcher>,
    /// Timers.
    pub clock: Arc<dyn ClockPort>,
    /// Longest delay after repeated failures (default 60 minutes).
    pub max_backoff: Option<Duration>,
}

impl fmt::Debug for AutoFetchSchedulerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutoFetchSchedulerDeps")
            .field("max_backoff", &self.max_backoff)
            .finish_non_exhaustive()
    }
}

/// Configuration of one repository.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AutoFetchConfig {
    /// Minutes between fetches, 0..=60; 0 turns auto-fetch off.
    pub interval_min: f64,
    /// Fetch now instead of after the first interval.
    pub immediate: bool,
}

/// Scheduler state of one repository (diagnostics).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoFetchStatus {
    /// Minutes between fetches.
    pub interval_min: f64,
    /// A fetch is running.
    pub running: bool,
    /// Waiting for a pause to end or a write to finish.
    pub due: bool,
    /// Failures since the last success.
    pub failures: u32,
    /// `ClockPort::monotonic()` time of the next attempt, when one is scheduled.
    pub next_at: Option<Duration>,
}

struct Entry {
    /// Identity of this registration (a repository can be unregistered and registered again).
    serial: u64,
    session: Arc<RepositorySession>,
    interval: Duration,
    timer: Option<Release>,
    next_at: Option<Duration>,
    running: Option<CancellationToken>,
    due: bool,
    failures: u32,
    lock_events: Option<Release>,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    pauses: BTreeSet<String>,
    disposed: bool,
    next_serial: u64,
}

struct Inner {
    deps: AutoFetchSchedulerDeps,
    state: Mutex<State>,
    events: EventBus<AutoFetchEvent>,
    tasks: BackgroundTasks,
}

/// What a finished fetch leads to (decided under the lock, done after it).
enum After {
    Finished(usize, Duration),
    RunDue,
    Stop(AppError),
    Retry(AppError, Duration),
}

impl Inner {
    fn emit(&self, event: &AutoFetchEvent) {
        // Listener boundary (rust-coding-standards.md §5.6): a panicking listener is a defect
        // of the listener; scheduling goes on.
        if catch_unwind(AssertUnwindSafe(|| self.events.emit(event))).is_err() {
            tracing::error!(event = event.name(), "auto-fetch listener threw");
        }
    }

    fn entry<'a>(state: &'a mut State, id: &str, serial: u64) -> Option<&'a mut Entry> {
        state.entries.get_mut(id).filter(|e| e.serial == serial)
    }

    fn clear_timer(&self, id: &str, serial: u64) {
        let old = {
            let mut state = lock(&self.state);
            Self::entry(&mut state, id, serial).and_then(|e| {
                e.next_at = None;
                e.timer.take()
            })
        };
        drop(old);
    }

    fn schedule(self: &Arc<Self>, id: &str, serial: u64, delay: Duration) {
        let old = {
            let mut state = lock(&self.state);
            let Some(e) = Self::entry(&mut state, id, serial) else {
                return;
            };
            e.next_at = Some(self.deps.clock.monotonic().saturating_add(delay));
            e.timer.take()
        };
        drop(old);
        let weak = Arc::downgrade(self);
        let fired = id.to_owned();
        let timer = self.deps.clock.set_timeout(
            delay,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.timer_fired(&fired, serial);
                }
            }),
        );
        let unused = {
            let mut state = lock(&self.state);
            match Self::entry(&mut state, id, serial) {
                Some(e) => e.timer.replace(timer),
                None => Some(timer),
            }
        };
        drop(unused);
    }

    fn timer_fired(self: &Arc<Self>, id: &str, serial: u64) {
        let old = {
            let mut state = lock(&self.state);
            Self::entry(&mut state, id, serial).and_then(|e| {
                e.next_at = None;
                e.timer.take()
            })
        };
        drop(old);
        self.tick(id, serial);
    }

    fn maybe_run_due(self: &Arc<Self>, id: &str, serial: u64) {
        let due = {
            let mut state = lock(&self.state);
            Self::entry(&mut state, id, serial).is_some_and(|e| e.due && e.running.is_none())
        };
        if due {
            self.tick(id, serial);
        }
    }

    /// Runs now unless paused or a write is in progress (then marks the fetch due).
    fn tick(self: &Arc<Self>, id: &str, serial: u64) {
        let start = {
            let mut state = lock(&self.state);
            let paused = !state.pauses.is_empty();
            let Some(e) = Self::entry(&mut state, id, serial) else {
                return;
            };
            if e.running.is_some() {
                return;
            }
            if paused || e.session.lock.state().writer {
                e.due = true;
                return;
            }
            e.due = false;
            let token = CancellationToken::new();
            e.running = Some(token.clone());
            (Arc::clone(&e.session), token)
        };
        let (session, token) = start;
        self.emit(&AutoFetchEvent::Started {
            repo_id: id.to_owned(),
        });
        let task = run_fetch(
            Arc::downgrade(self),
            Arc::clone(&self.deps.fetch),
            id.to_owned(),
            serial,
            session,
            token,
        );
        self.tasks.spawn(task);
    }

    fn finish(self: &Arc<Self>, id: &str, serial: u64, result: Result<FetchOutcome>) {
        let after = {
            let mut state = lock(&self.state);
            let Some(e) = Self::entry(&mut state, id, serial) else {
                return;
            };
            e.running = None;
            match result {
                Ok(outcome) => {
                    e.failures = 0;
                    After::Finished(outcome.updates.len(), e.interval)
                }
                Err(err) if err.code() == ErrorCode::Cancelled && e.due => After::RunDue,
                Err(err) if err.code() == ErrorCode::NotARepository => After::Stop(err),
                Err(err) => {
                    e.failures = e.failures.saturating_add(1);
                    let max = self.deps.max_backoff.unwrap_or(DEFAULT_MAX_BACKOFF);
                    let backoff = e.interval.saturating_mul(2_u32.saturating_pow(e.failures));
                    After::Retry(err, backoff.min(max.max(e.interval)))
                }
            }
        };
        let repo_id = id.to_owned();
        match after {
            After::Finished(updates, interval) => {
                self.emit(&AutoFetchEvent::Finished { repo_id, updates });
                self.schedule(id, serial, interval);
            }
            // Paused: runs on resume. A resume that came while this cancelled fetch was still
            // ending found it running and did nothing, so check again now.
            After::RunDue => self.maybe_run_due(id, serial),
            After::Stop(error) => {
                tracing::warn!(
                    repo_id = id,
                    code = error.code().as_str(),
                    "auto-fetch stopped"
                );
                self.emit(&AutoFetchEvent::Failed {
                    repo_id,
                    error,
                    retry_in: None,
                });
                self.unregister(id);
            }
            After::Retry(error, retry_in) => {
                tracing::debug!(
                    repo_id = id,
                    code = error.code().as_str(),
                    retry_in_ms = u64::try_from(retry_in.as_millis()).unwrap_or(u64::MAX),
                    "auto-fetch failed"
                );
                self.emit(&AutoFetchEvent::Failed {
                    repo_id,
                    error,
                    retry_in: Some(retry_in),
                });
                self.schedule(id, serial, retry_in);
            }
        }
    }

    fn unregister(&self, id: &str) {
        let entry = lock(&self.state).entries.remove(id);
        if let Some(e) = entry {
            drop(e.timer);
            drop(e.lock_events);
            if let Some(running) = e.running {
                running.cancel();
            }
        }
    }
}

async fn run_fetch(
    weak: Weak<Inner>,
    fetch: Arc<dyn RemoteFetcher>,
    id: String,
    serial: u64,
    session: Arc<RepositorySession>,
    token: CancellationToken,
) {
    let req = FetchRequest {
        remotes: Some(FetchRemotes::All),
        ..FetchRequest::default()
    };
    let o = FetchCallOptions {
        network: NetworkCallOptions {
            run: RunOptions {
                op_id: None,
                call: CallOptions {
                    cancel: token,
                    priority: Some(Priority::Background),
                    ..CallOptions::default()
                },
            },
            on_progress: None,
        },
        record: false,
    };
    let fetched = AssertUnwindSafe(async { fetch.fetch(&session, &req, &o).await })
        .catch_unwind()
        .await;
    let result = fetched.unwrap_or_else(|_| {
        // Unit-of-work boundary (§5.6): `fetch` returns values; a panic is a defect, reported
        // and treated as this fetch's failure.
        tracing::error!(repo_id = id.as_str(), "auto-fetch threw");
        Err(remote_error(
            ErrorCode::Internal,
            "remote.autoFetch.defect",
            "Auto-fetch failed unexpectedly.",
        ))
    });
    if let Some(inner) = weak.upgrade() {
        inner.finish(&id, serial, result);
    }
}

/// Background fetch scheduling (F-074).
///
/// Cloning shares the scheduler.
#[derive(Clone)]
pub struct AutoFetchScheduler {
    inner: Arc<Inner>,
    /// `autoFetch.started`, `autoFetch.finished`, `autoFetch.failed`.
    pub events: EventBus<AutoFetchEvent>,
}

impl fmt::Debug for AutoFetchScheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("AutoFetchScheduler")
            .field("repositories", &state.entries.len())
            .field("pauses", &state.pauses)
            .finish_non_exhaustive()
    }
}

impl AutoFetchScheduler {
    /// A scheduler over `deps`.
    pub fn new(deps: AutoFetchSchedulerDeps) -> Self {
        let events = EventBus::new();
        Self {
            inner: Arc::new(Inner {
                deps,
                state: Mutex::new(State::default()),
                events: events.clone(),
                tasks: BackgroundTasks::new(),
            }),
            events,
        }
    }

    /// Active pause reasons, sorted.
    pub fn pauses(&self) -> Vec<String> {
        lock(&self.inner.state).pauses.iter().cloned().collect()
    }

    /// Sets the interval of `session` (replacing an earlier one; the next fetch is one interval
    /// from now, or now with `immediate`). `interval_min: 0` stops auto-fetch for it. The host
    /// calls [`unregister`](Self::unregister) when the repository closes (`repo.closed`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an interval outside 0..=60 minutes.
    pub fn configure(
        &self,
        session: &Arc<RepositorySession>,
        config: &AutoFetchConfig,
    ) -> Result<()> {
        let min = config.interval_min;
        if !min.is_finite() || !(0.0..=MAX_INTERVAL_MIN).contains(&min) {
            return Err(remote_error(
                ErrorCode::InvalidArgument,
                "remote.autoFetch.invalidInterval",
                "The auto-fetch interval must be between 0 and 60 minutes.",
            )
            .with_detail("intervalMin", min.to_string()));
        }
        let id = session.id.as_str().to_owned();
        if min == 0.0 || lock(&self.inner.state).disposed {
            self.inner.unregister(&id);
            return Ok(());
        }
        let interval = Duration::from_secs_f64((min * MINUTE_MS).round() / 1000.0);
        let existing = {
            let mut state = lock(&self.inner.state);
            state.entries.get_mut(&id).map(|e| {
                e.interval = interval;
                e.failures = 0;
                e.serial
            })
        };
        let serial = if let Some(serial) = existing {
            serial
        } else {
            let serial = {
                let mut state = lock(&self.inner.state);
                state.next_serial += 1;
                state.next_serial
            };
            let weak = Arc::downgrade(&self.inner);
            let listener_id = id.clone();
            let lock_events = session.lock.events.on(move |e| {
                if !matches!(e, RepoLockEvent::WriteEnd { .. }) {
                    return;
                }
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                // `WriteEnd` is emitted while the writer still holds the lock; the due
                // fetch runs once the lock is released (a background task).
                let (weak, id) = (Arc::downgrade(&inner), listener_id.clone());
                inner.tasks.spawn(async move {
                    if let Some(inner) = weak.upgrade() {
                        inner.maybe_run_due(&id, serial);
                    }
                });
            });
            let replaced = lock(&self.inner.state).entries.insert(
                id.clone(),
                Entry {
                    serial,
                    session: Arc::clone(session),
                    interval,
                    timer: None,
                    next_at: None,
                    running: None,
                    due: false,
                    failures: 0,
                    lock_events: Some(lock_events),
                },
            );
            drop(replaced);
            serial
        };
        if config.immediate {
            self.inner.clear_timer(&id, serial);
            self.inner.tick(&id, serial);
        } else {
            let running = {
                let mut state = lock(&self.inner.state);
                Inner::entry(&mut state, &id, serial).is_some_and(|e| e.running.is_some())
            };
            if !running {
                self.inner.schedule(&id, serial, interval);
            }
        }
        Ok(())
    }

    /// Stops auto-fetch for the repository (a running fetch is cancelled). Idempotent.
    pub fn unregister(&self, repo_id: &RepoId) {
        self.inner.unregister(repo_id.as_str());
    }

    /// Pauses every auto-fetch for `reason` (`offline`, `user`, `battery`, ...): running ones
    /// are cancelled and repeat once every pause has ended.
    pub fn pause(&self, reason: &str) {
        let running: Vec<CancellationToken> = {
            let mut state = lock(&self.inner.state);
            state.pauses.insert(reason.to_owned());
            state
                .entries
                .values_mut()
                .filter_map(|e| {
                    e.running.as_ref().map(|t| {
                        e.due = true;
                        t.clone()
                    })
                })
                .collect()
        };
        for token in running {
            token.cancel();
        }
    }

    /// Ends the pause `reason` (every pause when `None`); due fetches run when none is left.
    pub fn resume(&self, reason: Option<&str>) {
        let entries: Vec<(String, u64)> = {
            let mut state = lock(&self.inner.state);
            match reason {
                None => state.pauses.clear(),
                Some(r) => {
                    state.pauses.remove(r);
                }
            }
            if !state.pauses.is_empty() {
                return;
            }
            state
                .entries
                .iter()
                .map(|(id, e)| (id.clone(), e.serial))
                .collect()
        };
        for (id, serial) in entries {
            self.inner.maybe_run_due(&id, serial);
        }
    }

    /// State of the repository's auto-fetch, or `None` when it is off.
    pub fn status(&self, repo_id: &RepoId) -> Option<AutoFetchStatus> {
        let state = lock(&self.inner.state);
        let e = state.entries.get(repo_id.as_str())?;
        #[expect(
            clippy::cast_precision_loss,
            reason = "intervals are at most 60 minutes in milliseconds"
        )]
        let interval_min = e.interval.as_millis() as f64 / MINUTE_MS;
        Some(AutoFetchStatus {
            interval_min,
            running: e.running.is_some(),
            due: e.due,
            failures: e.failures,
            next_at: e.next_at,
        })
    }

    /// Stops everything and drops the event listeners. Idempotent; later configuration is
    /// ignored.
    pub fn dispose(&self) {
        let ids: Vec<String> = {
            let mut state = lock(&self.inner.state);
            state.disposed = true;
            state.entries.keys().cloned().collect()
        };
        for id in ids {
            self.inner.unregister(&id);
        }
        self.events.clear();
    }

    /// Drives the background fetches until `cancel` is cancelled (what a host spawns).
    pub async fn run(&self, cancel: CancellationToken) {
        self.inner.tasks.run(cancel).await;
    }

    /// Drives the background fetches while `fut` is pending; returns `fut`'s output.
    pub async fn drive_until<F: Future>(&self, fut: F) -> F::Output {
        self.inner.tasks.drive_until(fut).await
    }

    /// Background fetches (and follow-ups) not finished yet.
    pub fn pending_tasks(&self) -> usize {
        self.inner.tasks.len()
    }
}
