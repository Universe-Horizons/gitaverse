//! Deterministic [`ClockPort`]: time moves only when a test advances it (port of
//! `clock/fake-clock.ts`).

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_kernel::{Release, TimerSource};
use gitaverse_ports::ClockPort;

use crate::internal::lock;

/// 2024-01-01T00:00:00Z, the fixture epoch, as the time since the Unix epoch.
pub const FAKE_CLOCK_EPOCH: Duration = Duration::from_hours(473_352);

/// Default limit of [`FakeClock::run_all`].
pub const RUN_ALL_LIMIT: usize = 10_000;

/// How often [`FakeClock::advance_and_settle`] yields after each timer, so tasks the timer woke
/// (in the same `block_on`, `zip` or single-threaded executor) run before the next timer fires.
pub const SETTLE_YIELDS: usize = 32;

type OnceCallback = Box<dyn FnOnce() + Send>;
type IntervalCallback = Arc<dyn Fn() + Send + Sync>;

enum Action {
    Once(OnceCallback),
    Every(Duration, IntervalCallback),
}

struct Timer {
    /// Identity for `Release`.
    id: u64,
    /// Creation sequence; orders timers due at the same instant.
    seq: u64,
    /// Due time, as elapsed fake time.
    at: Duration,
    action: Action,
}

#[derive(Default)]
struct State {
    elapsed: Duration,
    next_id: u64,
    next_seq: u64,
    timers: Vec<Timer>,
    fired: u64,
}

/// A manual clock.
///
/// Timers fire during [`advance`](Self::advance) in due-time order, ties broken by creation
/// order; timers created by a callback and due within the advanced window fire in the same
/// call. `now()` (the wall clock, from [`FAKE_CLOCK_EPOCH`] by default) and `monotonic()`
/// advance together and never decrease.
///
/// Callbacks run synchronously on the advancing thread, with no lock held, so they may create
/// and release timers. TypeScript ran pending promise callbacks after every timer; Rust has no
/// microtask queue, so [`advance_and_settle`](Self::advance_and_settle) yields
/// [`SETTLE_YIELDS`] times after each timer instead, which lets futures polled by the same
/// executor make progress. Clones share the clock. Dropping a returned [`Release`] cancels its
/// timer, as with every kernel timer.
#[derive(Clone)]
pub struct FakeClock {
    state: Arc<Mutex<State>>,
    wall_start: Duration,
    mono_start: Duration,
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FakeClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("FakeClock")
            .field("elapsed", &state.elapsed)
            .field("pending_timers", &state.timers.len())
            .finish_non_exhaustive()
    }
}

impl FakeClock {
    /// A clock at [`FAKE_CLOCK_EPOCH`] with monotonic time 0.
    pub fn new() -> Self {
        Self::starting_at(FAKE_CLOCK_EPOCH, Duration::ZERO)
    }

    /// A clock whose wall clock starts at `now` (since the Unix epoch) and monotonic clock at
    /// `monotonic` (TS `FakeClockOptions`).
    pub fn starting_at(now: Duration, monotonic: Duration) -> Self {
        Self {
            state: Arc::default(),
            wall_start: now,
            mono_start: monotonic,
        }
    }

    /// Fake time advanced since construction.
    pub fn elapsed(&self) -> Duration {
        lock(&self.state).elapsed
    }

    /// Timers (one-shot and interval) waiting to fire.
    pub fn pending_timers(&self) -> usize {
        lock(&self.state).timers.len()
    }

    /// Total number of timer callbacks run so far.
    pub fn fired_timers(&self) -> u64 {
        lock(&self.state).fired
    }

    /// Due time (monotonic) of the next timer, `None` when none is pending.
    pub fn next_timer_at(&self) -> Option<Duration> {
        let state = lock(&self.state);
        earliest(&state).map(|i| self.mono_start + state.timers[i].at)
    }

    /// Cancels every pending timer.
    pub fn reset(&self) {
        let timers = std::mem::take(&mut lock(&self.state).timers);
        drop(timers);
    }

    /// Moves time forward by `by`, firing every timer due on the way. A callback panic
    /// propagates; the remaining timers stay pending and time stays at the failed timer's due
    /// time.
    pub fn advance(&self, by: Duration) {
        let target = lock(&self.state).elapsed.saturating_add(by);
        while let Some(callback) = self.take_due(target) {
            callback();
        }
        let mut state = lock(&self.state);
        state.elapsed = state.elapsed.max(target);
    }

    /// [`advance`](Self::advance) by `ms` milliseconds.
    pub fn advance_ms(&self, ms: u64) {
        self.advance(Duration::from_millis(ms));
    }

