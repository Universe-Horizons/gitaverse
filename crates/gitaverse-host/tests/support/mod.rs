//! Test support of the host (port of `src/__fixtures__`): the executor on the test thread,
//! calls typed by marker with JSON parameters, event recording, the fake host of the unit tests
//! (`fake_host`), the feature core of the end-to-end flows (`features`), the mocked hosting
//! network (`hosting_sim`) and the smart-HTTP git server (`http_git_server`). The helpers shared
//! with `gitaverse-cli` live in `gitaverse_host::test_support`.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test support: each test binary uses part of it; broken setups fail loudly"
)]

pub mod fake_host;
pub mod features;
pub mod hosting_sim;
pub mod http_git_server;

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_lite::future;
use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, Method, Spawner};
use gitaverse_kernel::ErrorCode;
use serde_json::Value;

/// Locks a test mutex (a poisoned one is still usable).
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `test` on an executor driven by the test thread: every task the core spawns (server,
/// clients, background loops) runs on this thread.
pub fn run<F, Fut>(test: F) -> Fut::Output
where
    F: FnOnce(Spawner) -> Fut,
    Fut: Future,
{
    gitaverse_testing::keep_tracing_interest();
    let ex = Arc::new(smol::Executor::new());
    let spawner: Spawner = {
        let ex = Arc::clone(&ex);
        Arc::new(move |fut| ex.spawn(fut).detach())
    };
    let fut = test(spawner);
    smol::block_on(ex.run(fut))
}

/// Lets queued tasks and in-process deliveries run (TS `flushMicrotasks`).
pub async fn settle() {
    for _ in 0..64 {
        future::yield_now().await;
    }
}

/// Sleeps on the real clock (TS `setTimeout` waits).
pub async fn sleep(ms: u64) {
    smol::Timer::after(Duration::from_millis(ms)).await;
}

/// Polls `check` until it holds or `timeout_ms` passes, letting tasks run in between (TS
/// `eventually`).
pub async fn eventually_within(timeout_ms: u64, mut check: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if check() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "condition never held within {timeout_ms} ms"
        );
        settle().await;
        sleep(5).await;
    }
}

/// [`eventually_within`] with the TS default of 5 s... raised to 15 s for real git.
pub async fn eventually(check: impl FnMut() -> bool) {
    eventually_within(15_000, check).await;
}

/// Calls `M` with parameters written as JSON (decoded into `M::Params`, so the typed path runs)
/// and answers the result as JSON.
pub async fn call<M: Method>(client: &ApiClient, params: Value) -> Result<Value, ErrorDto> {
    call_with::<M>(client, params, &ApiCallOptions::default()).await
}

/// [`call`] with options.
pub async fn call_with<M: Method>(
    client: &ApiClient,
    params: Value,
    opts: &ApiCallOptions,
) -> Result<Value, ErrorDto> {
    let p: M::Params = serde_json::from_value(params)
        .unwrap_or_else(|e| panic!("{}: parameters do not decode: {e}", M::NAME));
    client
        .call::<M>(p, opts)
        .await
        .map(|r| serde_json::to_value(r).expect("result as JSON"))
}

/// Unwraps an `Ok` of the client (TS `ok`).
pub fn ok<T>(r: Result<T, ErrorDto>) -> T {
    r.unwrap_or_else(|e| {
        panic!(
            "expected Ok, got {}: {} {:?}",
            e.code.as_str(),
            e.message.fallback,
            e.details
        )
    })
}

/// The error code of a failed result (TS `codeOf`).
pub fn code_of<T>(r: &Result<T, ErrorDto>) -> ErrorCode {
    match r {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.code,
    }
}

/// One received event (TS `Received`).
#[derive(Debug, Clone)]
pub struct Received {
    /// The event name.
    pub name: String,
    /// The payload as JSON.
    pub payload: Value,
}

/// Events a client received, in order.
pub type Events = Arc<Mutex<Vec<Received>>>;

/// Records every event of `client` whose name is in `names` (every event when empty).
pub fn record(client: &ApiClient, names: &[&str]) -> (Events, gitaverse_kernel::Release) {
    let events: Events = Arc::default();
    let into = Arc::clone(&events);
    let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    let release = client.on_any(move |e| {
        if names.is_empty() || names.contains(&e.name) {
            let payload = e.payload.to_json().unwrap_or(Value::Null);
            lock(&into).push(Received {
                name: e.name.clone(),
                payload,
            });
        }
    });
    (events, release)
}

/// The payloads of `name` among `events`.
pub fn payloads(events: &Events, name: &str) -> Vec<Value> {
    lock(events)
        .iter()
        .filter(|e| e.name == name)
        .map(|e| e.payload.clone())
        .collect()
}

/// Whether an event named `name` was received.
pub fn seen(events: &Events, name: &str) -> bool {
    lock(events).iter().any(|e| e.name == name)
}

/// Sends `M` at once (the request leaves before the future is polled, as a TS call does) with
/// parameters written as JSON.
pub fn send<M: Method>(
    client: &ApiClient,
    params: Value,
    opts: &ApiCallOptions,
) -> gitaverse_api::ApiCall<M::Result> {
    let p: M::Params = serde_json::from_value(params)
        .unwrap_or_else(|e| panic!("{}: parameters do not decode: {e}", M::NAME));
    client.call::<M>(p, opts)
}

/// The JSON of a typed answer.
pub fn json_of<T: serde::Serialize>(r: Result<T, ErrorDto>) -> Result<Value, ErrorDto> {
    r.map(|v| serde_json::to_value(v).expect("result as JSON"))
}

/// `graph.rows` of `handle`, decoded (TS `graphRowsFromDto`), the synthetic rows left out.
pub async fn graph_rows(client: &ApiClient, handle: &str, from: u64, to: u64) -> Vec<Value> {
    let rows = ok(client
        .call::<gitaverse_api::methods::GraphRows>(
            gitaverse_api::GraphRowsParams {
                handle: handle.to_owned(),
                from,
                to,
            },
            &ApiCallOptions::default(),
        )
        .await);
    gitaverse_api::dto::graph_rows_from_dto(&rows)
        .into_iter()
        .filter(|r| r.synthetic.is_none())
        .map(|r| serde_json::to_value(r).expect("row as JSON"))
        .collect()
}

/// `[path, index, worktree]` of every status entry.
pub fn status_triples(status: &Value) -> Vec<(String, String, String)> {
    status["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| {
            (
                e["path"].as_str().unwrap_or_default().to_owned(),
                e["index"].as_str().unwrap_or_default().to_owned(),
                e["worktree"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// The label names of a decoded graph row.
pub fn label_names(row: &Value) -> Vec<String> {
    row["labels"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|x| x["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
