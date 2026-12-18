//! The slots: a freed permit goes to the first in line, never back to the caller that freed it;
//! callers are served in the order they asked; a caller that gives up its turn passes on a
//! permit handed to it; and a kept call holds its permit until it ends, its end reaching the
//! first in line.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use async_lock::Semaphore;
use futures_lite::future::{block_on, poll_once};

use super::*;

/// A waker that counts its wakes.
#[derive(Default)]
struct Count(AtomicUsize);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Count {
    fn wakes(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// Polls `acquire` once with `waker`.
fn poll_with(acquire: &mut Acquire, waker: &Waker) -> Option<Permit> {
    match Pin::new(acquire).poll(&mut Context::from_waker(waker)) {
        Poll::Ready(permit) => Some(permit),
        Poll::Pending => None,
    }
}

#[test]
fn free_permits_are_taken_at_once_and_a_freed_one_is_free_again() {
    let slots = Slots::new(2);
    let a = block_on(slots.acquire());
    let b = block_on(slots.acquire());
    assert_eq!(slots.free(), 0);
    drop(a);
    assert_eq!(slots.free(), 1);
    drop(b);
    assert_eq!(slots.free(), 2);
}

#[test]
fn a_freed_permit_goes_to_the_first_in_line_and_not_back_to_who_freed_it() {
    let slots = Slots::new(1);
    // A large scan holds the only permit; a small scan waits for it.
    let large = block_on(slots.acquire());
    let mut small = slots.acquire();
    assert!(block_on(poll_once(&mut small)).is_none());
    // The large scan frees its permit and asks again at once, as reading ahead does.
    drop(large);
    let mut large_again = slots.acquire();
    assert!(
        block_on(poll_once(&mut large_again)).is_none(),
        "the permit was handed to the small scan"
    );
    let small = block_on(poll_once(&mut small)).expect("the small scan's turn");
    drop(small);
    assert!(block_on(poll_once(&mut large_again)).is_some());
}

#[test]
fn callers_are_served_in_the_order_they_asked() {
    let slots = Slots::new(1);
    let mut held = Some(block_on(slots.acquire()));
    let mut line: Vec<Acquire> = (0..4).map(|_| slots.acquire()).collect();
    for acquire in &mut line {
        assert!(block_on(poll_once(acquire)).is_none());
    }
    let mut served = Vec::new();
    for _ in 0..line.len() {
        drop(held.take());
        for (i, acquire) in line.iter_mut().enumerate() {
            if served.contains(&i) {
                continue;
            }
            if let Some(permit) = block_on(poll_once(acquire)) {
                assert!(held.is_none(), "one permit, one caller served");
                held = Some(permit);
                served.push(i);
            }
        }
    }
    assert_eq!(served, [0, 1, 2, 3]);
}

#[test]
fn a_caller_that_gives_up_its_turn_passes_a_permit_handed_to_it_on() {
    let slots = Slots::new(1);
    let held = block_on(slots.acquire());
    let mut first = slots.acquire();
    let mut second = slots.acquire();
    assert!(block_on(poll_once(&mut first)).is_none());
    let count = Arc::new(Count::default());
    let waker = Waker::from(Arc::clone(&count));
    assert!(poll_with(&mut second, &waker).is_none());
    // The permit is handed to the first caller, which gives up before it takes it.
    drop(held);
    drop(first);
    assert_eq!(count.wakes(), 1, "the second caller was woken");
    assert!(poll_with(&mut second, &waker).is_some());
    // A caller that gives up while it waits only leaves the line.
    let held = block_on(slots.acquire());
    let mut gone = slots.acquire();
    assert!(block_on(poll_once(&mut gone)).is_none());
    drop(gone);
    drop(held);
    assert_eq!(slots.free(), 1);
}

#[test]
fn a_kept_call_holds_its_permit_until_it_ends_and_its_end_reaches_the_first_in_line() {
    let slots = Slots::new(1);
    // A read whose caller stopped waiting: it ends when the gate opens (its system call
    // returns).
    let gate = Arc::new(Semaphore::new(0));
    let permit = block_on(slots.acquire());
    let call_gate = Arc::clone(&gate);
    slots.keep(Box::pin(async move {
        let _opened = call_gate.acquire().await;
        drop(permit);
    }));
    assert_eq!(slots.kept(), 1);
    // A new scan asks for a permit: none is free while the call runs.
    let count = Arc::new(Count::default());
    let waker = Waker::from(Arc::clone(&count));
    let mut next = slots.acquire();
    assert!(poll_with(&mut next, &waker).is_none());
    assert!(poll_with(&mut next, &waker).is_none());
    assert_eq!(slots.free(), 0);
    // The call ends: the first in line is woken and, polled, finishes it and takes its permit.
    gate.add_permits(1);
    assert_eq!(count.wakes(), 1);
    assert!(poll_with(&mut next, &waker).is_some());
    assert_eq!(slots.kept(), 0);
}

#[test]
fn a_kept_call_that_ended_while_no_one_waited_frees_its_permit_for_the_next_caller() {
    let slots = Slots::new(2);
    let gate = Arc::new(Semaphore::new(0));
    for _ in 0..2 {
        let permit = block_on(slots.acquire());
        let call_gate = Arc::clone(&gate);
        slots.keep(Box::pin(async move {
            let _opened = call_gate.acquire().await;
            drop(permit);
        }));
    }
    gate.add_permits(2);
    // No one polled the calls since they ended: the next callers finish them.
    assert_eq!(slots.kept(), 2);
    let a = block_on(slots.acquire());
    let b = block_on(slots.acquire());
    assert_eq!(slots.kept(), 0);
    drop((a, b));
    assert_eq!(slots.free(), 2);
}

#[test]
fn a_kept_call_that_ends_at_once_frees_its_permit_at_once() {
    let slots = Slots::new(1);
    let permit = block_on(slots.acquire());
    slots.keep(Box::pin(async move { drop(permit) }));
    assert_eq!(slots.kept(), 0);
    assert_eq!(slots.free(), 1);
}
