//! The `sleep` case of `integrations/oauth.test.ts` (`sleep` is crate-internal; the other cases
//! are in `tests/oauth.rs`).

use std::sync::Arc;
use std::time::Duration;

use gitaverse_kernel::{CancellationToken, ErrorCode};
use gitaverse_testing::FakeClock;

use super::*;

#[test]
fn sleep_resolves_after_the_delay_and_is_cancellable() {
    let clock = FakeClock::new();
    let port: Arc<dyn ClockPort> = Arc::new(clock.clone());
    let cancel = CancellationToken::new();
    let mut p = Box::pin(sleep(&*port, Duration::from_millis(100), &cancel));
    assert!(futures_lite::future::block_on(futures_lite::future::poll_once(&mut p)).is_none());
    clock.advance(Duration::from_millis(100));
    assert!(futures_lite::future::block_on(p).is_ok());
    let mut q = Box::pin(sleep(&*port, Duration::from_millis(100), &cancel));
    assert!(futures_lite::future::block_on(futures_lite::future::poll_once(&mut q)).is_none());
    cancel.cancel();
    assert_eq!(
        futures_lite::future::block_on(q).unwrap_err().code(),
        ErrorCode::Cancelled
    );
    let r = futures_lite::future::block_on(sleep(&*port, Duration::from_millis(100), &cancel));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn js_numbers_and_form_detection() {
    assert!((js_number(" 12 ") - 12.0).abs() < f64::EPSILON);
    assert!((js_number("1e3") - 1000.0).abs() < f64::EPSILON);
    assert!((js_number("0x10") - 16.0).abs() < f64::EPSILON);
    assert!(js_number("").abs() < f64::EPSILON);
    assert!(js_number("inf").is_nan());
    assert!(js_number("12abc").is_nan());
    assert!(looks_form_encoded("access_token=x"));
    assert!(!looks_form_encoded("=x"));
    assert!(!looks_form_encoded("<html>"));
}
