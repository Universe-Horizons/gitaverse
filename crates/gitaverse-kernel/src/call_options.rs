//! Cross-cutting call conventions: the options every async public method accepts, the boxed
//! future and stream aliases of object-safe port traits, and the minimal timer abstraction the
//! kernel needs. Port of `packages/kernel/src/call-options.ts`.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use futures_lite::Stream;
use serde::{Deserialize, Serialize};

use crate::cancel::CancellationToken;
use crate::release::Release;

/// The future type returned by the async methods of object-safe (port) traits.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The stream type returned by object-safe (port) traits.
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// Scheduling class, highest first (architecture.md §9.2). Ordered so that a smaller value is a
/// higher priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Priority {
    /// The user is waiting for the result.
    Interactive,
    /// The result is visible on screen.
    Visible,
    /// Background refresh.
    Background,
    /// Housekeeping (gc, prefetch).
    Maintenance,
}

/// Last parameter of every async public method (coding standards §9).
///
/// `Default` gives a fresh token that nobody else can cancel, no priority, no timeout and no
/// correlation id.
#[derive(Debug, Clone, Default)]
pub struct CallOptions {
    /// Cancellation of this call (the port of `AbortSignal`).
    pub cancel: CancellationToken,
    /// Scheduling class; `None` lets the callee choose.
    pub priority: Option<Priority>,
    /// Deadline of the call, measured on the callee's clock.
    pub timeout: Option<Duration>,
    /// Correlates logs and events of one user action.
    pub correlation_id: Option<String>,
}

impl CallOptions {
    /// Options carrying `cancel` and defaults otherwise.
    pub fn with_cancel(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            ..Self::default()
        }
    }
}

/// The clock surface the kernel depends on. `ClockPort` (ports) extends it; tests use a manual
/// clock.
///
/// Contract of [`now`](Self::now): it never decreases within a process, and its origin is
/// unspecified. Kernel consumers ([`YieldEvery`](crate::YieldEvery), cancellation deadlines,
/// graph time slicing) only subtract two readings. `ClockPort` fixes the origin to the Unix
/// epoch (a wall clock that adapters clamp so it never decreases), which satisfies this
/// contract; code that measures durations through a `ClockPort` uses its `monotonic()`.
pub trait TimerSource: Send + Sync {
    /// The current time: non-decreasing, unspecified origin (see the trait documentation).
    fn now(&self) -> Duration;

    /// Runs `callback` once after `delay` of this clock's time. Dropping the returned handle
    /// cancels the timer if it has not fired yet.
    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release;
}
