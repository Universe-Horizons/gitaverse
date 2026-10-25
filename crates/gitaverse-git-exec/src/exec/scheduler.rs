//! [`ProcessScheduler`]: the global concurrency budget for git processes (architecture.md
//! §9.2). Port of `exec/scheduler.ts`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use gitaverse_kernel::{
    AppError, CancellationToken, Metrics, Priority, Release, Result, TimerSource,
};
use gitaverse_ports::{EnvPort, Platform};
use serde::Serialize;

use super::wake::lock;

/// Priority classes, highest first.
pub const PRIORITIES: [Priority; 4] = [
    Priority::Interactive,
    Priority::Visible,
    Priority::Background,
    Priority::Maintenance,
];

fn rank(p: Priority) -> u32 {
    match p {
        Priority::Interactive => 0,
        Priority::Visible => 1,
        Priority::Background => 2,
        Priority::Maintenance => 3,
    }
}

fn priority_name(p: Priority) -> &'static str {
    match p {
        Priority::Interactive => "interactive",
        Priority::Visible => "visible",
        Priority::Background => "background",
        Priority::Maintenance => "maintenance",
    }
}

/// Who asks for a slot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SchedulerKey {
    /// Repository of the request (per-repository quota); `None` for repository-less commands.
    pub repo_id: Option<String>,
    /// Scheduling class.
    pub priority: Priority,
}

/// A count per priority class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityCounts {
    /// `Interactive`.
    pub interactive: usize,
    /// `Visible`.
    pub visible: usize,
    /// `Background`.
    pub background: usize,
    /// `Maintenance`.
    pub maintenance: usize,
}

impl PriorityCounts {
    /// The count of `p`.
    pub fn get(&self, p: Priority) -> usize {
        match p {
            Priority::Interactive => self.interactive,
            Priority::Visible => self.visible,
            Priority::Background => self.background,
            Priority::Maintenance => self.maintenance,
        }
    }

    fn slot(&mut self, p: Priority) -> &mut usize {
        match p {
            Priority::Interactive => &mut self.interactive,
            Priority::Visible => &mut self.visible,
            Priority::Background => &mut self.background,
            Priority::Maintenance => &mut self.maintenance,
        }
    }
}

/// Point-in-time counters of a [`ProcessScheduler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerStats {
    /// Slots in use.
    pub running: usize,
    /// Requests waiting.
    pub queued: usize,
    /// Slots in use per class.
    pub running_by_priority: PriorityCounts,
    /// Requests waiting per class.
    pub queued_by_priority: PriorityCounts,
    /// Slots handed out since construction.
    pub granted: u64,
    /// Requests abandoned while queued (their token was cancelled).
    pub cancelled: u64,
    /// Grants that happened thanks to aging (served above their own class).
    pub promoted: u64,
    /// Largest queue length observed.
    pub max_queue_depth: usize,
}

/// Per-class caps on running processes (`None`: the default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ClassMax {
    /// Default `max_concurrent`.
    pub interactive: Option<usize>,
    /// Default: every non-reserved slot.
    pub visible: Option<usize>,
    /// Default: every non-reserved slot.
    pub background: Option<usize>,
    /// Default: half of the non-reserved slots (at least 1).
    pub maintenance: Option<usize>,
}

/// Options of [`ProcessScheduler`].
#[derive(Clone)]
pub struct ProcessSchedulerOptions {
    /// Total processes running at once (≥ 1).
    pub max_concurrent: usize,
    /// Slots only `Interactive` requests may use (0 ≤ n < `max_concurrent`).
    pub reserved_interactive: usize,
    /// Processes running at once for one repository (≥ 1).
    pub per_repo_max: usize,
    /// Time source for waiting times and aging (`ClockPort` in production).
    pub clock: Arc<dyn TimerSource>,
    /// Queue depth, wait time and cancellation metrics.
    pub metrics: Arc<dyn Metrics>,
    /// A queued non-interactive request is promoted one class per `aging` waited, up to
    /// `Visible` (it never takes reserved interactive slots). Default 2000 ms.
    pub aging: Option<Duration>,
    /// Per-class caps.
    pub class_max: ClassMax,
}

