//! Test helpers: a deterministic [`TimerSource`] (port of `__fixtures__/manual-clock.ts`) and
//! manual polling.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use crate::call_options::TimerSource;
use crate::release::Release;
use crate::wake::lock;

struct Timer {
    id: u64,
    at: Duration,
    callback: Box<dyn FnOnce() + Send>,
}

#[derive(Default)]
struct ClockState {
    now: Duration,
    next_id: u64,
    timers: Vec<Timer>,
}

/// A deterministic [`TimerSource`] for kernel tests (the shared fake clock lives in
/// `gitaverse-testing`, which depends on the kernel).
#[derive(Clone, Default)]
pub(crate) struct ManualClock {
    state: Arc<Mutex<ClockState>>,
}

impl ManualClock {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn pending_timers(&self) -> usize {
        lock(&self.state).timers.len()
    }

    /// Moves time forward without firing timers (simulates busy work).
    pub(crate) fn spend(&self, ms: u64) {
        lock(&self.state).now += Duration::from_millis(ms);
    }

    /// Advances time, firing due timers in (time, creation) order.
    pub(crate) fn advance(&self, ms: u64) {
        let target = lock(&self.state).now + Duration::from_millis(ms);
        loop {
            let due = {
                let mut state = lock(&self.state);
                let next = state
                    .timers
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.at <= target)
                    .min_by_key(|(_, t)| (t.at, t.id))
                    .map(|(i, _)| i);
                next.map(|i| {
                    let timer = state.timers.remove(i);
                    state.now = state.now.max(timer.at);
                    timer
                })
            };
            match due {
                Some(timer) => (timer.callback)(),
                None => break,
            }
        }
        lock(&self.state).now = target;
    }
}

impl TimerSource for ManualClock {
    fn now(&self) -> Duration {
        lock(&self.state).now
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        let mut state = lock(&self.state);
        let id = state.next_id;
        state.next_id += 1;
        let at = state.now + delay;
        state.timers.push(Timer { id, at, callback });
        let weak = Arc::downgrade(&self.state);
        Release::new(move || {
            if let Some(state) = weak.upgrade() {
                lock(&state).timers.retain(|t| t.id != id);
            }
        })
    }
}

/// Polls `future` once with a no-op waker.
pub(crate) fn poll_once<F: Future + Unpin>(future: &mut F) -> Poll<F::Output> {
    let mut cx = Context::from_waker(Waker::noop());
    Pin::new(future).poll(&mut cx)
}
