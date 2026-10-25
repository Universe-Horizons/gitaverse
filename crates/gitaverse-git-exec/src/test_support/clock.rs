//! Deterministic `ClockPort` (port of `@gitaverse/testing` `FakeClock`): time moves only when a
//! test advances it; timers fire during `advance` in due-time order, ties by creation order.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_kernel::{Release, TimerSource};
use gitaverse_ports::ClockPort;

use crate::exec::lock;

/// 2024-01-01T00:00:00Z, the fixture epoch.
const EPOCH: Duration = Duration::from_hours(473_352);

type Callback = Box<dyn FnOnce() + Send>;
type IntervalCallback = Arc<dyn Fn() + Send + Sync>;

enum Action {
    Once(Callback),
    Every(Duration, IntervalCallback),
}

struct Timer {
    id: u64,
    at: Duration,
    action: Action,
}

#[derive(Default)]
struct State {
    elapsed: Duration,
    next_id: u64,
    timers: Vec<Timer>,
}

#[derive(Clone, Default)]
pub(crate) struct FakeClock {
    state: Arc<Mutex<State>>,
}

impl FakeClock {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn add(&self, delay: Duration, action: Action) -> Release {
        let id = {
            let mut state = lock(&self.state);
            let id = state.next_id;
            state.next_id += 1;
            let at = state.elapsed + delay;
            state.timers.push(Timer { id, at, action });
            id
        };
        let weak = Arc::downgrade(&self.state);
        Release::new(move || {
            if let Some(state) = weak.upgrade() {
                let removed: Vec<Timer> = {
                    let mut state = lock(&state);
                    let (removed, kept) = std::mem::take(&mut state.timers)
                        .into_iter()
                        .partition(|t| t.id == id);
                    state.timers = kept;
                    removed
                };
                drop(removed);
            }
        })
    }

    /// Moves time forward by `ms`, firing every timer due on the way.
    pub(crate) fn advance(&self, ms: u64) {
        let target = lock(&self.state).elapsed + Duration::from_millis(ms);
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
                    state.elapsed = state.elapsed.max(timer.at);
                    match timer.action {
                        Action::Once(callback) => callback,
                        Action::Every(period, callback) => {
                            let id = timer.id;
                            let at = timer.at + period;
                            let again = Arc::clone(&callback);
                            state.timers.push(Timer {
                                id,
                                at,
                                action: Action::Every(period, again),
                            });
                            Box::new(move || callback()) as Callback
                        }
                    }
                })
            };
            match due {
                Some(callback) => callback(),
                None => break,
            }
        }
        lock(&self.state).elapsed = target;
    }
}

impl TimerSource for FakeClock {
    fn now(&self) -> Duration {
        EPOCH + lock(&self.state).elapsed
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        self.add(delay, Action::Once(callback))
    }
}

impl ClockPort for FakeClock {
    fn monotonic(&self) -> Duration {
        lock(&self.state).elapsed
    }

    fn set_interval(&self, period: Duration, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        let period = period.max(Duration::from_millis(1));
        self.add(period, Action::Every(period, Arc::from(callback)))
    }
}
