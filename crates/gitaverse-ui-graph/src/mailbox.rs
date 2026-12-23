//! Forwards the store's view hooks to the Universe on the foreground thread.
//!
//! `ViewHooks` may be called on any thread (an action that finishes on the background
//! executor scrolls the graph), while a GPUI view is only touched on the foreground. A hook
//! only queues its request here and wakes the view's foreground task, which drains the queue
//! (the same hand-off `gitaverse_ui_theme::StoreHandle` makes for store changes). Built on
//! `std` alone: a mutex-guarded queue and the waker of the one waiting task.

use std::future::poll_fn;
use std::sync::{Mutex, PoisonError};
use std::task::{Poll, Waker};

use gitaverse_ui_model::Selection;

/// A request of the store to the graph (TS `ViewHooks` members, plus the clipboard).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HookRequest {
    /// Bring the row of a commit or of the working changes into view (TS `scrollTo`).
    ScrollTo(Selection),
    /// Bring the star of what was picked on its own row into view; the rows stay where they are.
    ShowStar(Selection),
    /// Focus the commit search (TS `focusSearch`).
    FocusSearch,
    /// Write text to the clipboard (TS `navigator.clipboard.writeText`).
    CopyText(String),
}

#[derive(Default)]
struct Slot {
    queue: Vec<HookRequest>,
    waker: Option<Waker>,
    closed: bool,
}

/// A queue of [`HookRequest`]s with one waiting receiver.
#[derive(Default)]
pub(crate) struct Mailbox {
    slot: Mutex<Slot>,
}

impl std::fmt::Debug for Mailbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mailbox").finish_non_exhaustive()
    }
}

impl Mailbox {
    /// Queues `request` and wakes the receiver (from any thread).
    pub(crate) fn send(&self, request: HookRequest) {
        let waker = {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.closed {
                return;
            }
            slot.queue.push(request);
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Waits for requests and returns all queued ones; `None` once closed.
    pub(crate) async fn recv(&self) -> Option<Vec<HookRequest>> {
        poll_fn(|cx| {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.closed {
                return Poll::Ready(None);
            }
            if slot.queue.is_empty() {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(Some(std::mem::take(&mut slot.queue)))
            }
        })
        .await
    }

    /// Stops accepting requests and ends the receiver's wait.
    pub(crate) fn close(&self) {
        let waker = {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            slot.closed = true;
            slot.queue.clear();
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::task::{Context, Wake};

    use super::*;

    struct Count(std::sync::atomic::AtomicUsize);

    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn poll_once(mailbox: &Mailbox, waker: &Waker) -> Poll<Option<Vec<HookRequest>>> {
        let mut fut = std::pin::pin!(mailbox.recv());
        fut.as_mut().poll(&mut Context::from_waker(waker))
    }

    #[test]
    fn requests_wake_the_receiver_and_arrive_in_order() {
        let mailbox = Mailbox::default();
        let count = Arc::new(Count(std::sync::atomic::AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        assert_eq!(poll_once(&mailbox, &waker), Poll::Pending);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                mailbox.send(HookRequest::ScrollTo(Selection::Wip));
                mailbox.send(HookRequest::FocusSearch);
            });
        });
        assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            poll_once(&mailbox, &waker),
            Poll::Ready(Some(vec![
                HookRequest::ScrollTo(Selection::Wip),
                HookRequest::FocusSearch
            ]))
        );
    }

    #[test]
    fn closing_ends_the_wait_and_drops_later_requests() {
        let mailbox = Mailbox::default();
        let count = Arc::new(Count(std::sync::atomic::AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        assert_eq!(poll_once(&mailbox, &waker), Poll::Pending);
        mailbox.close();
        assert_eq!(count.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        mailbox.send(HookRequest::CopyText("abc".to_owned()));
        assert_eq!(poll_once(&mailbox, &waker), Poll::Ready(None));
    }
}
