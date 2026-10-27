//! Reader-writer lock with writer priority and three read classes (architecture.md §9.1). Port
//! of `session/repo-lock.ts`.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Poll, Waker};
use std::time::Duration;

use futures_lite::future::poll_fn;
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, EventBus, LinkedToken, Message, Metrics,
    Result, TimeoutToken, TimerSource,
};
use gitaverse_ports::ClockPort;

use crate::session_types::{RepoLockEvent, RepoLockState};

/// Name of the lock-hold histogram (milliseconds, tag `class`).
pub const LOCK_HOLD_METRIC: &str = "session.lock.hold_ms";
/// Name of the counter of preempted worktree reads.
pub const LOCK_PREEMPTED_METRIC: &str = "session.lock.preempted";

/// Options of [`RepoLock::write`]: the areas the write may change are mandatory (TS
/// `RepoWriteOptions` without its `CallOptions` half, which is the separate `opts`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoWriteOptions {
    /// Areas the write may change; refreshed when the write ends (`WriteEnd`).
    pub touches: Vec<ChangeArea>,
}

impl RepoWriteOptions {
    /// A write that may change `touches`.
    pub fn touching(touches: &[ChangeArea]) -> Self {
        Self {
            touches: touches.to_vec(),
        }
    }
}

/// Collaborators of [`RepoLock`] (TS `RepoLockDeps`; the logger is the `tracing` facade).
#[derive(Clone)]
pub struct RepoLockDeps {
    /// Timeouts and hold-time measurement.
    pub clock: Arc<dyn ClockPort>,
    /// The hold-time histogram and the preemption counter.
    pub metrics: Arc<dyn Metrics>,
}

impl fmt::Debug for RepoLockDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepoLockDeps").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockClass {
    Snapshot,
    Worktree,
    Write,
}

impl LockClass {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Worktree => "worktree",
            Self::Write => "write",
        }
    }
}

enum WaiterStatus {
    Queued,
    /// Granted, not yet taken by the waiting future.
    Granted,
    Cancelled(AppError),
}

struct WaiterSlot {
    kind: LockClass,
    status: WaiterStatus,
    waker: Option<Waker>,
}

#[derive(Default)]
struct LockState {
    writers: VecDeque<u64>,
    readers: VecDeque<u64>,
    waiters: HashMap<u64, WaiterSlot>,
    /// Preemption tokens of active worktree reads.
    worktree: Vec<(u64, CancellationToken)>,
    /// Worktree reads granted whose future has not taken the grant yet: they hold writers back
    /// like active ones but are not counted as readers until their body runs (TS counts a
    /// reader when its continuation runs, right before the body).
    granted_worktree: usize,
    snapshot_readers: usize,
    writer: bool,
    next_id: u64,
}

struct LockInner {
    state: Mutex<LockState>,
    clock: Arc<dyn ClockPort>,
    metrics: Arc<dyn Metrics>,
}

/// The per-session lock (TS `RepoLock` interface and its `SessionRepoLock` implementation). Our
/// own writes are serialised; external git processes are outside it, so writers re-check
/// preconditions inside the lock.
///
/// - **Snapshot read**: holds the lock only while `resolve` turns refs/HEAD into object ids; the
///   caller streams immutable objects afterwards, outside the lock. A writer never waits for a
///   snapshot read.
/// - **Worktree read** (status, worktree diffs): preempted when a writer arrives: its token is
///   cancelled (reason `Stale`), and once it settled it is re-run after the write; the caller
///   sees only the re-run. A read granted but not started yet when the writer queues is
///   preempted before its body runs.
/// - **Write**: exclusive and FIFO, with priority over readers that arrive later. Emits
///   [`RepoLockEvent::WriteStart`] once granted and [`RepoLockEvent::WriteEnd`] before
///   releasing, also when the body fails, panics or its future is dropped. A panicking
///   `WriteEnd` listener still releases the lock (its panic propagates; while the body is
///   already unwinding it is logged instead, so the process does not abort).
///
/// Every method returns `Err(Cancelled | Timeout)` when `opts.cancel` is cancelled or
/// `opts.timeout` elapses while queued; once running, the token handed to the body is cancelled
/// and the body's result is returned. Each hold is an RAII guard, so a dropped future releases
/// the lock and wakes the next waiter. The lock is built on `std` mutexes and wakers (no
/// `Condvar`), and no internal lock is held while events are emitted or the body runs.
pub struct RepoLock {
    inner: Arc<LockInner>,
    /// `WriteStart`/`WriteEnd` events (TS `events`).
    pub events: EventBus<RepoLockEvent>,
}

