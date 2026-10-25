//! Poison-tolerant locking and a waker fan-out: a shared state machine (an invocation driver,
//! a scheduler waiter) is polled by whichever handle is awaited, with a waker that wakes every
//! handle, so no task has to be spawned.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Wake, Waker};

/// Locks `mutex`, recovering the data if a panicking thread poisoned it. No critical section of
/// this crate leaves data half-updated across a call that can panic.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A fresh participant id for [`WakerSet::register`].
pub(crate) fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// A set of wakers, itself usable as a waker that wakes every member.
#[derive(Debug, Default)]
pub(crate) struct WakerSet {
    wakers: Mutex<Vec<(u64, Waker)>>,
}

impl WakerSet {
    /// Registers (or refreshes) the waker of participant `id`.
    pub(crate) fn register(&self, id: u64, waker: &Waker) {
        let mut wakers = lock(&self.wakers);
        if let Some(slot) = wakers.iter_mut().find(|(i, _)| *i == id) {
            if !slot.1.will_wake(waker) {
                slot.1.clone_from(waker);
            }
        } else {
            wakers.push((id, waker.clone()));
        }
    }

    /// Forgets participant `id`.
    pub(crate) fn remove(&self, id: u64) {
        lock(&self.wakers).retain(|(i, _)| *i != id);
    }

    /// Wakes every registered participant (they re-register when polled again).
    pub(crate) fn wake_all(&self) {
        let wakers = std::mem::take(&mut *lock(&self.wakers));
        for (_, waker) in wakers {
            waker.wake();
        }
    }

    /// A waker that wakes every participant.
    pub(crate) fn waker(self: &Arc<Self>) -> Waker {
        Waker::from(Arc::clone(self))
    }
}

impl Wake for WakerSet {
    fn wake(self: Arc<Self>) {
        self.wake_all();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wake_all();
    }
}
