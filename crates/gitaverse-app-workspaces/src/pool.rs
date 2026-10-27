//! A bounded-concurrency map that stops starting work once a call is cancelled. Port of
//! `workspaces/internal/pool.ts`.

use std::any::Any;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::Poll;

use futures_lite::FutureExt;
use futures_lite::future::poll_fn;
use gitaverse_kernel::CancellationToken;

/// The outcome slot of one item: it ran, or it was never started because of a cancellation
/// (TS `{ ran: true, value } | { ran: false }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Slot<R> {
    /// The item ran and produced this value.
    Ran(R),
    /// The item was never started.
    NotRan,
}

impl<R> Slot<R> {
    /// Whether the item ran.
    #[cfg_attr(not(test), allow(dead_code, reason = "used by tests"))]
    pub(crate) fn ran(&self) -> bool {
        matches!(self, Self::Ran(_))
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A future and, once it finished, its output.
type JoinSlot<F> = (Pin<Box<F>>, Option<<F as Future>::Output>);

/// Polls every future concurrently and returns their outputs in input order.
pub(crate) async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut slots: Vec<JoinSlot<F>> = futures.into_iter().map(|f| (Box::pin(f), None)).collect();
    poll_fn(|cx| {
        let mut pending = false;
        for (fut, out) in &mut slots {
            if out.is_none() {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(v) => *out = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    slots.into_iter().filter_map(|(_, out)| out).collect()
}

struct PoolState<R> {
    next: usize,
    slots: Vec<Option<R>>,
    /// The first panic of `f`.
    failure: Option<Box<dyn Any + Send>>,
}

/// Runs `f` over `items` with at most `limit` calls in flight, starting items in order.
///
/// - Results keep the input order.
/// - After `cancel` fires no further item starts (their slot is [`Slot::NotRan`]); calls already
///   in flight finish on their own (they receive the same token through their own options).
/// - `f` should not panic; if it does, the remaining in-flight work is awaited, no new item
///   starts, and the first panic is resumed (TS re-threw the first exception).
pub(crate) async fn map_pool<'a, T, R, F, Fut>(
    items: &'a [T],
    limit: usize,
    f: F,
    cancel: Option<&CancellationToken>,
) -> Vec<Slot<R>>
where
    F: Fn(&'a T, usize) -> Fut,
    Fut: Future<Output = R>,
{
    let state = Mutex::new(PoolState {
        next: 0,
        slots: items.iter().map(|_| None).collect(),
        failure: None,
    });
    let worker = || async {
        loop {
            let (index, item) = {
                let mut s = lock(&state);
                if s.failure.is_some() || cancel.is_some_and(CancellationToken::is_cancelled) {
                    return;
                }
                let index = s.next;
                s.next += 1;
                match items.get(index) {
                    Some(item) => (index, item),
                    None => return,
                }
            };
            // Unit-of-work boundary (rust-coding-standards.md §5.6): a panicking item stops
            // new work, the other workers drain, then the panic is re-raised.
            match AssertUnwindSafe(f(item, index)).catch_unwind().await {
                Ok(value) => {
                    if let Some(slot) = lock(&state).slots.get_mut(index) {
                        *slot = Some(value);
                    }
                }
                Err(payload) => {
                    lock(&state).failure.get_or_insert(payload);
                    return;
                }
            }
        }
    };
    let workers = limit.max(1).min(items.len()).max(1);
    join_all((0..workers).map(|_| worker()).collect()).await;
    let state = state.into_inner().unwrap_or_else(PoisonError::into_inner);
    if let Some(payload) = state.failure {
        std::panic::resume_unwind(payload);
    }
    state
        .slots
        .into_iter()
        .map(|s| s.map_or(Slot::NotRan, Slot::Ran))
        .collect()
}

/// Clamps a requested concurrency into `1..=max`, falling back to `fallback` (TS numbers: a
/// fraction is floored, `NaN` and infinities fall back).
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the TS number arithmetic: the value is floored and clamped into 1..=max first"
)]
pub(crate) fn clamp_concurrency(requested: Option<f64>, fallback: usize, max: usize) -> usize {
    let v = requested.unwrap_or(fallback as f64);
    if !v.is_finite() {
        return fallback.min(max).max(1);
    }
    let floored = v.floor();
    if floored < 1.0 {
        1
    } else if floored >= max as f64 {
        max.max(1)
    } else {
        floored as usize
    }
}

/// [`clamp_concurrency`] of an optional integer option.
pub(crate) fn clamp_option(requested: Option<u32>, fallback: usize, max: usize) -> usize {
    clamp_concurrency(requested.map(f64::from), fallback, max)
}

/// The TS default upper bound of [`clamp_concurrency`].
pub(crate) const MAX_CONCURRENCY: usize = 16;

#[cfg(test)]
mod tests {
    //! Port of `workspaces/pool.test.ts`.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures_lite::future::{block_on, yield_now};
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn keeps_order_and_never_exceeds_the_limit() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max = Arc::new(AtomicUsize::new(0));
        let items = [1_usize, 2, 3, 4, 5, 6, 7];
        let slots = block_on(map_pool(
            &items,
            3,
            |n, _| {
                let (in_flight, max) = (Arc::clone(&in_flight), Arc::clone(&max));
                async move {
                    let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    max.fetch_max(now, Ordering::SeqCst);
                    for _ in 0..(5 - n % 3) {
                        yield_now().await;
                    }
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    n * 2
                }
            },
            None,
        ));
        assert!(max.load(Ordering::SeqCst) <= 3);
        let values: Vec<usize> = slots
            .into_iter()
            .map(|s| match s {
                Slot::Ran(v) => v,
                Slot::NotRan => usize::MAX,
            })
            .collect();
        assert_eq!(values, [2, 4, 6, 8, 10, 12, 14]);
    }

    #[test]
    fn stops_starting_items_after_an_abort() {
        let c = CancellationToken::new();
        let slots = block_on(map_pool(
            &[1, 2, 3, 4],
            1,
            |n, _| {
                if *n == 2 {
                    c.cancel();
                }
                std::future::ready(*n)
            },
            Some(&c),
        ));
        let ran: Vec<bool> = slots.iter().map(Slot::ran).collect();
        assert_eq!(ran, [true, true, false, false]);
    }

    #[test]
    fn handles_empty_input_and_rethrows_defects_after_draining() {
        let empty: [u8; 0] = [];
        assert!(block_on(map_pool(&empty, 4, |_, _| std::future::ready(1), None)).is_empty());
        let finished = Arc::new(AtomicUsize::new(0));
        let done = Arc::clone(&finished);
        let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
            block_on(map_pool(
                &[1, 2, 3],
                2,
                |n, _| {
                    let done = Arc::clone(&done);
                    let n = *n;
                    async move {
                        yield_now().await;
                        assert!(n != 1, "boom");
                        done.fetch_add(1, Ordering::SeqCst);
                        n
                    }
                },
                None,
            ))
        }));
        let payload = r.expect_err("the panic is resumed");
        assert_eq!(crate::errors::panic_text(payload.as_ref()), "boom");
        // Item 2 was in flight and drained; item 3 never started.
        assert_eq!(finished.load(Ordering::SeqCst), 1);
    }

    proptest! {
        #[test]
        fn property_every_item_runs_exactly_once_without_abort(
            items in prop::collection::vec(any::<i32>(), 0..=30),
            limit in 0_usize..=40,
        ) {
            let seen = Mutex::new(Vec::new());
            let slots = block_on(map_pool(
                &items,
                limit,
                |n, i| {
                    lock(&seen).push(i);
                    std::future::ready(*n)
                },
                None,
            ));
            let mut seen = lock(&seen).clone();
            seen.sort_unstable();
            prop_assert_eq!(seen, (0..items.len()).collect::<Vec<_>>());
            prop_assert!(slots.iter().all(Slot::ran));
        }
    }

    #[test]
    fn clamp_concurrency_cases() {
        assert_eq!(clamp_concurrency(None, 3, 16), 3);
        assert_eq!(clamp_concurrency(Some(0.0), 3, 16), 1);
        assert_eq!(clamp_concurrency(Some(99.0), 3, 16), 16);
        assert_eq!(clamp_concurrency(Some(f64::NAN), 4, 16), 4);
        assert_eq!(clamp_concurrency(Some(2.9), 4, 16), 2);
        assert_eq!(clamp_option(Some(7), 3, 16), 7);
    }
}