    /// Like [`advance`](Self::advance), but yields [`SETTLE_YIELDS`] times after every timer
    /// and at the end, so futures that a timer resumed (polled by the same executor, for
    /// example through `futures_lite::future::zip`) finish before the next timer fires.
    pub async fn advance_and_settle(&self, by: Duration) {
        let target = lock(&self.state).elapsed.saturating_add(by);
        while let Some(callback) = self.take_due(target) {
            callback();
            settle().await;
        }
        {
            let mut state = lock(&self.state);
            state.elapsed = state.elapsed.max(target);
        }
        settle().await;
    }

    /// Advances to the next pending timer and fires it (and any others due at that instant);
    /// false when none is pending.
    pub fn run_next(&self) -> bool {
        let due = {
            let state = lock(&self.state);
            earliest(&state).map(|i| state.timers[i].at.saturating_sub(state.elapsed))
        };
        match due {
            Some(by) => {
                self.advance(by);
                true
            }
            None => false,
        }
    }

    /// Fires timers until none is pending, advancing time to each one's due time; returns the
    /// number fired. Panics when more than `limit` callbacks run (an interval or a timer that
    /// reschedules itself never settles).
    pub fn run_all_limited(&self, limit: usize) -> usize {
        let mut runs = 0;
        loop {
            let has_next = earliest(&lock(&self.state)).is_some();
            if !has_next {
                return runs;
            }
            assert!(
                runs < limit,
                "FakeClock::run_all: more than {limit} timers fired; an interval or a timer \
                 that reschedules itself never settles"
            );
            runs += 1;
            if let Some(callback) = self.take_due(Duration::MAX) {
                callback();
            }
        }
    }

    /// [`run_all_limited`](Self::run_all_limited) with [`RUN_ALL_LIMIT`].
    pub fn run_all(&self) -> usize {
        self.run_all_limited(RUN_ALL_LIMIT)
    }

    /// Takes the earliest timer due at or before `target`, moving time to its due time; an
    /// interval is rescheduled behind timers created meanwhile for the same instant.
    fn take_due(&self, target: Duration) -> Option<Box<dyn FnOnce() + Send>> {
        let mut state = lock(&self.state);
        let index = earliest(&state)?;
        if state.timers[index].at > target {
            return None;
        }
        let at = state.timers[index].at;
        state.elapsed = state.elapsed.max(at);
        state.fired += 1;
        let seq = state.next_seq;
        let is_interval = matches!(state.timers[index].action, Action::Every(..));
        if is_interval {
            state.next_seq += 1;
            let timer = &mut state.timers[index];
            timer.seq = seq;
            if let Action::Every(period, callback) = &timer.action {
                timer.at = at.saturating_add(*period);
                let callback = Arc::clone(callback);
                return Some(Box::new(move || callback()));
            }
            return None;
        }
        let timer = state.timers.remove(index);
        match timer.action {
            Action::Once(callback) => Some(callback),
            Action::Every(..) => None,
        }
    }

    fn add(&self, delay: Duration, action: Action) -> Release {
        let id = {
            let mut state = lock(&self.state);
            let id = state.next_id;
            state.next_id += 1;
            let seq = state.next_seq;
            state.next_seq += 1;
            let at = state.elapsed.saturating_add(delay);
            state.timers.push(Timer {
                id,
                seq,
                at,
                action,
            });
            id
        };
        let weak = Arc::downgrade(&self.state);
        Release::new(move || {
            let Some(state) = weak.upgrade() else {
                return;
            };
            // Dropped outside the lock: a callback may own releases of other timers.
            let removed: Vec<Timer> = {
                let mut state = lock(&state);
                let (removed, kept) = std::mem::take(&mut state.timers)
                    .into_iter()
                    .partition(|t| t.id == id);
                state.timers = kept;
                removed
            };
            drop(removed);
        })
    }
}

fn earliest(state: &State) -> Option<usize> {
    state
        .timers
        .iter()
        .enumerate()
        .min_by_key(|(_, t)| (t.at, t.seq))
        .map(|(i, _)| i)
}

async fn settle() {
    for _ in 0..SETTLE_YIELDS {
        futures_lite::future::yield_now().await;
    }
}

impl TimerSource for FakeClock {
    /// The wall clock: the start time plus the elapsed fake time.
    fn now(&self) -> Duration {
        self.wall_start + lock(&self.state).elapsed
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        self.add(delay, Action::Once(callback))
    }
}

impl ClockPort for FakeClock {
    fn monotonic(&self) -> Duration {
        self.mono_start + lock(&self.state).elapsed
    }

    /// A zero period is treated as 1 ms so an interval always makes progress.
    fn set_interval(&self, period: Duration, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        let period = period.max(Duration::from_millis(1));
        self.add(period, Action::Every(period, Arc::from(callback)))
    }
}

#[cfg(test)]
mod tests;
