//! The read-ahead helper: outputs come back in push order whatever order the work finishes in,
//! every pushed future runs from the first poll, an empty helper answers `None`, the work keeps
//! running beside another call, work is pushed while the first is awaited, and dropping the
//! helper drops the work still running.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;

use futures_lite::future::{pending, poll_once, yield_now};

use super::*;

/// Gives way `n` times, then answers `value`.
async fn after_yields<T>(n: usize, value: T) -> T {
    for _ in 0..n {
        yield_now().await;
    }
    value
}

#[test]
fn outputs_come_back_in_push_order_when_the_work_finishes_in_reverse() {
    let finished: Arc<Mutex<Vec<usize>>> = Arc::default();
    let mut ahead: Ahead<'_, usize> = Ahead::new();
    for k in 0..20 {
        let finished = Arc::clone(&finished);
        ahead.push(Box::pin(async move {
            let k = after_yields(20 - k, k).await;
            finished.lock().unwrap().push(k);
            k
        }));
    }
    assert_eq!(ahead.len(), 20);
    let mut out = Vec::new();
    smol::block_on(async {
        while let Some(k) = ahead.next().await {
            out.push(k);
        }
    });
    assert_eq!(out, (0..20).collect::<Vec<_>>());
    let finished = finished.lock().unwrap().clone();
    assert_eq!(
        finished,
        (0..20).rev().collect::<Vec<_>>(),
        "the last pushed finished first"
    );
    assert!(ahead.is_empty());
}

#[test]
fn every_pushed_future_starts_at_the_first_poll() {
    let started = Arc::new(AtomicUsize::new(0));
    let mut ahead: Ahead<'_, ()> = Ahead::new();
    for _ in 0..7 {
        let started = Arc::clone(&started);
        ahead.push(Box::pin(async move {
            started.fetch_add(1, Ordering::SeqCst);
            pending::<()>().await;
        }));
    }
    assert_eq!(
        started.load(Ordering::SeqCst),
        0,
        "nothing runs before a poll"
    );
    let first = smol::block_on(poll_once(ahead.next()));
    assert_eq!(first, None, "the first is still running");
    assert_eq!(started.load(Ordering::SeqCst), 7);
    assert_eq!(ahead.len(), 7);
}

#[test]
fn an_empty_helper_answers_none() {
    let mut ahead: Ahead<'_, u8> = Ahead::new();
    assert!(ahead.is_empty());
    assert_eq!(smol::block_on(ahead.next()), None);
}

#[test]
fn the_pushed_work_runs_beside_another_call_and_none_of_it_is_taken() {
    let mut ahead: Ahead<'_, usize> = Ahead::new();
    let done = Arc::new(AtomicUsize::new(0));
    for k in 0..3 {
        let done = Arc::clone(&done);
        ahead.push(Box::pin(async move {
            let k = after_yields(k, k).await;
            done.fetch_add(1, Ordering::SeqCst);
            k
        }));
    }
    // The other call waits until the pushed work is done, which it can only be if the helper
    // keeps polling it.
    let other = {
        let done = Arc::clone(&done);
        async move {
            while done.load(Ordering::SeqCst) < 3 {
                yield_now().await;
            }
            "other"
        }
    };
    assert_eq!(smol::block_on(ahead.beside(other)), "other");
    assert_eq!(ahead.len(), 3, "nothing was taken");
    let mut out = Vec::new();
    smol::block_on(async {
        while let Some(k) = ahead.next().await {
            out.push(k);
        }
    });
    assert_eq!(out, [0, 1, 2]);
}

/// Sets its flag when dropped.
struct Guard(Arc<AtomicBool>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn dropping_the_helper_drops_the_work_still_running() {
    let dropped = Arc::new(AtomicBool::new(false));
    let mut ahead: Ahead<'_, ()> = Ahead::new();
    let guard = Guard(Arc::clone(&dropped));
    ahead.push(Box::pin(async move {
        let _guard = guard;
        pending::<()>().await;
    }));
    assert_eq!(smol::block_on(poll_once(ahead.next())), None);
    assert!(!dropped.load(Ordering::SeqCst));
    drop(ahead);
    assert!(dropped.load(Ordering::SeqCst));
}

#[test]
fn work_is_pushed_while_the_first_is_awaited_and_a_fill_that_waits_keeps_it_waiting() {
    // The first future is slow; the fill pushes one more each time it is polled, up to 10, and
    // then waits until 30 are done before it says it has nothing more.
    let done = Arc::new(AtomicUsize::new(0));
    let mut ahead: Ahead<'_, usize> = Ahead::new();
    let mut pushed = 0_usize;
    let slow = {
        let done = Arc::clone(&done);
        async move {
            let k = after_yields(40, 0).await;
            done.fetch_add(1, Ordering::SeqCst);
            k
        }
    };
    ahead.push(Box::pin(slow));
    pushed += 1;
    let first = smol::block_on(ahead.next_filling(|ahead, cx| {
        while pushed < 30 {
            if pushed.is_multiple_of(10) && done.load(Ordering::SeqCst) + 1 < pushed {
                // Waits for the work pushed so far, as a fill waits for a permit.
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let done = Arc::clone(&done);
            let k = pushed;
            ahead.push(Box::pin(async move {
                let k = after_yields(1, k).await;
                done.fetch_add(1, Ordering::SeqCst);
                k
            }));
            pushed += 1;
        }
        Poll::Ready(())
    }));
    assert_eq!(first, Some(0));
    assert_eq!(pushed, 30, "the fill went on while the first was awaited");
    assert_eq!(ahead.len(), 29);
    // Nothing pushed and nothing to wait for: `None`.
    let mut empty: Ahead<'_, usize> = Ahead::new();
    assert_eq!(
        smol::block_on(empty.next_filling(|_, _| Poll::Ready(()))),
        None
    );
    // Nothing pushed but a fill that waits: still waiting.
    assert_eq!(
        smol::block_on(poll_once(empty.next_filling(|_, _| Poll::Pending))),
        None
    );
}