impl std::fmt::Debug for ProcessSchedulerOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessSchedulerOptions")
            .field("max_concurrent", &self.max_concurrent)
            .field("reserved_interactive", &self.reserved_interactive)
            .field("per_repo_max", &self.per_repo_max)
            .field("aging", &self.aging)
            .field("class_max", &self.class_max)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct SlotState {
    result: Option<Result<Release>>,
    waker: Option<Waker>,
}

struct Waiter {
    seq: u64,
    key: SchedulerKey,
    enqueued_at: Duration,
    slot: Arc<Mutex<SlotState>>,
}

#[derive(Default)]
struct State {
    queue: Vec<Waiter>,
    running_by: PriorityCounts,
    repo_running: HashMap<String, usize>,
    running: usize,
    seq: u64,
    granted: u64,
    cancelled: u64,
    promoted: u64,
    max_depth: usize,
}

struct Inner {
    max: usize,
    reserved: usize,
    per_repo: usize,
    aging: Duration,
    class_max: PriorityCounts,
    clock: Arc<dyn TimerSource>,
    metrics: Arc<dyn Metrics>,
    state: Mutex<State>,
}

/// Hands out process slots by priority class: `Interactive > Visible > Background >
/// Maintenance`, with reserved interactive slots, aging of waiting lower classes,
/// per-repository and per-class quotas, and preemption of *queued* (never running) work by
/// higher classes.
///
/// [`acquire`](Self::acquire) queues the request at once and returns a future of the slot's
/// [`Release`] guard (dropping it frees the slot). The future resolves with the token's reason
/// (`Cancelled` or `Timeout`) when the token is cancelled while queued; the request then never
/// runs. Dropping the future leaves the queue. Clones share the same budget.
#[derive(Clone)]
pub struct ProcessScheduler {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ProcessScheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessScheduler")
            .field("stats", &self.stats())
            .finish()
    }
}

fn option_error(what: &str) -> AppError {
    AppError::internal(format!("ProcessScheduler: {what}"))
}

impl ProcessScheduler {
    /// A scheduler with `opts`.
    ///
    /// # Errors
    ///
    /// `Internal` for invalid options (`max_concurrent` 0, `reserved_interactive` ≥
    /// `max_concurrent`, `per_repo_max` 0, a zero `aging` or a zero class cap).
    pub fn new(opts: ProcessSchedulerOptions) -> Result<Self> {
        if opts.max_concurrent < 1 {
            return Err(option_error("maxConcurrent must be an integer ≥ 1"));
        }
        if opts.reserved_interactive >= opts.max_concurrent {
            return Err(option_error(
                "reservedInteractive must be smaller than maxConcurrent",
            ));
        }
        if opts.per_repo_max < 1 {
            return Err(option_error("perRepoMax must be an integer ≥ 1"));
        }
        let aging = opts.aging.unwrap_or(Duration::from_millis(2000));
        if aging.is_zero() {
            return Err(option_error("agingMs must be positive"));
        }
        let shared = opts.max_concurrent - opts.reserved_interactive;
        let cap = |v: Option<usize>, default: usize, name: &str| match v {
            None => Ok(default),
            Some(0) => Err(option_error(&format!(
                "classMax.{name} must be an integer ≥ 1"
            ))),
            Some(n) => Ok(n),
        };
        let class_max = PriorityCounts {
            interactive: cap(
                opts.class_max.interactive,
                opts.max_concurrent,
                "interactive",
            )?,
            visible: cap(opts.class_max.visible, shared, "visible")?,
            background: cap(opts.class_max.background, shared, "background")?,
            maintenance: cap(
                opts.class_max.maintenance,
                (shared / 2).max(1),
                "maintenance",
            )?,
        };
        Ok(Self {
            inner: Arc::new(Inner {
                max: opts.max_concurrent,
                reserved: opts.reserved_interactive,
                per_repo: opts.per_repo_max,
                aging,
                class_max,
                clock: opts.clock,
                metrics: opts.metrics,
                state: Mutex::new(State::default()),
            }),
        })
    }

