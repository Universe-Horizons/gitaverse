//! `ClockPort` on the system clocks (port of `clock/system-clock.ts`).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gitaverse_kernel::{Release, TimerSource};
use gitaverse_ports::ClockPort;

use crate::internal::lock;

type OnceCallback = Box<dyn FnOnce() + Send>;
type IntervalCallback = Arc<dyn Fn() + Send + Sync>;
type WallClock = Box<dyn Fn() -> Duration + Send + Sync>;

enum Entry {
    Once(OnceCallback),
    /// An interval; its callback is in `Timers::intervals` while it is not released.
    Every,
}

#[derive(Default)]
struct Timers {
    next_id: u64,
    /// Pending timers by due time, ties in creation order.
    due: BTreeMap<(Instant, u64), Entry>,
    /// Timer id to its key in `due`.
    keys: HashMap<u64, (Instant, u64)>,
    /// Live intervals: period and callback.
    intervals: HashMap<u64, (Duration, IntervalCallback)>,
    thread_started: bool,
    shutdown: bool,
}

struct Shared {
    timers: Mutex<Timers>,
    wake: Condvar,
}

impl Shared {
    fn remove(&self, id: u64) {
        let removed = {
            let mut timers = lock(&self.timers);
            let entry = timers
                .keys
                .remove(&id)
                .and_then(|key| timers.due.remove(&key));
            (entry, timers.intervals.remove(&id))
        };
        // Dropped outside the lock: a callback's captures may do anything in `Drop`.
        drop(removed);
    }
}

/// Stops the timer thread when the last clone of the clock is dropped.
struct Handle {
    shared: Arc<Shared>,
    start: Instant,
    /// Largest `now()` returned so far, in nanoseconds since the epoch.
    last_now: AtomicU64,
    wall: WallClock,
}

impl Drop for Handle {
    fn drop(&mut self) {
        let pending = {
            let mut timers = lock(&self.shared.timers);
            timers.shutdown = true;
            timers.keys.clear();
            (
                std::mem::take(&mut timers.due),
                std::mem::take(&mut timers.intervals),
            )
        };
        drop(pending);
        self.shared.wake.notify_all();
    }
}

/// Wall clock (clamped so it never decreases within the instance), monotonic clock and timers.
///
/// Timers run on one background thread per clock (started by the first timer and ended when
/// the last clone of the clock is dropped), in due order; a callback that blocks delays the
/// timers after it. Intervals run at a fixed rate (a period below 1 ms counts as 1 ms), and an
/// interval that falls behind skips the missed ticks instead of firing them in a burst.
///
/// TypeScript ran timers on the Node event loop; Rust has no ambient loop, so the clock owns a
/// thread (the `async-io` timers the plan named need an executor to poll them, which library
/// code does not start).
#[derive(Clone)]
pub struct SystemClock {
    handle: Arc<Handle>,
}

impl fmt::Debug for SystemClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemClock")
            .field("pending", &lock(&self.handle.shared.timers).due.len())
            .finish_non_exhaustive()
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

fn system_wall() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

impl SystemClock {
    /// A clock whose monotonic time starts now.
    pub fn new() -> Self {
        Self::with_wall_clock(Box::new(system_wall))
    }

    /// A clock reading the wall time from `wall` (tests simulate a wall clock that steps back).
    pub(crate) fn with_wall_clock(wall: WallClock) -> Self {
        Self {
            handle: Arc::new(Handle {
                shared: Arc::new(Shared {
                    timers: Mutex::new(Timers::default()),
                    wake: Condvar::new(),
                }),
                start: Instant::now(),
                last_now: AtomicU64::new(0),
                wall,
            }),
        }
    }

    fn schedule(
        &self,
        at: Instant,
        entry: Entry,
        interval: Option<(Duration, IntervalCallback)>,
    ) -> Release {
        let shared = &self.handle.shared;
        let (id, start) = {
            let mut timers = lock(&shared.timers);
            let id = timers.next_id;
            timers.next_id += 1;
            let key = (at, id);
            timers.due.insert(key, entry);
            timers.keys.insert(id, key);
            if let Some(interval) = interval {
                timers.intervals.insert(id, interval);
            }
            let start = !timers.thread_started;
            timers.thread_started = true;
            (id, start)
        };
        if start {
            let thread_shared = Arc::clone(shared);
            let spawned = std::thread::Builder::new()
                .name("gitaverse-clock".into())
                .spawn(move || timer_loop(&thread_shared));
            if let Err(e) = spawned {
                tracing::error!(error = %e, "could not start the clock thread; timers will not fire");
                lock(&shared.timers).thread_started = false;
            }
        }
        shared.wake.notify_all();
        let weak: Weak<Shared> = Arc::downgrade(shared);
        Release::new(move || {
            if let Some(shared) = weak.upgrade() {
                shared.remove(id);
            }
        })
    }
}

fn timer_loop(shared: &Shared) {
    let mut timers = lock(&shared.timers);
    loop {
        if timers.shutdown {
            return;
        }
        let now = Instant::now();
        match timers.due.keys().next().copied() {
            Some(key) if key.0 <= now => {
                let (at, id) = key;
                let entry = timers.due.remove(&key);
                timers.keys.remove(&id);
                match entry {
                    Some(Entry::Once(callback)) => {
                        drop(timers);
                        callback();
                        timers = lock(&shared.timers);
                    }
                    Some(Entry::Every) => {
                        let Some((period, callback)) = timers.intervals.get(&id).cloned() else {
                            continue;
                        };
                        drop(timers);
                        callback();
                        timers = lock(&shared.timers);
                        // Re-armed unless it was released while it ran.
                        if !timers.shutdown && timers.intervals.contains_key(&id) {
                            let next = (at + period).max(Instant::now());
                            timers.due.insert((next, id), Entry::Every);
                            timers.keys.insert(id, (next, id));
                        }
                    }
                    None => {}
                }
            }
            Some(key) => {
                let wait = key.0.saturating_duration_since(now);
                timers = shared
                    .wake
                    .wait_timeout(timers, wait)
                    .map_or_else(|e| e.into_inner().0, |(guard, _)| guard);
            }
            None => {
                timers = shared
                    .wake
                    .wait(timers)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }
}

impl TimerSource for SystemClock {
    /// Time since the Unix epoch, never smaller than a previous result of this clock.
    fn now(&self) -> Duration {
        let wall = (self.handle.wall)();
        let nanos = u64::try_from(wall.as_nanos()).unwrap_or(u64::MAX);
        let previous = self.handle.last_now.fetch_max(nanos, Ordering::SeqCst);
        Duration::from_nanos(previous.max(nanos))
    }

    /// Runs `callback` once after `delay` on the clock thread.
    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        self.schedule(Instant::now() + delay, Entry::Once(callback), None)
    }
}

impl ClockPort for SystemClock {
    fn monotonic(&self) -> Duration {
        self.handle.start.elapsed()
    }

    fn set_interval(&self, period: Duration, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        let period = period.max(Duration::from_millis(1));
        self.schedule(
            Instant::now() + period,
            Entry::Every,
            Some((period, Arc::from(callback))),
        )
    }
}

#[cfg(test)]
#[path = "clock_tests.rs"]
mod tests;
