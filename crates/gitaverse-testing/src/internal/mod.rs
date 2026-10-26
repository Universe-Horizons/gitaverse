//! Helpers shared by the fakes (port of `src/internal`). Not part of the API.

pub(crate) mod bytes;
pub(crate) mod latch;
pub(crate) mod line_diff;
pub(crate) mod sha;
pub(crate) mod sleep;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks `mutex`, ignoring poisoning: a panicking test callback must not wedge a fake for the
/// assertions that follow it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
