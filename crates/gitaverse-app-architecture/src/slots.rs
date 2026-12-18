//! [`Slots`]: the calls of the file system that every scan and quick summary make at once,
//! counted by permits ([`READ_SLOTS`](crate::walk::READ_SLOTS) reads,
//! [`META_SLOTS`](crate::walk::META_SLOTS) stats and listings).
//!
//! Two rules make the count hold across scans:
//!
//! - **First come, first served.** A permit freed while others wait goes to the one that asked
//!   first, and no one takes a free permit ahead of those waiting. A scan asks for one permit at
//!   a time, so two scans that read at once share the permits about evenly: a small scan started
//!   beside a large one starts its reads within a turn, instead of waiting until the large one's
//!   reading ends.
//! - **A call keeps its permit until it ends.** The file system's calls run on threads of the
//!   blocking pool, and a call whose caller stopped waiting (Stop) goes on until the system call
//!   returns, holding its thread and its descriptor: a download from a cloud drive takes seconds.
//!   Such a call is kept here with its permit ([`Slots::keep`]) and ends on its own; the callers
//!   waiting for a permit poll it, so a freed permit is never lost. Stop and Refresh, as often as
//!   they come, never have more calls in flight than there are permits.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};

use gitaverse_kernel::BoxFuture;

/// See the module documentation.
pub(crate) struct Slots {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    /// The calls kept after their callers stopped waiting, each holding its permit.
    kept: Mutex<Vec<BoxFuture<'static, ()>>>,
}

#[derive(Default)]
struct State {
    /// The permits no one holds.
    free: usize,
    /// The callers waiting for a permit, the first to ask first: their tickets and wakers.
    waiting: VecDeque<(u64, Waker)>,
    /// The tickets a freed permit was handed to and that have not taken it yet.
    handed: Vec<u64>,
    /// The next ticket.
    next: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Slots {
    /// Slots with `permits` permits.
    pub(crate) fn new(permits: usize) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    free: permits,
                    ..State::default()
                }),
                kept: Mutex::new(Vec::new()),
            }),
        }
    }

    /// A permit, once one is free and every caller that asked before has one. Dropping the
    /// future before it is ready gives up its turn (and a permit already handed to it goes to
    /// the next in line).
    pub(crate) fn acquire(&self) -> Acquire {
        Acquire {
            shared: Arc::clone(&self.shared),
            ticket: None,
        }
    }

    /// Keeps `call`, which holds a permit, until it ends; it is polled at once and then by the
    /// callers that wait for a permit. For a call whose caller stopped waiting (see the module
    /// documentation).
    pub(crate) fn keep(&self, call: BoxFuture<'static, ()>) {
        lock(&self.shared.kept).push(call);
        self.shared.drive_kept();
    }

    /// How many calls are kept and not yet ended.
    #[cfg(test)]
    pub(crate) fn kept(&self) -> usize {
        lock(&self.shared.kept).len()
    }

    /// How many permits no one holds.
    #[cfg(test)]
    pub(crate) fn free(&self) -> usize {
        lock(&self.shared.state).free
    }
}

impl Shared {
    /// Frees a permit: it goes to the first caller waiting, else it is free.
    fn release(&self) {
        let woken = {
            let mut state = lock(&self.state);
            if let Some((ticket, waker)) = state.waiting.pop_front() {
                state.handed.push(ticket);
                Some(waker)
            } else {
                state.free += 1;
                None
            }
        };
        // Outside the lock: a waker may poll at once.
        if let Some(waker) = woken {
            waker.wake();
        }
    }

    /// Polls every kept call once; a call that ended frees its permit. Each is polled with a
    /// waker of its own ([`Nudge`]), so whoever polled last, its progress reaches a caller that
    /// waits.
    fn drive_kept(self: &Arc<Self>) {
        let mut calls = std::mem::take(&mut *lock(&self.kept));
        if calls.is_empty() {
            return;
        }
        let waker = Waker::from(Arc::new(Nudge(Arc::downgrade(self))));
        let mut cx = Context::from_waker(&waker);
        // Outside the lock: a call that ends frees its permit, which may wake a caller.
        calls.retain_mut(|call| call.as_mut().poll(&mut cx).is_pending());
        lock(&self.kept).append(&mut calls);
    }

