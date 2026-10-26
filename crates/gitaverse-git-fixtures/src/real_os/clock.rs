//! `RealClock` (port of `RealClock` in `real-os.ts`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gitaverse_kernel::{Release, TimerSource};
use gitaverse_ports::ClockPort;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

type TimerCallback = Box<dyn FnOnce() + Send>;

struct State {
    next_id: u64,
    timers: BTreeMap<(Instant, u64), TimerCallback>,
}

struct Inner {
    start: Instant,
    /// Largest `now()` returned so far, in nanoseconds since the epoch (keeps it
    /// non-decreasing when the wall clock steps back).
    last_now: AtomicU64,
    state: Mutex<State>,
    cv: Condvar,
}

/// Wall and monotonic clock with timers run on one background thread (which ends when the last
/// clone of the clock is dropped).
#[derive(Clone)]
pub struct RealClock {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for RealClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealClock")
            .field("elapsed", &self.inner.start.elapsed())
            .finish_non_exhaustive()
    }
}

impl RealClock {
    /// A clock starting its monotonic time now.
    pub fn new() -> Self {
        let inner = Arc::new(Inner {
            start: Instant::now(),
            last_now: AtomicU64::new(0),
            state: Mutex::new(State {
                next_id: 0,
                timers: BTreeMap::new(),
            }),
            cv: Condvar::new(),
        });
        let weak = Arc::downgrade(&inner);
        std::thread::spawn(move || timer_loop(&weak));
        Self { inner }
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self::new()
    }
}

fn timer_loop(weak: &Weak<Inner>) {
    loop {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let mut state = lock(&inner.state);
        let now = Instant::now();
        match state.timers.keys().next().copied() {
            Some(key) if key.0 <= now => {
                let callback = state.timers.remove(&key);
                drop(state);
                if let Some(callback) = callback {
                    callback();
                }
            }
            Some(key) => {
                let wait = (key.0 - now).min(Duration::from_millis(200));
                drop(inner.cv.wait_timeout(state, wait));
            }
            None => {
                drop(inner.cv.wait_timeout(state, Duration::from_millis(200)));
            }
        }
    }
}

impl TimerSource for RealClock {
    fn now(&self) -> Duration {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let nanos = u64::try_from(wall.as_nanos()).unwrap_or(u64::MAX);
        let previous = self.inner.last_now.fetch_max(nanos, Ordering::SeqCst);
        Duration::from_nanos(previous.max(nanos))
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        let key = {
            let mut state = lock(&self.inner.state);
            let id = state.next_id;
            state.next_id += 1;
            let key = (Instant::now() + delay, id);
            state.timers.insert(key, callback);
            key
        };
        self.inner.cv.notify_all();
        let weak = Arc::downgrade(&self.inner);
        Release::new(move || {
            if let Some(inner) = weak.upgrade() {
                let removed = lock(&inner.state).timers.remove(&key);
                drop(removed);
            }
        })
    }
}

impl ClockPort for RealClock {
    fn monotonic(&self) -> Duration {
        self.inner.start.elapsed()
    }

    fn set_interval(&self, period: Duration, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stopped);
        std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                std::thread::sleep(period);
                if !flag.load(Ordering::SeqCst) {
                    callback();
                }
            }
        });
        Release::new(move || stopped.store(true, Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn timers_fire_in_order_and_released_ones_never_fire() {
        let clock = RealClock::new();
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        let tx3 = tx.clone();
        let _late = clock.set_timeout(
            Duration::from_millis(40),
            Box::new(move || tx.send("late").unwrap()),
        );
        let _early = clock.set_timeout(
            Duration::from_millis(5),
            Box::new(move || tx2.send("early").unwrap()),
        );
        let cancelled = clock.set_timeout(
            Duration::from_millis(10),
            Box::new(move || tx3.send("cancelled").unwrap()),
        );
        drop(cancelled);
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait).unwrap(), "early");
        assert_eq!(rx.recv_timeout(wait).unwrap(), "late");
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn now_is_the_wall_clock_and_never_decreases_and_monotonic_grows() {
        let clock = RealClock::default();
        let a = clock.now();
        let b = clock.now();
        assert!(b >= a);
        assert!(a > Duration::from_secs(1_700_000_000));
        let m = clock.monotonic();
        std::thread::sleep(Duration::from_millis(2));
        assert!(clock.monotonic() > m);
        assert!(format!("{clock:?}").contains("RealClock"));
    }

    #[test]
    fn intervals_repeat_until_released() {
        let clock = RealClock::new();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let release = clock.set_interval(
            Duration::from_millis(2),
            Box::new(move || {
                let _ = lock(&tx).send(());
            }),
        );
        let wait = Duration::from_secs(5);
        rx.recv_timeout(wait).unwrap();
        rx.recv_timeout(wait).unwrap();
        drop(release);
    }
}
