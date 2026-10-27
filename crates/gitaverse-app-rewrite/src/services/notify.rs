//! A coalescing wake-up flag for the watch loops (`OperationStateService::watch`,
//! `ConflictPreventionService::attach`): event listeners and timer callbacks set it, the loop
//! the host runs waits for it. Rust form of the TS `void read()` calls (libraries never spawn,
//! rust-coding-standards.md §13.2).

use std::future::poll_fn;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};

#[derive(Debug, Default)]
struct State {
    pending: bool,
    closed: bool,
    wakers: Vec<Waker>,
}

fn register(st: &mut State, waker: &Waker) {
    if !st.wakers.iter().any(|w| w.will_wake(waker)) {
        st.wakers.push(waker.clone());
    }
}

/// A flag that is set by `notify` and consumed by `wait`; `close` ends every wait.
#[derive(Debug, Default)]
pub(crate) struct Notify {
    state: Mutex<State>,
}

impl Notify {
    /// A flag that is already set (the watch reads once right away).
    pub(crate) fn pending() -> Self {
        Self {
            state: Mutex::new(State {
                pending: true,
                closed: false,
                wakers: Vec::new(),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the flag and wakes the waiters (no-op once closed).
    pub(crate) fn notify(&self) {
        let wakers = {
            let mut st = self.state();
            if st.closed {
                return;
            }
            st.pending = true;
            std::mem::take(&mut st.wakers)
        };
        wakers.into_iter().for_each(Waker::wake);
    }

    /// Closes the flag: every wait resolves with `false` from now on.
    pub(crate) fn close(&self) {
        let wakers = {
            let mut st = self.state();
            st.closed = true;
            std::mem::take(&mut st.wakers)
        };
        wakers.into_iter().for_each(Waker::wake);
    }

    /// Whether [`close`](Self::close) was called.
    pub(crate) fn is_closed(&self) -> bool {
        self.state().closed
    }

    /// Waits until the flag is set and clears it (`true`), or until closed (`false`).
    pub(crate) async fn wait(&self) -> bool {
        poll_fn(|cx| {
            let mut st = self.state();
            if st.closed {
                return Poll::Ready(false);
            }
            if st.pending {
                st.pending = false;
                return Poll::Ready(true);
            }
            register(&mut st, cx.waker());
            Poll::Pending
        })
        .await
    }

    /// Waits until the flag is set or closed, without clearing it.
    pub(crate) async fn peek(&self) {
        poll_fn(|cx| {
            let mut st = self.state();
            if st.closed || st.pending {
                return Poll::Ready(());
            }
            register(&mut st, cx.waker());
            Poll::Pending
        })
        .await;
    }
}
