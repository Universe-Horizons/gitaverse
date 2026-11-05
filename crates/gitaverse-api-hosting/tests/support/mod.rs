//! Test fixtures of the hosting group (TS `src/__fixtures__`): the fake hosting world and
//! provider factory, the loopback, random and credential fakes, the unit rig (real integration
//! services over the fake world, an in-memory session) and the real-git rig. Used only by this
//! crate's tests.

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
    clippy::type_complexity,
    reason = "test fixtures: each test file uses a subset; a broken fixture is a failed test"
)]

pub mod fake_hosting;
pub mod fakes;
pub mod rig;
pub mod unit_rig;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures_lite::future;
use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, Payload, Spawner};
use gitaverse_kernel::ErrorCode;
use gitaverse_testing::FakeClock;
use serde_json::Value;

pub use fake_hosting::*;
pub use fakes::*;

/// Runs `test` on an executor driven by the test thread, so every task the server, the client
/// and the OAuth flows spawn runs on this thread (and logs to a `RecordingLogger` installed
/// here).
pub fn run<F, Fut>(test: F) -> Fut::Output
where
    F: FnOnce(Spawner) -> Fut,
    Fut: Future,
{
    let ex = Arc::new(smol::Executor::new());
    let spawner = spawner_of(&ex);
    let fut = test(spawner);
    smol::block_on(ex.run(fut))
}

/// A spawner over `ex`.
pub fn spawner_of(ex: &Arc<smol::Executor<'static>>) -> Spawner {
    let ex = Arc::clone(ex);
    Arc::new(move |fut| ex.spawn(fut).detach())
}

/// Lets spawned tasks and in-process deliveries run (several hops; TS `flush`).
pub async fn flush() {
    for _ in 0..64 {
        future::yield_now().await;
    }
}

/// Waits until `f` holds (TS `eventually`), letting the other tasks run in between. Bounded
/// by time, not by a count of yields: work on another thread (the provider call) can take
/// longer than any fixed number of yields on a fast machine.
#[allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a test-only deadline on the wall clock: the awaited work runs on another thread, \
              outside the fake clock"
)]
pub async fn eventually(mut f: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut spins = 0_u32;
    while std::time::Instant::now() < deadline {
        if f() {
            return;
        }
        future::yield_now().await;
        spins += 1;
        if spins.is_multiple_of(1_000) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    panic!("the condition never held");
}

/// Advances the fake clock and lets what the timers resumed run.
pub async fn advance(clock: &FakeClock, ms: u64) {
    clock.advance_and_settle(Duration::from_millis(ms)).await;
    flush().await;
}

/// A wire reply (TS `Reply`): the result as JSON, or the error DTO.
pub type Reply = Result<Value, ErrorDto>;

/// Calls `method` with JSON `params` (any shape, as a TS client may send).
pub async fn call_json(client: &ApiClient, method: &str, params: Value) -> Reply {
    call_with(client, method, params, &ApiCallOptions::default()).await
}

/// Calls `method` with JSON `params` and call options.
pub async fn call_with(
    client: &ApiClient,
    method: &str,
    params: Value,
    opts: &ApiCallOptions,
) -> Reply {
    client
        .call_payload(method, Payload::Json(params), opts)
        .await
        .map(|p| p.to_json().expect("a JSON result"))
}

/// Unwraps a reply in a test (TS `must`).
pub fn must(r: Reply) -> Value {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code, e.message.fallback))
}

/// The error code of a failed reply (TS `code`/`codeOf`).
pub fn code(r: &Reply) -> ErrorCode {
    match r {
        Ok(v) => panic!("expected an error, got {v}"),
        Err(e) => e.code,
    }
}

/// `details.reason` of a failed reply.
pub fn reason(r: &Reply) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details.get("reason"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The numbers of the `items` of a page.
pub fn numbers(v: &Value) -> Vec<u64> {
    v["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| i["number"].as_u64().expect("number"))
        .collect()
}

/// Whether the JSON value `actual` contains everything of `expected` (TS `toMatchObject`):
/// objects may have more keys; arrays match element by element with the same length.
pub fn matches(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => e
            .iter()
            .all(|(k, v)| a.get(k).is_some_and(|x| matches(x, v))),
        (Value::Array(a), Value::Array(e)) => {
            a.len() == e.len() && a.iter().zip(e).all(|(x, y)| matches(x, y))
        }
        _ => actual == expected,
    }
}

/// Asserts [`matches`] with a readable failure.
#[track_caller]
pub fn assert_matches(actual: &Value, expected: &Value) {
    assert!(
        matches(actual, expected),
        "expected {actual:#} to match {expected:#}"
    );
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        if b[i] == b'%'
            && let Some(v) = b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

/// The query parameter `name` of `url` (TS `new URL(url).searchParams.get(name)`).
pub fn query_param(url: &str, name: &str) -> Option<String> {
    let (_, q) = url.split_once('?')?;
    let q = q.split('#').next().unwrap_or_default();
    q.split('&').find_map(|p| {
        let (k, v) = p.split_once('=').unwrap_or((p, ""));
        (percent_decode(k) == name).then(|| percent_decode(v))
    })
}

/// A JSON response of the fake HTTP client.
pub fn json_response(status: u16, body: &Value) -> gitaverse_testing::FakeHttpResponse {
    gitaverse_testing::FakeHttpResponse::status(status)
        .header("content-type", "application/json")
        .body(body.to_string())
}

/// A `POST url` route matcher.
pub fn post(url: &str) -> gitaverse_testing::HttpMatcher {
    gitaverse_testing::HttpMatcher::method(gitaverse_ports::HttpMethod::Post, url)
}
