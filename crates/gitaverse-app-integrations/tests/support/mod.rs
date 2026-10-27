//! Test fixtures of integration-core (TS `integrations/__fixtures__`): the fake hosting world
//! and provider factory, the scripted loopback listener, the deterministic random source, the
//! in-memory credential store, fake sessions and repositories, and the harness. Used only by
//! this crate's tests.

#![allow(
    dead_code,
    unused_imports,
    unreachable_pub,
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    clippy::new_without_default,
    clippy::len_without_is_empty,
    reason = "test fixtures: each test file uses a subset; a broken fixture is a failed test"
)]

pub mod fakes;
pub mod harness;
pub mod hosting;
pub mod repo;

use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

pub use fakes::*;
pub use harness::*;
pub use hosting::*;
pub use repo::*;

/// Runs a future to completion on the current thread.
pub fn block<T>(fut: impl Future<Output = T>) -> T {
    futures_lite::future::block_on(fut)
}

/// Polls `fut` once (TS: the promise runs until its next `await` on a timer).
pub fn poll<F: Future + Unpin>(fut: &mut F) -> Option<F::Output> {
    block(futures_lite::future::poll_fn(|cx| {
        Poll::Ready(match Pin::new(&mut *fut).poll(cx) {
            Poll::Ready(v) => Some(v),
            Poll::Pending => None,
        })
    }))
}

/// A flow driven step by step while fake time moves (TS: awaiting `clock.advance` runs the
/// promise's continuations between timers).
pub struct Driven<T> {
    fut: Option<gitaverse_kernel::BoxFuture<'static, T>>,
    done: Option<T>,
}

impl<T> Driven<T> {
    pub fn new(fut: gitaverse_kernel::BoxFuture<'static, T>) -> Self {
        let mut d = Self {
            fut: Some(fut),
            done: None,
        };
        d.poll();
        d
    }

    /// Polls once (no time passes).
    pub fn poll(&mut self) {
        if let Some(fut) = &mut self.fut
            && let Some(v) = poll(fut)
        {
            self.done = Some(v);
            self.fut = None;
        }
    }

    /// Advances `clock` by `ms`, driving the flow after every timer.
    pub fn advance(&mut self, clock: &gitaverse_testing::FakeClock, ms: u64) {
        let adv = clock.advance_and_settle(std::time::Duration::from_millis(ms));
        let mut adv = std::pin::pin!(adv);
        let fut = &mut self.fut;
        let done = &mut self.done;
        block(futures_lite::future::poll_fn(|cx| {
            if let Some(f) = fut.as_mut()
                && let Poll::Ready(v) = f.as_mut().poll(cx)
            {
                *done = Some(v);
                *fut = None;
            }
            adv.as_mut().poll(cx)
        }));
        self.poll();
    }

    pub fn is_done(&self) -> bool {
        self.done.is_some()
    }

    /// The result, driving the flow to its end without moving time.
    pub fn finish(mut self) -> T {
        if let Some(v) = self.done.take() {
            return v;
        }
        block(self.fut.take().expect("a pending flow"))
    }
}
