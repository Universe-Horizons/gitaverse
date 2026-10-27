//! Test support of the remote services' integration tests: the unit-test world (port of
//! `remote/__fixtures__/world.ts`) and small helpers.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "each test binary uses a part of the shared test support"
)]

pub mod world;

use std::future::Future;

use gitaverse_kernel::{ErrorCode, Result};

/// Runs `fut` to completion on the current thread.
pub fn block<T>(fut: impl Future<Output = T>) -> T {
    smol::block_on(fut)
}

/// Yields `n` times so that futures polled together with this one make progress (TS
/// `await new Promise((r) => setTimeout(r, 5))`).
pub async fn settle(n: usize) {
    for _ in 0..n {
        futures_lite::future::yield_now().await;
    }
}

/// Unwraps an `Ok` (fails with the error code otherwise; TS `value`).
pub fn value<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!(
            "expected Ok, got {:?}: {} {:?}",
            e.code(),
            e.message().fallback,
            e.details()
        ),
    }
}

/// The error code of an `Err` (fails for `Ok`; TS `codeOf`).
pub fn code_of<T>(r: Result<T>) -> ErrorCode {
    match r {
        Ok(_) => panic!("expected Err, got Ok"),
        Err(e) => e.code(),
    }
}