impl fmt::Debug for RepoLock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepoLock")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

fn lock_state(inner: &LockInner) -> MutexGuard<'_, LockState> {
    inner.state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wake_all(wakers: Vec<Waker>) {
    for waker in wakers {
        waker.wake();
    }
}

fn preempted_error() -> AppError {
    AppError::new(
        ErrorCode::Stale,
        Message::new(
            "session.lock.preempted",
            "A working-tree read was preempted by a write and will be re-run.",
        ),
    )
}

impl LockState {
    fn grant(&mut self, id: u64) -> Option<Waker> {
        let slot = self.waiters.get_mut(&id)?;
        match slot.kind {
            LockClass::Write => self.writer = true,
            LockClass::Snapshot => {}
            LockClass::Worktree => self.granted_worktree += 1,
        }
        slot.status = WaiterStatus::Granted;
        slot.waker.take()
    }

    /// The waiting future takes its grant (right before the body runs): readers are counted
    /// from here; a worktree read gets its preemption token.
    fn take_grant(&mut self, kind: LockClass, id: u64) -> Option<CancellationToken> {
        match kind {
            LockClass::Write => None,
            LockClass::Snapshot => {
                self.snapshot_readers += 1;
                None
            }
            LockClass::Worktree => {
                self.granted_worktree = self.granted_worktree.saturating_sub(1);
                let token = CancellationToken::new();
                // A writer that queued between the grant and now found this read outside the
                // preemption list: it is preempted before its body starts (no listener is
                // registered on the fresh token, so nothing runs under the state lock).
                if !self.writers.is_empty() {
                    token.cancel_with(preempted_error());
                }
                self.worktree.push((id, token.clone()));
                Some(token)
            }
        }
    }

    /// Grants whatever the current state allows (writer priority, FIFO within a class).
    fn pump(&mut self) -> Vec<Waker> {
        let mut wakers = Vec::new();
        if self.writer {
            return wakers;
        }
        if let Some(&writer) = self.writers.front() {
            // Preempted worktree reads must settle first; snapshot reads never hold a writer back.
            if !self.worktree.is_empty() || self.granted_worktree > 0 {
                return wakers;
            }
            self.writers.pop_front();
            wakers.extend(self.grant(writer));
            return wakers;
        }
        let readers: Vec<u64> = self.readers.drain(..).collect();
        for reader in readers {
            wakers.extend(self.grant(reader));
        }
        wakers
    }

    fn unqueue(&mut self, id: u64) {
        self.writers.retain(|w| *w != id);
        self.readers.retain(|r| *r != id);
    }

    /// Gives back what a hold took.
    fn release(&mut self, kind: LockClass, id: u64) {
        match kind {
            LockClass::Write => self.writer = false,
            LockClass::Snapshot => self.snapshot_readers = self.snapshot_readers.saturating_sub(1),
            LockClass::Worktree => self.worktree.retain(|(i, _)| *i != id),
        }
    }
}

impl LockInner {
    fn cancel_waiter(&self, id: u64, reason: AppError) {
        let wakers = {
            let mut state = lock_state(self);
            let Some(slot) = state.waiters.get_mut(&id) else {
                return;
            };
            if !matches!(slot.status, WaiterStatus::Queued) {
                return;
            }
            slot.status = WaiterStatus::Cancelled(reason);
            let mut wakers: Vec<Waker> = slot.waker.take().into_iter().collect();
            state.unqueue(id);
            // A cancelled writer may have been the only thing holding readers back.
            wakers.extend(state.pump());
            wakers
        };
        wake_all(wakers);
    }

    fn observe_hold(&self, kind: LockClass, start: Duration) {
        let held = self.clock.monotonic().saturating_sub(start);
        self.metrics
            .histogram(LOCK_HOLD_METRIC, &[("class", kind.as_str())])
            .observe(held.as_secs_f64() * 1000.0);
    }
}

/// A queued request; dropping it before it resolved leaves the queue (or gives back a grant it
/// never used).
struct PendingAcquire {
    inner: Arc<LockInner>,
    id: u64,
    kind: LockClass,
    done: bool,
}

