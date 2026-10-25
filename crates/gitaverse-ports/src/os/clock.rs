//! Time port: the only source of time and timers outside adapters and tests (coding standards
//! §9). Port of `packages/ports/src/os/clock.ts`.

use std::time::Duration;

use gitaverse_kernel::{Release, TimerSource};

/// Wall clock, monotonic clock and timers.
///
/// The inherited [`TimerSource::now`] is the wall clock: the time since the Unix epoch, which
/// adapters clamp so it never decreases within a process. That is the kernel contract of
/// `now()` (non-decreasing, unspecified origin) with the origin fixed to the epoch, so kernel
/// consumers that subtract readings (budgets, `YieldEvery`, deadlines) work with any
/// `ClockPort`. Use `now()` for timestamps and [`monotonic`](Self::monotonic) for durations. Timer callbacks must not panic; dropping the
/// returned [`Release`] cancels a pending timer.
pub trait ClockPort: TimerSource {
    /// Monotonic time from an arbitrary origin, for measuring durations.
    fn monotonic(&self) -> Duration;

    /// Runs `callback` every `period` until the returned handle is released.
    fn set_interval(&self, period: Duration, callback: Box<dyn Fn() + Send + Sync>) -> Release;
}
