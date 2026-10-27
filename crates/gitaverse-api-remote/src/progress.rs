//! `ProgressThrottle`: turns git's progress meters (dozens per second) into a bounded stream of
//! `network.progress` events (port of `progress.ts`). Per operation:
//!
//! - the first meter, a change of phase and a `done` meter are sent at once (the UI must see a
//!   phase start and its completion);
//! - other meters of the same phase are sent at most once per interval; the latest one is kept
//!   and sent when the interval ends (trailing edge), so the last value is never lost;
//! - messages (`remote: ...`) are sent in order and never merged, up to a cap per operation (a
//!   hostile or chatty remote cannot flood the connection); a pending meter is flushed first so
//!   the order of meters and messages is preserved.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use gitaverse_kernel::Release;
use gitaverse_ports::{ClockPort, ProgressEvent, ProgressPhase};

/// Most messages forwarded for one operation (TS `maxProgressMessages`).
pub const MAX_PROGRESS_MESSAGES: usize = 500;

/// Receives the events the throttle lets through.
pub type ProgressEmit = Arc<dyn Fn(&ProgressEvent) + Send + Sync>;

/// Dependencies of [`ProgressThrottle`] (TS `ProgressThrottleDeps`).
#[derive(Clone)]
pub struct ProgressThrottleDeps {
    /// Times the interval (`monotonic`) and the trailing edge (`set_timeout`).
    pub clock: Arc<dyn ClockPort>,
    /// Minimum spacing of non-urgent meters; zero disables throttling.
    pub interval: Duration,
    /// Where events go.
    pub emit: ProgressEmit,
}

impl fmt::Debug for ProgressThrottleDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgressThrottleDeps")
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct State {
    pending: Option<ProgressEvent>,
    /// The armed trailing-edge timer: its sequence number and (once stored) its guard.
    timer: Option<(u64, Option<Release>)>,
    timer_seq: u64,
    last_at: Option<Duration>,
    last_phase: Option<ProgressPhase>,
    messages: usize,
    closed: bool,
}

impl State {
    /// Takes the timer guard out (it is dropped, cancelling the timer, outside the lock).
    fn take_timer(&mut self) -> Option<Release> {
        self.timer.take().and_then(|(_, guard)| guard)
    }
}

struct Inner {
    deps: ProgressThrottleDeps,
    state: Mutex<State>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Throttles the events of one operation. Cheap to clone (clones share the state), so the
/// progress listener and the trailing-edge timer can both own it.
#[derive(Clone)]
pub struct ProgressThrottle {
    inner: Arc<Inner>,
}

impl fmt::Debug for ProgressThrottle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = lock(&self.inner.state);
        f.debug_struct("ProgressThrottle")
            .field("pending", &s.pending.is_some())
            .field("messages", &s.messages)
            .field("closed", &s.closed)
            .finish_non_exhaustive()
    }
}

impl ProgressThrottle {
    /// A throttle over `deps`.
    pub fn new(deps: ProgressThrottleDeps) -> Self {
        Self {
            inner: Arc::new(Inner {
                deps,
                state: Mutex::new(State::default()),
            }),
        }
    }

    /// Offers an event; never fails (a panicking `emit` is the caller's defect and is
    /// contained).
    pub fn push(&self, e: &ProgressEvent) {
        let inner = &self.inner;
        let mut send: Vec<ProgressEvent> = Vec::new();
        let mut cancelled_timer = None;
        let mut arm: Option<(u64, Duration)> = None;
        {
            let mut s = lock(&inner.state);
            if s.closed {
                return;
            }
            match e {
                ProgressEvent::Message(_) => {
                    if s.messages >= MAX_PROGRESS_MESSAGES {
                        return;
                    }
                    s.messages += 1;
                    if let Some(p) = s.pending.take() {
                        send.push(p);
                    }
                    send.push(e.clone());
                }
                ProgressEvent::Progress(meter) => {
                    let now = inner.deps.clock.monotonic();
                    let interval = inner.deps.interval;
                    let urgent = s.last_at.is_none()
                        || meter.done
                        || Some(meter.phase) != s.last_phase
                        || interval.is_zero();
                    let elapsed = s.last_at.map(|at| now.saturating_sub(at));
                    if urgent || elapsed.is_some_and(|el| el >= interval) {
                        cancelled_timer = s.take_timer();
                        s.pending = None;
                        send.push(e.clone());
                    } else {
                        s.pending = Some(e.clone());
                        if s.timer.is_none() {
                            s.timer_seq += 1;
                            let seq = s.timer_seq;
                            s.timer = Some((seq, None));
                            arm = Some((seq, interval.saturating_sub(elapsed.unwrap_or_default())));
                        }
                    }
                }
            }
            // Meters update the spacing reference as they are sent (TS `#send`).
            inner.mark_sent(&mut s, &send);
        }
        drop(cancelled_timer);
        inner.emit_all(&send);
        if let Some((seq, wait)) = arm {
            Inner::arm(inner, seq, wait);
        }
    }

    /// Sends the held meter, if any.
    pub fn flush(&self) {
        let (timer, pending) = {
            let mut s = lock(&self.inner.state);
            let timer = s.take_timer();
            let pending: Vec<ProgressEvent> = s.pending.take().into_iter().collect();
            self.inner.mark_sent(&mut s, &pending);
            (timer, pending)
        };
        drop(timer);
        self.inner.emit_all(&pending);
    }

    /// Flushes and stops: later events are dropped, no timer stays armed.
    pub fn close(&self) {
        self.flush();
        lock(&self.inner.state).closed = true;
    }
}

impl Inner {
    fn mark_sent(&self, s: &mut State, sent: &[ProgressEvent]) {
        for e in sent {
            if let ProgressEvent::Progress(m) = e {
                s.last_at = Some(self.deps.clock.monotonic());
                s.last_phase = Some(m.phase);
            }
        }
    }

    /// Arms the trailing-edge timer `seq` (outside the state lock: a clock may fire a zero
    /// delay at once).
    fn arm(this: &Arc<Self>, seq: u64, wait: Duration) {
        let weak: Weak<Self> = Arc::downgrade(this);
        let guard = this.deps.clock.set_timeout(
            wait,
            Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.fire(seq);
                }
            }),
        );
        let stale = {
            let mut s = lock(&this.state);
            match &mut s.timer {
                Some((armed, slot)) if *armed == seq => {
                    *slot = Some(guard);
                    None
                }
                // Fired or cleared already.
                _ => Some(guard),
            }
        };
        // Dropped outside the lock.
        drop(stale);
    }

    fn fire(&self, seq: u64) {
        let (guard, pending) = {
            let mut s = lock(&self.state);
            if !matches!(&s.timer, Some((armed, _)) if *armed == seq) {
                return;
            }
            let guard = s.take_timer();
            let pending: Vec<ProgressEvent> = s.pending.take().into_iter().collect();
            self.mark_sent(&mut s, &pending);
            (guard, pending)
        };
        // The timer has fired; its guard has nothing left to cancel.
        if let Some(g) = guard {
            g.detach();
        }
        self.emit_all(&pending);
    }

    fn emit_all(&self, events: &[ProgressEvent]) {
        for e in events {
            // Listener boundary (rust-coding-standards.md §5.6): the sink contract says `emit`
            // never fails; a defect there must not break a transfer (TS catches and ignores).
            let emit = &self.deps.emit;
            drop(catch_unwind(AssertUnwindSafe(|| emit(e))));
        }
    }
}
