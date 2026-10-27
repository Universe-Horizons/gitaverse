//! Shared test support: an executor driven by the test thread with the host-style [`Spawner`],
//! the fake services and rigs of `src/__fixtures__`, and small helpers.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test support: each test file uses part of it; broken setups fail loudly"
)]

pub mod fake_services;
pub mod rig;
pub mod unit_rig;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_api::{ErrorDto, Spawner};
use gitaverse_testing::{EventuallyOptions, eventually as poll};

/// Runs `test` on an executor driven by the test thread, so every task the server and clients
/// spawn runs on this thread.
pub fn run<F, Fut>(test: F) -> Fut::Output
where
    F: FnOnce(Spawner) -> Fut,
    Fut: Future,
{
    let ex = Arc::new(smol::Executor::new());
    let spawner: Spawner = {
        let ex = Arc::clone(&ex);
        Arc::new(move |fut| ex.spawn(fut).detach())
    };
    let fut = test(spawner);
    smol::block_on(ex.run(fut))
}

/// Polls `pred` (real time, up to 10 s) until it holds; an assertion inside counts as "not
/// yet" (TS `eventually`).
pub async fn eventually(pred: impl FnMut() -> bool) {
    poll(
        pred,
        EventuallyOptions {
            timeout: Duration::from_secs(10),
            ..EventuallyOptions::default()
        },
    )
    .await;
}

/// Unwraps a result in a test (TS `must`).
#[track_caller]
pub fn must<T>(r: Result<T, ErrorDto>) -> T {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code, e.message.fallback))
}

/// The error code of a failed result, as the TS string (TS `codeOf`).
#[track_caller]
pub fn code<T: std::fmt::Debug>(r: Result<T, ErrorDto>) -> String {
    match r {
        Ok(v) => panic!("expected an error, got {v:?}"),
        Err(e) => e.code.as_str().to_owned(),
    }
}

/// A 40-character id made of `c` (TS `oid`).
pub fn oid(c: char) -> String {
    std::iter::repeat_n(c, 40).collect()
}

/// TS `toMatchObject`: every member of `expected` is in `actual` (objects recursively, arrays
/// element by element with the same length, anything else equal).
pub fn matches_object(actual: &serde_json::Value, expected: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => e
            .iter()
            .all(|(k, ev)| a.get(k).is_some_and(|av| matches_object(av, ev))),
        (Value::Array(a), Value::Array(e)) => {
            a.len() == e.len() && a.iter().zip(e).all(|(av, ev)| matches_object(av, ev))
        }
        _ => actual == expected,
    }
}

/// Asserts [`matches_object`] with both values in the message.
#[track_caller]
pub fn assert_matches(actual: &serde_json::Value, expected: &serde_json::Value) {
    assert!(
        matches_object(actual, expected),
        "{actual:#} does not match {expected:#}"
    );
}

/// The JSON form of a value.
pub fn to_json<T: serde::Serialize>(v: &T) -> serde_json::Value {
    serde_json::to_value(v).expect("JSON")
}

/// Lets spawned tasks and in-process deliveries run (several hops; TS `flush`).
pub async fn flush() {
    for _ in 0..64 {
        futures_lite::future::yield_now().await;
    }
}
