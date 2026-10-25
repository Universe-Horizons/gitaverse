//! Internal synchronisation helpers: poison-tolerant locking and a waker fan-out used by the
//! futures that several tasks may poll (single-flight calls, result streams).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Wake, Waker};

/// Locks `mutex`, recovering the data if a panicking thread poisoned it. The kernel's critical
/// sections never leave data half-updated across a call that can panic.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A set of wakers, itself usable as a waker that wakes every member. A shared inner future is
/// polled with this waker, so whichever task polled it last does not have to stay around for
/// the others to be woken.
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
