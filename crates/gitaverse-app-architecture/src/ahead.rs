//! [`Ahead`]: several futures that run concurrently inside the one future that awaits them, their
//! outputs handed back in the order they were pushed.
//!
//! Nothing is spawned, so a scan that reads ahead stays a single `Send` future, and Stop stays
//! the caller's cancellation token: the pushed futures make progress only while the scan awaits
//! [`Ahead::next`], [`Ahead::next_filling`] or [`Ahead::beside`], and dropping the helper drops
//! the work still running (a call of the file system that must end first is kept by the
//! [`Slots`](crate::slots::Slots) it holds a permit of).

use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll};

use futures_lite::future::poll_fn;
use gitaverse_kernel::BoxFuture;

/// One pushed future: still running, or done with its output.
enum Slot<'a, T> {
    Running(BoxFuture<'a, T>),
    Done(T),
}

/// See the module documentation.
pub(crate) struct Ahead<'a, T> {
    slots: VecDeque<Slot<'a, T>>,
}

impl<'a, T> Ahead<'a, T> {
    /// A helper with nothing pushed.
    pub(crate) fn new() -> Self {
        Self {
            slots: VecDeque::new(),
        }
    }

    /// How many pushed futures have not been taken yet, running or done.
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// True when every pushed future has been taken.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Adds `work` after every future pushed before it. It first runs at the next poll of
    /// [`next`](Self::next) or [`beside`](Self::beside).
    pub(crate) fn push(&mut self, work: BoxFuture<'a, T>) {
        self.slots.push_back(Slot::Running(work));
    }

    /// Polls every running future once and keeps the outputs of those that finished, so every
    /// pushed future makes progress whichever one the caller waits for.
    fn poll_running(&mut self, cx: &mut Context<'_>) {
        for slot in &mut self.slots {
            if let Slot::Running(work) = slot
                && let Poll::Ready(value) = work.as_mut().poll(cx)
            {
                *slot = Slot::Done(value);
            }
        }
    }

    /// The output of the first future pushed and not yet taken, once it is done; `None` when
    /// nothing is left. The futures behind it run meanwhile.
    pub(crate) async fn next(&mut self) -> Option<T> {
        poll_fn(|cx| {
            self.poll_running(cx);
            match self.slots.pop_front() {
                None => Poll::Ready(None),
                Some(Slot::Done(value)) => Poll::Ready(Some(value)),
                Some(running) => {
                    self.slots.push_front(running);
                    Poll::Pending
                }
            }
        })
        .await
    }

    /// [`next`](Self::next), while `fill` pushes more work as it can: it is called with the
    /// helper before the pushed futures are polled, each time the task wakes, and answers
    /// `Pending` while it waits for something (a permit) that wakes the task when it comes, and
    /// `Ready` when it has nothing more to push for now. With nothing pushed and nothing to wait
    /// for, the answer is `None`.
    pub(crate) async fn next_filling(
        &mut self,
        mut fill: impl FnMut(&mut Self, &mut Context<'_>) -> Poll<()>,
    ) -> Option<T> {
        poll_fn(|cx| {
            let filling = fill(self, cx);
            self.poll_running(cx);
            match self.slots.pop_front() {
                None => filling.map(|()| None),
                Some(Slot::Done(value)) => Poll::Ready(Some(value)),
                Some(running) => {
                    self.slots.push_front(running);
                    Poll::Pending
                }
            }
        })
        .await
    }

    /// Awaits `other` while the pushed futures keep running; none of their outputs is taken.
    /// A call the caller makes out of order (another attempt at a file whose turn has come)
    /// goes through here, so that the pushed futures holding a permit it may need go on and
    /// free it.
    pub(crate) async fn beside<F: Future>(&mut self, other: F) -> F::Output {
        let mut other = pin!(other);
        poll_fn(|cx| {
            self.poll_running(cx);
            other.as_mut().poll(cx)
        })
        .await
    }
}

#[cfg(test)]
#[path = "ahead_tests.rs"]
mod tests;
