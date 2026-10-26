//! Backoff and cancellable waiting on the injected clock, as every TS hosting client does
//! between attempts (`#backoff`, `#sleep`, `sleep` of `bitbucket-dc/src/util.ts`).

use std::time::Duration;

use futures_lite::future::or;
use gitaverse_kernel::{AppError, CancellationToken, Result, TimerSource, deferred};

/// The wait before retry number `attempt` (1-based): `base * factor^(attempt - 1)`, saturating,
/// and at most `cap` when given.
///
/// The TS clients use `factor` 2 and `cap` 4 s (GitHub, Gitea, GitLab, Azure), `factor` 2
/// without a cap (Bitbucket Data Center) and `factor` 4 (Bitbucket Cloud).
pub fn backoff(attempt: u32, base: Duration, factor: u32, cap: Option<Duration>) -> Duration {
    let exponent = attempt.saturating_sub(1);
    let multiplier = factor.checked_pow(exponent).unwrap_or(u32::MAX);
    let wait = base.saturating_mul(multiplier);
    cap.map_or(wait, |cap| wait.min(cap))
}

/// Waits `delay` on `clock` unless `cancel` fires first.
///
/// # Errors
///
/// The cancellation reason (`Cancelled`, or `Timeout` for a timeout token) when `cancel` is
/// cancelled before or during the wait; `Internal` when the clock drops the timer without
/// running it.
pub async fn sleep(
    clock: &dyn TimerSource,
    delay: Duration,
    cancel: &CancellationToken,
) -> Result<()> {
    cancel.check()?;
    let (resolver, fired) = deferred::<()>();
    let timer = clock.set_timeout(
        delay,
        Box::new(move || {
            resolver.resolve(());
        }),
    );
    let cancelled = cancel.cancelled();
    let result = or(
        async {
            fired.await.ok_or_else(|| {
                AppError::internal("the clock dropped a sleep timer without running it")
            })
        },
        async { Err(cancelled.await) },
    )
    .await;
    drop(timer);
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use futures_lite::future::{block_on, poll_once};
    use gitaverse_kernel::{ErrorCode, Release};
    use gitaverse_testing::FakeClock;

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn backoff_grows_by_the_factor_and_stops_at_the_cap() {
        let base = 250 * MS;
        let cap = Some(4000 * MS);
        let waits: Vec<_> = (1..=7).map(|a| backoff(a, base, 2, cap)).collect();
        assert_eq!(
            waits,
            [250, 500, 1000, 2000, 4000, 4000, 4000].map(|ms| ms * MS)
        );
        assert_eq!(backoff(3, 200 * MS, 4, None), 3200 * MS);
        assert_eq!(backoff(0, base, 2, None), base);
        assert_eq!(backoff(200, base, 2, None), base.saturating_mul(u32::MAX));
    }

    #[test]
    fn sleep_completes_when_the_clock_reaches_the_delay() {
        let clock = FakeClock::new();
        let cancel = CancellationToken::new();
        let mut fut = Box::pin(sleep(&clock, 100 * MS, &cancel));
        assert!(block_on(poll_once(&mut fut)).is_none());
        clock.advance(99 * MS);
        assert!(block_on(poll_once(&mut fut)).is_none());
        clock.advance(MS);
        assert!(matches!(block_on(poll_once(&mut fut)), Some(Ok(()))));
        assert_eq!(clock.pending_timers(), 0);
    }

    #[test]
    fn sleep_ends_with_the_cancellation_reason_and_releases_its_timer() {
        let clock = FakeClock::new();
        let cancel = CancellationToken::new();
        let mut fut = Box::pin(sleep(&clock, 100 * MS, &cancel));
        assert!(block_on(poll_once(&mut fut)).is_none());
        assert_eq!(clock.pending_timers(), 1);
        cancel.cancel();
        let err = block_on(fut).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Cancelled);
        assert_eq!(clock.pending_timers(), 0);
    }

    #[test]
    fn sleep_on_a_cancelled_token_fails_without_a_timer() {
        let clock = FakeClock::new();
        let cancel = CancellationToken::new();
        cancel.cancel_with(AppError::timeout(Duration::from_secs(1)));
        let err = block_on(sleep(&clock, 100 * MS, &cancel)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Timeout);
        assert_eq!(clock.pending_timers(), 0);
    }

    /// A clock that drops every callback without running it.
    struct DroppingClock(Arc<AtomicBool>);

    impl TimerSource for DroppingClock {
        fn now(&self) -> Duration {
            Duration::ZERO
        }

        fn set_timeout(&self, _delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
            drop(callback);
            self.0.store(true, Ordering::SeqCst);
            Release::noop()
        }
    }

    #[test]
    fn a_dropped_timer_is_an_internal_error_not_a_hang() {
        let called = Arc::new(AtomicBool::new(false));
        let clock = DroppingClock(Arc::clone(&called));
        let err = block_on(sleep(&clock, MS, &CancellationToken::new())).unwrap_err();
        assert!(called.load(Ordering::SeqCst));
        assert_eq!(err.code(), ErrorCode::Internal);
    }

    #[test]
    fn sleep_futures_are_send() {
        fn assert_send<T: Send>(_: &T) {}
        let clock = FakeClock::new();
        let cancel = CancellationToken::new();
        assert_send(&sleep(&clock, MS, &cancel));
    }
}
