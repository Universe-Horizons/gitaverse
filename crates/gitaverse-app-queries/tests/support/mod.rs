//! Helpers shared by the integration tests of this crate.

#![allow(dead_code, reason = "each test file uses a subset")]

use std::future::Future;

use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result};

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// Options whose token is already cancelled.
pub(crate) fn cancelled() -> CallOptions {
    let c = CancellationToken::new();
    c.cancel();
    CallOptions::with_cancel(c)
}

/// The error code of a failed result (panics on success).
pub(crate) fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected an error").code()
}

/// Runs a test body to completion.
pub(crate) fn run<F: Future<Output = ()>>(f: F) {
    smol::block_on(f);
}

/// Yields until `flag` is set (a gate a test opens).
pub(crate) async fn wait_for(flag: &std::sync::atomic::AtomicBool) {
    while !flag.load(std::sync::atomic::Ordering::SeqCst) {
        futures_lite::future::yield_now().await;
    }
}
