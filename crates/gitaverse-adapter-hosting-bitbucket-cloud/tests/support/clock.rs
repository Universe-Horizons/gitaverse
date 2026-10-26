//! Test clocks: the port of the TS `InstantClock` of `__fixtures__/fake-bitbucket.ts`, with the
//! driver that plays the role of the JavaScript event loop, and a real-time clock for the
//! deadline test over a socket.
//!
//! Shared by the crate's unit tests (`src/api/tests.rs` includes this file with `#[path]`) and
//! its integration tests (`tests/support/mod.rs`).

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test target that includes this file uses a different subset"
)]

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gitaverse_kernel::{Release, TimerSource};
use gitaverse_ports::ClockPort;

/// Wall-clock start of an [`InstantClock`] (TS `1_700_000_000_000` ms).
pub const INSTANT_CLOCK_EPOCH: Duration = Duration::from_secs(1_700_000_000);

type Callback = Box<dyn FnOnce() + Send>;

struct VirtualTimer {
    at: Duration,
    seq: u64,
    live: Arc<AtomicBool>,
    callback: Callback,
}

#[derive(Default)]
struct State {
    elapsed: Duration,
    seq: u64,
    timers: Vec<VirtualTimer>,
    waits: Vec<u64>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A virtual clock that records requested delays (TS `InstantClock`).
///
/// Pending timers fire one at a time, earliest due first, whenever the future driven by
/// [`run`] cannot make progress (the TS clock fired them on the next macrotask, after the fake
/// HTTP round trips had settled), and each firing advances `now()` to the timer's due time. A
/// short sleep therefore fires before a longer operation deadline, exactly as on a real clock,
/// without the test waiting. Clones share the clock.
#[derive(Clone, Default)]
pub struct InstantClock {
    state: Arc<Mutex<State>>,
}

impl InstantClock {
    /// A clock at [`INSTANT_CLOCK_EPOCH`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Every delay requested so far, in milliseconds (TS `waits`).
    pub fn waits(&self) -> Vec<u64> {
        lock(&self.state).waits.clone()
    }

    /// Timers neither fired nor released.
    pub fn pending(&self) -> usize {
        lock(&self.state)
            .timers
            .iter()
            .filter(|t| t.live.load(Ordering::SeqCst))
            .count()
    }

    /// Fires the earliest live timer, advancing time to its due time; false when none is
    /// pending.
    pub fn fire_next(&self) -> bool {
        let callback = {
            let mut state = lock(&self.state);
            state.timers.retain(|t| t.live.load(Ordering::SeqCst));
            let Some(index) = state
                .timers
                .iter()
                .enumerate()
                .min_by_key(|(_, t)| (t.at, t.seq))
                .map(|(i, _)| i)
            else {
                return false;
            };
            let timer = state.timers.remove(index);
            timer.live.store(false, Ordering::SeqCst);
            state.elapsed = state.elapsed.max(timer.at);
            timer.callback
        };
        callback();
        true
    }
}

impl TimerSource for InstantClock {
    fn now(&self) -> Duration {
        INSTANT_CLOCK_EPOCH + lock(&self.state).elapsed
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        let live = Arc::new(AtomicBool::new(true));
        {
            let mut state = lock(&self.state);
            state
                .waits
                .push(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
            let seq = state.seq;
            state.seq += 1;
            let at = state.elapsed + delay;
            state.timers.push(VirtualTimer {
                at,
                seq,
                live: Arc::clone(&live),
                callback,
            });
        }
        Release::new(move || live.store(false, Ordering::SeqCst))
    }
}

impl ClockPort for InstantClock {
    fn monotonic(&self) -> Duration {
        lock(&self.state).elapsed
    }

    fn set_interval(&self, _period: Duration, _callback: Box<dyn Fn() + Send + Sync>) -> Release {
        Release::noop()
    }
}

struct Signal {
    woken: AtomicBool,
    thread: Thread,
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::SeqCst);
        self.thread.unpark();
    }
}

/// Drives `fut` to completion on this thread like the JavaScript event loop drives the TS
/// tests: the future runs as long as it makes progress; when it is stuck, the earliest pending
/// timer of `clock` fires; when no timer is pending, the thread waits for a real wake-up (a
/// socket answer, a cancellation from another thread).
pub fn run<F: Future>(clock: &InstantClock, fut: F) -> F::Output {
    let signal = Arc::new(Signal {
        woken: AtomicBool::new(false),
        thread: thread::current(),
    });
    let waker = Waker::from(Arc::clone(&signal));
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(fut);
    loop {
        signal.woken.store(false, Ordering::SeqCst);
        if let Poll::Ready(value) = fut.as_mut().poll(&mut cx) {
            return value;
        }
        if signal.woken.load(Ordering::SeqCst) || clock.fire_next() {
            continue;
        }
        while !signal.woken.load(Ordering::SeqCst) {
            thread::park();
        }
    }
}

/// A real clock: the system wall clock and one thread per timer (the TS `realClock` of the
/// deadline test).
#[derive(Debug, Clone)]
pub struct RealClock {
    start: Instant,
}

impl RealClock {
    /// A clock whose monotonic time starts now.
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl TimerSource for RealClock {
    fn now(&self) -> Duration {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        let live = Arc::new(AtomicBool::new(true));
        let armed = Arc::clone(&live);
        thread::spawn(move || {
            thread::sleep(delay);
            if armed.swap(false, Ordering::SeqCst) {
                callback();
            }
        });
        Release::new(move || live.store(false, Ordering::SeqCst))
    }
}

impl ClockPort for RealClock {
    fn monotonic(&self) -> Duration {
        self.start.elapsed()
    }

    fn set_interval(&self, _period: Duration, _callback: Box<dyn Fn() + Send + Sync>) -> Release {
        Release::noop()
    }
}
