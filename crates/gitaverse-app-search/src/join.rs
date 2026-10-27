//! `Promise.all` over futures of one type (futures-lite has no `join_all`).

use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use futures_lite::future::poll_fn;

/// A future and, once it finished, its output.
type Slot<F> = (Pin<Box<F>>, Option<<F as Future>::Output>);

/// Polls every future concurrently and returns their outputs in input order.
pub(crate) async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut slots: Vec<Slot<F>> = futures.into_iter().map(|f| (Box::pin(f), None)).collect();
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

#[cfg(test)]
mod tests {
    use futures_lite::future::{block_on, yield_now};

    use super::*;

    #[test]
    fn returns_outputs_in_input_order() {
        let futures: Vec<_> = (0..4u32)
            .map(|i| async move {
                for _ in 0..(4 - i) {
                    yield_now().await;
                }
                i
            })
            .collect();
        assert_eq!(block_on(join_all(futures)), [0, 1, 2, 3]);
        assert!(block_on(join_all(Vec::<std::future::Ready<u8>>::new())).is_empty());
    }
}
