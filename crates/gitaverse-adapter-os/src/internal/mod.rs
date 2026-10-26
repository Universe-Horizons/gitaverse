//! Helpers shared by the adapters (port of `src/internal`).

pub(crate) mod errors;
pub(crate) mod ignore;
pub(crate) mod scope;
#[cfg(test)]
pub(crate) mod test_logs;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks `m`, ignoring poisoning: the guarded state stays consistent because no code path
/// panics while holding these locks.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `f` with `dispatch` as the thread's default `tracing` dispatcher, so records of work
/// done on adapter threads (watcher dispatch, writer threads) reach the subscriber of the code
/// that started it.
pub(crate) fn with_dispatch<T>(dispatch: &tracing::Dispatch, f: impl FnOnce() -> T) -> T {
    tracing::dispatcher::with_default(dispatch, f)
}

/// The current thread's default `tracing` dispatcher.
pub(crate) fn current_dispatch() -> tracing::Dispatch {
    tracing::dispatcher::get_default(Clone::clone)
}