    /// Current counters (a fresh snapshot on every call).
    pub fn stats(&self) -> SchedulerStats {
        let state = lock(&self.inner.state);
        let mut queued_by = PriorityCounts::default();
        for w in &state.queue {
            *queued_by.slot(w.key.priority) += 1;
        }
        SchedulerStats {
            running: state.running,
            queued: state.queue.len(),
            running_by_priority: state.running_by,
            queued_by_priority: queued_by,
            granted: state.granted,
            cancelled: state.cancelled,
            promoted: state.promoted,
            max_queue_depth: state.max_depth,
        }
    }

    /// Queues a request for a slot (immediately, before the returned future is polled).
    ///
    /// The future resolves with the slot's guard, or with `cancel`'s reason when `cancel` is
    /// (or becomes) cancelled while queued; the request then never runs.
    pub fn acquire(&self, key: SchedulerKey, cancel: &CancellationToken) -> Acquire {
        let inner = &self.inner;
        if let Some(reason) = cancel.reason() {
            lock(&inner.state).cancelled += 1;
            inner.count_cancelled(key.priority);
            return Acquire {
                inner: Arc::clone(inner),
                seq: None,
                slot: Arc::new(Mutex::new(SlotState {
                    result: Some(Err(reason)),
                    waker: None,
                })),
                registration: None,
            };
        }
        let slot: Arc<Mutex<SlotState>> = Arc::default();
        let (seq, depth) = {
            let mut state = lock(&inner.state);
            let seq = state.seq;
            state.seq += 1;
            state.queue.push(Waiter {
                seq,
                key,
                enqueued_at: inner.clock.now(),
                slot: Arc::clone(&slot),
            });
            state.max_depth = state.max_depth.max(state.queue.len());
            (seq, state.queue.len())
        };
        inner
            .metrics
            .histogram("git.scheduler.queue_depth", &[])
            .observe(depth_value(depth));
        // Registered after the state lock is released: a token cancelled meanwhile runs the
        // callback synchronously, and the callback takes the lock.
        let weak = Arc::downgrade(inner);
        let registration = cancel.on_cancel(move |reason| {
            if let Some(inner) = weak.upgrade() {
                inner.abandon(seq, reason);
            }
        });
        inner.pump();
        Acquire {
            inner: Arc::clone(inner),
            seq: Some(seq),
            slot,
            registration: Some(registration),
        }
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "metric values; queue depths and milliseconds stay far below 2^52"
)]
fn depth_value(n: usize) -> f64 {
    n as f64
}

fn millis(d: Duration) -> f64 {
    depth_value(usize::try_from(d.as_millis()).unwrap_or(usize::MAX))
}

impl Inner {
    fn count_cancelled(&self, priority: Priority) {
        self.metrics
            .counter(
                "git.scheduler.cancelled",
                &[("priority", priority_name(priority))],
            )
            .inc();
    }

