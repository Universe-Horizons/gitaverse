//! Clocks of the unit tests (port of `ImmediateClock` and `HangingClock` of
//! `__fixtures__/harness.ts`; the integration tests keep their own copy in `tests/support`).

use std::sync::Mutex;
use std::time::Duration;

use gitaverse_kernel::{Release, TimerSource};
use gitaverse_ports::ClockPort;

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Timers fire at once (synchronously); every requested delay is recorded.
#[derive(Debug, Default)]
pub(crate) struct ImmediateClock {
    delays: Mutex<Vec<u64>>,
}

impl ImmediateClock {
    pub(crate) fn delays(&self) -> Vec<u64> {
        self.delays.lock().unwrap().clone()
    }
}

impl TimerSource for ImmediateClock {
    fn now(&self) -> Duration {
        Duration::from_secs(1_700_000_000)
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        self.delays.lock().unwrap().push(ms(delay));
        callback();
        Release::noop()
    }
}

impl ClockPort for ImmediateClock {
    fn monotonic(&self) -> Duration {
        self.now()
    }

    fn set_interval(&self, _period: Duration, _callback: Box<dyn Fn() + Send + Sync>) -> Release {
        Release::noop()
    }
}

/// Timers never fire (the callbacks are kept, so a waiter sees a pending timer).
#[derive(Default)]
pub(crate) struct HangingClock {
    delays: Mutex<Vec<u64>>,
    kept: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}

impl HangingClock {
    pub(crate) fn delays(&self) -> Vec<u64> {
        self.delays.lock().unwrap().clone()
    }
}

impl TimerSource for HangingClock {
    fn now(&self) -> Duration {
        Duration::from_secs(1_700_000_000)
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        self.delays.lock().unwrap().push(ms(delay));
        self.kept.lock().unwrap().push(callback);
        Release::noop()
    }
}

impl ClockPort for HangingClock {
    fn monotonic(&self) -> Duration {
        self.now()
    }

    fn set_interval(&self, _period: Duration, _callback: Box<dyn Fn() + Send + Sync>) -> Release {
        Release::noop()
    }
}