impl PendingAcquire {
    fn poll(&mut self, waker: &Waker) -> Poll<Result<Option<CancellationToken>>> {
        let mut state = lock_state(&self.inner);
        let Some(slot) = state.waiters.get_mut(&self.id) else {
            self.done = true;
            return Poll::Ready(Err(AppError::internal("repo lock: waiter vanished")));
        };
        if matches!(slot.status, WaiterStatus::Queued) {
            slot.waker = Some(waker.clone());
            return Poll::Pending;
        }
        self.done = true;
        match state.waiters.remove(&self.id).map(|s| s.status) {
            Some(WaiterStatus::Granted) => Poll::Ready(Ok(state.take_grant(self.kind, self.id))),
            Some(WaiterStatus::Cancelled(e)) => Poll::Ready(Err(e)),
            _ => Poll::Ready(Err(AppError::internal("repo lock: waiter vanished"))),
        }
    }
}

impl Drop for PendingAcquire {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let wakers = {
            let mut state = lock_state(&self.inner);
            match state.waiters.remove(&self.id).map(|s| s.status) {
                Some(WaiterStatus::Queued) => state.unqueue(self.id),
                // An unused grant: give back what `grant` took.
                Some(WaiterStatus::Granted) => match self.kind {
                    LockClass::Write => state.writer = false,
                    LockClass::Snapshot => {}
                    LockClass::Worktree => {
                        state.granted_worktree = state.granted_worktree.saturating_sub(1);
                    }
                },
                Some(WaiterStatus::Cancelled(_)) | None => {}
            }
            state.pump()
        };
        wake_all(wakers);
    }
}

/// One hold of the lock; dropping it emits `WriteEnd` (writes only), then releases (TS
/// `finally`).
struct Hold {
    /// `WriteEnd` to emit first (writes only).
    write_end: Option<(EventBus<RepoLockEvent>, Vec<ChangeArea>)>,
    /// Gives the lock back. A field is dropped even when its owner's `drop` unwinds, so a
    /// panicking `WriteEnd` listener cannot leave the lock held.
    _held: Held,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let Some((events, touches)) = self.write_end.take() else {
            return;
        };
        let event = RepoLockEvent::WriteEnd { touches };
        if std::thread::panicking() {
            // The body is already unwinding (the executor turns that into `Internal`): a second
            // panic from a listener here would abort the process, so it is logged instead (TS
            // `repo lock listener threw`) and the body's panic keeps unwinding.
            if catch_unwind(AssertUnwindSafe(|| events.emit(&event))).is_err() {
                tracing::error!(event = "write.end", "repo lock listener threw");
            }
        } else {
            events.emit(&event);
        }
    }
}

/// The state half of a [`Hold`]: releases the class it holds and wakes the next waiters.
struct Held {
    inner: Arc<LockInner>,
    kind: LockClass,
    id: u64,
    start: Duration,
}

impl Drop for Held {
    fn drop(&mut self) {
        let wakers = {
            let mut state = lock_state(&self.inner);
            state.release(self.kind, self.id);
            state.pump()
        };
        self.inner.observe_hold(self.kind, self.start);
        wake_all(wakers);
    }
}

/// `opts.cancel` linked to an optional `opts.timeout` deadline.
struct Deadline {
    linked: LinkedToken,
    _timeout: Option<TimeoutToken>,
}

impl RepoLock {
    /// A free lock.
    pub fn new(deps: RepoLockDeps) -> Self {
        Self {
            inner: Arc::new(LockInner {
                state: Mutex::default(),
                clock: deps.clock,
                metrics: deps.metrics,
            }),
            events: EventBus::new(),
        }
    }

    /// Readers, writer and queue length now.
    pub fn state(&self) -> RepoLockState {
        let state = lock_state(&self.inner);
        RepoLockState {
            readers: state.snapshot_readers + state.worktree.len(),
            writer: state.writer,
            queued: state.writers.len() + state.readers.len(),
        }
    }

