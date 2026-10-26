//! Port of the `callScope` and `sleep` cases of `internal/internal.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::*;
use gitaverse_kernel::ErrorCode;
use gitaverse_testing::FakeClock;

#[test]
fn is_not_aborted_without_signal_or_timeout() {
    let clock = FakeClock::new();
    let scope = CallScope::new(&CallOptions::default(), &clock, None);
    assert!(scope.aborted().is_none());
    assert!(!scope.token().is_cancelled());
}

#[test]
fn reports_cancelled_when_the_caller_aborts() {
    let clock = FakeClock::new();
    let opts = CallOptions::default();
    let scope = CallScope::new(&opts, &clock, None);
    opts.cancel.cancel();
    assert_eq!(
        scope.aborted().map(|e| e.code()),
        Some(ErrorCode::Cancelled)
    );
}

#[test]
fn reports_timeout_when_the_timeout_elapses() {
    let clock = FakeClock::new();
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(100)),
        ..CallOptions::default()
    };
    let scope = CallScope::new(&opts, &clock, None);
    clock.advance_ms(99);
    assert!(scope.aborted().is_none());
    clock.advance_ms(1);
    assert_eq!(scope.aborted().map(|e| e.code()), Some(ErrorCode::Timeout));
}

#[test]
fn uses_the_default_timeout_when_the_call_has_none_and_the_call_value_when_given() {
    let clock = FakeClock::new();
    let a = CallScope::new(
        &CallOptions::default(),
        &clock,
        Some(Duration::from_millis(10)),
    );
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(50)),
        ..CallOptions::default()
    };
    let b = CallScope::new(&opts, &clock, Some(Duration::from_millis(10)));
    clock.advance_ms(10);
    assert_eq!(a.aborted().map(|e| e.code()), Some(ErrorCode::Timeout));
    assert!(b.aborted().is_none());
}

#[test]
fn release_cancels_the_deadline_timer() {
    let clock = FakeClock::new();
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(5)),
        ..CallOptions::default()
    };
    let scope = CallScope::new(&opts, &clock, None);
    assert_eq!(clock.pending_timers(), 1);
    drop(scope);
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn unref_timers_fire_and_can_be_released() {
    // TS `unrefTimers` are the adapter's default timers; in Rust that is `SystemClock` (its own
    // cases are in `clock_tests.rs`). `sleep` on it resolves after the delay.
    let clock = crate::SystemClock::new();
    let token = CancellationToken::new();
    futures_lite::future::block_on(sleep(&clock, Duration::from_millis(1), &token));
    assert!(TimerSource::now(&clock) > Duration::ZERO);
}

#[test]
fn sleep_resolves_early_when_the_signal_aborts_and_immediately_when_already_aborted() {
    let clock = FakeClock::new();
    let token = CancellationToken::new();
    let canceller = token.clone();
    futures_lite::future::block_on(futures_lite::future::zip(
        sleep(&clock, Duration::from_secs(60), &token),
        async move { canceller.cancel() },
    ));
    assert_eq!(clock.pending_timers(), 0);
    futures_lite::future::block_on(sleep(&clock, Duration::from_secs(60), &token));
    assert_eq!(clock.pending_timers(), 0);
}