    /// A kept call can make progress: the first caller waiting polls the kept calls.
    fn nudge(&self) {
        let first = lock(&self.state).waiting.front().map(|(_, w)| w.clone());
        if let Some(waker) = first {
            waker.wake();
        }
    }
}

/// The waker of the kept calls: wakes the first caller waiting for a permit.
struct Nudge(Weak<Shared>);

impl Wake for Nudge {
    fn wake(self: Arc<Self>) {
        if let Some(shared) = self.0.upgrade() {
            shared.nudge();
        }
    }
}

/// A permit of [`Slots`]; dropping it frees it.
pub(crate) struct Permit {
    // Weak: a kept call holds its permit, and the slots hold the kept calls.
    shared: Weak<Shared>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.release();
        }
    }
}

/// The future of [`Slots::acquire`].
pub(crate) struct Acquire {
    shared: Arc<Shared>,
    /// The caller's ticket once it waits.
    ticket: Option<u64>,
}

impl Acquire {
    /// The permit when it is this caller's; otherwise the caller waits in line with `waker`.
    fn take(&mut self, waker: &Waker) -> Option<Permit> {
        let mine = {
            let mut state = lock(&self.shared.state);
            match self.ticket {
                None if state.waiting.is_empty() && state.free > 0 => {
                    state.free -= 1;
                    true
                }
                None => {
                    let ticket = state.next;
                    state.next += 1;
                    state.waiting.push_back((ticket, waker.clone()));
                    self.ticket = Some(ticket);
                    false
                }
                Some(ticket) => {
                    if let Some(at) = state.handed.iter().position(|t| *t == ticket) {
                        state.handed.swap_remove(at);
                        self.ticket = None;
                        true
                    } else {
                        if let Some((_, w)) = state.waiting.iter_mut().find(|(t, _)| *t == ticket) {
                            w.clone_from(waker);
                        }
                        false
                    }
                }
            }
        };
        mine.then(|| Permit {
            shared: Arc::downgrade(&self.shared),
        })
    }
}

impl Future for Acquire {
    type Output = Permit;

    /// Takes the permit when it is this caller's, else waits in line; either way it polls the
    /// kept calls (after taking its place, so that a kept call's progress wakes the first in
    /// line, whoever that is): a kept call that ended frees its permit for the next in line.
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Permit> {
        let this = self.get_mut();
        let taken = this.take(cx.waker());
        this.shared.drive_kept();
        match taken {
            Some(permit) => Poll::Ready(permit),
            None => this.take(cx.waker()).map_or(Poll::Pending, Poll::Ready),
        }
    }
}

impl Drop for Acquire {
    fn drop(&mut self) {
        let Some(ticket) = self.ticket.take() else {
            return;
        };
        let (handed, next) = {
            let mut state = lock(&self.shared.state);
            if let Some(at) = state.handed.iter().position(|t| *t == ticket) {
                state.handed.swap_remove(at);
                (true, None)
            } else {
                let first = state.waiting.front().is_some_and(|(t, _)| *t == ticket);
                state.waiting.retain(|(t, _)| *t != ticket);
                // The first in line may have been told that a kept call can make progress:
                // the next in line hears it instead.
                let next = first
                    .then(|| state.waiting.front().map(|(_, w)| w.clone()))
                    .flatten();
                (false, next)
            }
        };
        // Outside the lock. A permit handed to this caller goes to the next in line.
        if handed {
            self.shared.release();
        }
        if let Some(waker) = next {
            waker.wake();
        }
    }
}

#[cfg(test)]
#[path = "slots_tests.rs"]
mod tests;