    /// Runs `resolve` under a snapshot read (it should only resolve refs/HEAD to object ids).
    ///
    /// # Errors
    ///
    /// `Cancelled`/`Timeout` while queued (the body does not run); otherwise the body's result.
    pub async fn snapshot_read<T, F, Fut>(&self, resolve: F, opts: &CallOptions) -> Result<T>
    where
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let deadline = self.deadline(opts);
        let token = deadline.linked.token().clone();
        let (id, _) = self.acquire(LockClass::Snapshot, &token).await?;
        let _hold = self.hold(LockClass::Snapshot, id, None);
        resolve(token).await
    }

    /// Runs `read` under a working-tree read. When a writer arrives, the token handed to `read`
    /// is cancelled with reason `Stale`; once that attempt settled, `read` runs again after the
    /// write and only the re-run's result is returned. A cancellation by the caller is not
    /// re-run.
    ///
    /// # Errors
    ///
    /// `Cancelled`/`Timeout` while queued; otherwise the (last) body's result.
    pub async fn worktree_read<T, F, Fut>(&self, mut read: F, opts: &CallOptions) -> Result<T>
    where
        F: FnMut(CancellationToken) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let deadline = self.deadline(opts);
        let token = deadline.linked.token().clone();
        loop {
            let (id, attempt) = self.acquire(LockClass::Worktree, &token).await?;
            let attempt = attempt.unwrap_or_default();
            // Preempted between its grant and now: give the lock straight back, no body run.
            let skip = attempt.is_cancelled() && !token.is_cancelled();
            let result = {
                let _hold = self.hold(LockClass::Worktree, id, None);
                if skip {
                    None
                } else {
                    let linked = CancellationToken::linked(&[&token, &attempt]);
                    Some(read(linked.token().clone()).await)
                }
            };
            if attempt.is_cancelled() && !token.is_cancelled() {
                // Preempted by a writer: the result may be torn, so run again after the write.
                self.inner.metrics.counter(LOCK_PREEMPTED_METRIC, &[]).inc();
                continue;
            }
            if let Some(result) = result {
                return result;
            }
        }
    }

    /// Runs `write` exclusively. `WriteStart` is emitted once granted and `WriteEnd` (with
    /// `write_opts.touches`) before the lock is released, whatever the body does.
    ///
    /// # Errors
    ///
    /// `Cancelled`/`Timeout` while queued (nothing is emitted); otherwise the body's result.
    pub async fn write<T, F, Fut>(
        &self,
        write: F,
        write_opts: &RepoWriteOptions,
        opts: &CallOptions,
    ) -> Result<T>
    where
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let touches = write_opts.touches.clone();
        let deadline = self.deadline(opts);
        let token = deadline.linked.token().clone();
        let (id, _) = self.acquire(LockClass::Write, &token).await?;
        let _hold = self.hold(
            LockClass::Write,
            id,
            Some((self.events.clone(), touches.clone())),
        );
        self.events.emit(&RepoLockEvent::WriteStart { touches });
        write(token).await
    }

    fn deadline(&self, opts: &CallOptions) -> Deadline {
        let clock: &dyn TimerSource = &*self.inner.clock;
        let timeout = opts
            .timeout
            .map(|t| CancellationToken::with_timeout(clock, t));
        let linked = match &timeout {
            Some(t) => CancellationToken::linked(&[&opts.cancel, t.token()]),
            None => CancellationToken::linked(&[&opts.cancel]),
        };
        Deadline {
            linked,
            _timeout: timeout,
        }
    }

    fn hold(
        &self,
        kind: LockClass,
        id: u64,
        write_end: Option<(EventBus<RepoLockEvent>, Vec<ChangeArea>)>,
    ) -> Hold {
        Hold {
            write_end,
            _held: Held {
                inner: Arc::clone(&self.inner),
                kind,
                id,
                start: self.inner.clock.monotonic(),
            },
        }
    }

    /// Waits for the lock; `Err` (and no grant) when `token` is cancelled first. Returns the
    /// waiter id and, for a worktree read, its preemption token.
    async fn acquire(
        &self,
        kind: LockClass,
        token: &CancellationToken,
    ) -> Result<(u64, Option<CancellationToken>)> {
        token.check()?;
        let (id, preempt, wakers) = {
            let mut state = lock_state(&self.inner);
            let id = state.next_id;
            state.next_id += 1;
            state.waiters.insert(
                id,
                WaiterSlot {
                    kind,
                    status: WaiterStatus::Queued,
                    waker: None,
                },
            );
            let preempt: Vec<CancellationToken> = if kind == LockClass::Write {
                state.writers.push_back(id);
                state.worktree.iter().map(|(_, t)| t.clone()).collect()
            } else {
                state.readers.push_back(id);
                Vec::new()
            };
            (id, preempt, state.pump())
        };
        for attempt in preempt {
            if !attempt.is_cancelled() {
                attempt.cancel_with(preempted_error());
            }
        }
        wake_all(wakers);
        let mut pending = PendingAcquire {
            inner: Arc::clone(&self.inner),
            id,
            kind,
            done: false,
        };
        let weak: Weak<LockInner> = Arc::downgrade(&self.inner);
        let _registration = token.on_cancel(move |reason| {
            if let Some(inner) = weak.upgrade() {
                inner.cancel_waiter(id, reason.clone());
            }
        });
        let attempt = poll_fn(|cx| pending.poll(cx.waker())).await?;
        Ok((id, attempt))
    }
}

#[cfg(test)]
#[path = "repo_lock_tests.rs"]
mod tests;