    /// A queued request's token was cancelled: it leaves the queue with the reason.
    fn abandon(self: &Arc<Self>, seq: u64, reason: &AppError) {
        let removed = {
            let mut state = lock(&self.state);
            let Some(i) = state.queue.iter().position(|w| w.seq == seq) else {
                return;
            };
            let waiter = state.queue.remove(i);
            state.cancelled += 1;
            waiter
        };
        self.count_cancelled(removed.key.priority);
        let waker = {
            let mut slot = lock(&removed.slot);
            slot.result = Some(Err(reason.clone()));
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        // A removed waiter may have blocked nothing, but quotas could let others through now.
        self.pump();
    }

    fn effective_rank(&self, w: &Waiter, now: Duration) -> u32 {
        let base = rank(w.key.priority);
        if base == 0 {
            return 0;
        }
        let waited = now.saturating_sub(w.enqueued_at);
        let steps = u32::try_from(waited.as_nanos() / self.aging.as_nanos()).unwrap_or(u32::MAX);
        base.saturating_sub(steps).max(1)
    }

    fn can_grant(&self, state: &State, key: &SchedulerKey) -> bool {
        if state.running >= self.max {
            return false;
        }
        let p = key.priority;
        if p != Priority::Interactive {
            let non_interactive = state.running - state.running_by.interactive;
            if non_interactive >= self.max - self.reserved {
                return false;
            }
        }
        if state.running_by.get(p) >= self.class_max.get(p) {
            return false;
        }
        if let Some(repo) = &key.repo_id
            && state.repo_running.get(repo).copied().unwrap_or(0) >= self.per_repo
        {
            return false;
        }
        true
    }

    /// Grants slots while the head of the (rank, age)-ordered queue fits the quotas.
    fn pump(self: &Arc<Self>) {
        loop {
            let granted = {
                let mut state = lock(&self.state);
                if state.queue.is_empty() || state.running >= self.max {
                    return;
                }
                let now = self.clock.now();
                let mut order: Vec<(u32, u64, usize)> = state
                    .queue
                    .iter()
                    .enumerate()
                    .map(|(i, w)| (self.effective_rank(w, now), w.seq, i))
                    .collect();
                order.sort_unstable();
                let Some(&(effective, _, index)) = order
                    .iter()
                    .find(|(_, _, i)| self.can_grant(&state, &state.queue[*i].key))
                else {
                    return;
                };
                let w = state.queue.remove(index);
                let priority = w.key.priority;
                state.running += 1;
                *state.running_by.slot(priority) += 1;
                if let Some(repo) = &w.key.repo_id {
                    *state.repo_running.entry(repo.clone()).or_insert(0) += 1;
                }
                state.granted += 1;
                if effective < rank(priority) {
                    state.promoted += 1;
                }
                (w, now)
            };
            let (w, now) = granted;
            let priority = w.key.priority;
            self.metrics
                .histogram(
                    "git.scheduler.wait_ms",
                    &[("priority", priority_name(priority))],
                )
                .observe(millis(now.saturating_sub(w.enqueued_at)));
            let weak = Arc::downgrade(self);
            let repo = w.key.repo_id.clone();
            let release = Release::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.release(priority, repo.as_deref());
                }
            });
            let waker = {
                let mut slot = lock(&w.slot);
                slot.result = Some(Ok(release));
                slot.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }

    fn release(self: &Arc<Self>, priority: Priority, repo: Option<&str>) {
        {
            let mut state = lock(&self.state);
            state.running = state.running.saturating_sub(1);
            let n = state.running_by.slot(priority);
            *n = n.saturating_sub(1);
            if let Some(repo) = repo {
                let left = state
                    .repo_running
                    .get(repo)
                    .copied()
                    .unwrap_or(1)
                    .saturating_sub(1);
                if left == 0 {
                    state.repo_running.remove(repo);
                } else {
                    state.repo_running.insert(repo.to_owned(), left);
                }
            }
        }
        self.pump();
    }
}

/// The future of [`ProcessScheduler::acquire`]: the slot's guard, or the cancellation reason.
#[must_use = "dropping an Acquire leaves the queue"]
pub struct Acquire {
    inner: Arc<Inner>,
    seq: Option<u64>,
    slot: Arc<Mutex<SlotState>>,
    registration: Option<Release>,
}

impl std::fmt::Debug for Acquire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Acquire")
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

impl Future for Acquire {
    type Output = Result<Release>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<Release>> {
        let result = {
            let mut slot = lock(&self.slot);
            let Some(result) = slot.result.take() else {
                slot.waker = Some(cx.waker().clone());
                return Poll::Pending;
            };
            result
        };
        self.seq = None;
        drop(self.registration.take());
        Poll::Ready(result)
    }
}

impl Drop for Acquire {
    fn drop(&mut self) {
        drop(self.registration.take());
        let Some(seq) = self.seq.take() else {
            return;
        };
        let queued = {
            let mut state = lock(&self.inner.state);
            let at = state.queue.iter().position(|w| w.seq == seq);
            at.map(|i| state.queue.remove(i))
        };
        // Granted but never taken: the guard is dropped here, outside every lock, which frees
        // the slot.
        let unclaimed = lock(&self.slot).result.take();
        drop(unclaimed);
        if queued.is_some() {
            self.inner.pump();
        }
    }
}

/// The default global budget: `clamp(cpus − 1, 2, 8)` on POSIX, `clamp(cpus / 2, 2, 4)` on
/// Windows, where process creation is markedly more expensive (architecture.md §9.2).
pub fn default_max_concurrent(env: &dyn EnvPort) -> usize {
    let cpus = env.cpu_count().max(1);
    if env.platform() == Platform::Win32 {
        (cpus / 2).clamp(2, 4)
    } else {
        (cpus - 1).clamp(2, 8)
    }
}
