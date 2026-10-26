//! Waiting on a timer source, or in real time when a fake has no clock (port of
//! `internal/flush.ts`). Runtime-agnostic: a real-time wait sleeps on a helper thread.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_kernel::{BoxFuture, TimerSource};

use super::latch::Latch;

/// Waits `delay` of real time without blocking the executor (a helper thread sleeps).
pub(crate) fn real_sleep(delay: Duration) -> impl Future<Output = ()> + Send + 'static {
    let (tx, rx) = async_channel::bounded::<()>(1);
    if delay.is_zero() {
        let _ = tx.try_send(());
    } else {
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let _ = tx.try_send(());
        });
    }
    async move {
        let _ = rx.recv().await;
    }
}

/// Waits `delay` on `timers` (a `FakeClock` in most tests) or, without one, in real time.
/// Dropping the future cancels the timer.
pub(crate) fn sleep(
    timers: Option<&Arc<dyn TimerSource>>,
    delay: Duration,
) -> BoxFuture<'static, ()> {
    match timers {
        None => Box::pin(real_sleep(delay)),
        Some(timers) => {
            let latch: Arc<Latch<()>> = Latch::new();
            let fired = Arc::clone(&latch);
            let timer = timers.set_timeout(
                delay,
                Box::new(move || {
                    fired.set(());
                }),
            );
            let wait = latch.wait();
            Box::pin(async move {
                let _timer = timer;
                wait.await;
            })
        }
    }
}
