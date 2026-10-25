//! Cooperative time-slicing for long loops (architecture.md §9.6). Port of
//! `packages/kernel/src/yield-every.ts`.

use std::fmt;
use std::time::Duration;

use crate::call_options::TimerSource;

/// A time slicer: call [`tick`](Self::tick) at every loop boundary; once more than `budget` of
/// `clock` time has passed since the last yield it yields to the executor
/// (`futures_lite::future::yield_now`) and starts a new slice. The common path costs one
/// `now()` call and no allocation.
///
/// ```
/// # use std::time::Duration;
/// # use gitaverse_kernel::{TimerSource, YieldEvery};
/// # async fn work(clock: &dyn TimerSource, items: &[u32]) {
/// let mut slicer = YieldEvery::new(Duration::from_millis(8), clock);
/// for _item in items {
///     // ... work ...
///     slicer.tick().await;
/// }
/// # }
/// ```
pub struct YieldEvery<'c> {
    budget: Duration,
    clock: &'c dyn TimerSource,
    slice_start: Duration,
}

impl<'c> YieldEvery<'c> {
    /// A slicer with `budget` per slice, measured on `clock`.
    pub fn new(budget: Duration, clock: &'c dyn TimerSource) -> Self {
        Self {
            budget,
            clock,
            slice_start: clock.now(),
        }
    }

    /// Yields when the current slice is used up; returns whether it yielded.
    pub async fn tick(&mut self) -> bool {
        if self.clock.now().saturating_sub(self.slice_start) < self.budget {
            return false;
        }
        futures_lite::future::yield_now().await;
        self.slice_start = self.clock.now();
        true
    }
}

impl fmt::Debug for YieldEvery<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("YieldEvery")
            .field("budget", &self.budget)
            .field("slice_start", &self.slice_start)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{ManualClock, poll_once};
    use std::task::Poll;

    #[test]
    fn returns_without_yielding_within_the_budget() {
        let clock = ManualClock::new();
        let mut slicer = YieldEvery::new(Duration::from_millis(8), &clock);
        clock.spend(7);
        let mut tick = Box::pin(slicer.tick());
        assert_eq!(poll_once(&mut tick), Poll::Ready(false));
        assert_eq!(clock.pending_timers(), 0);
    }

    #[test]
    fn yields_once_the_budget_is_spent_then_starts_a_new_slice() {
        let clock = ManualClock::new();
        let mut slicer = YieldEvery::new(Duration::from_millis(8), &clock);
        clock.spend(8);
        {
            let mut tick = Box::pin(slicer.tick());
            assert_eq!(poll_once(&mut tick), Poll::Pending);
            assert_eq!(poll_once(&mut tick), Poll::Ready(true));
        }
        assert_eq!(poll_once(&mut Box::pin(slicer.tick())), Poll::Ready(false));
        clock.spend(8);
        assert_eq!(poll_once(&mut Box::pin(slicer.tick())), Poll::Pending);
    }

    #[test]
    fn a_long_loop_yields_roughly_once_per_budget() {
        let clock = ManualClock::new();
        let mut slicer = YieldEvery::new(Duration::from_millis(8), &clock);
        let yields = smol::block_on(async {
            let mut yields = 0;
            for _ in 0..100 {
                clock.spend(1); // 1 ms of work per item
                if slicer.tick().await {
                    yields += 1;
                }
            }
            yields
        });
        assert_eq!(yields, 12);
    }

    #[test]
    fn budget_0_yields_on_every_tick() {
        let clock = ManualClock::new();
        let mut slicer = YieldEvery::new(Duration::ZERO, &clock);
        assert_eq!(poll_once(&mut Box::pin(slicer.tick())), Poll::Pending);
        assert!(smol::block_on(slicer.tick()));
    }
}
