//! Shared test support: an executor driven by the test thread with the host-style
//! [`Spawner`], event recording, `must` and `eventually`, and the two rigs (`unit_rig.rs`, the
//! port of `__fixtures__/unit-rig.ts`; `rig.rs`, the port of `__fixtures__/rig.ts`).

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::type_complexity,
    clippy::unnecessary_wraps,
    reason = "test support: each test file uses part of it; broken setups fail loudly"
)]

pub(crate) mod rig;
pub(crate) mod unit_rig;

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_api::{ApiClient, ErrorDto, Event, Spawner};
use gitaverse_api_local::events::{JournalChanged, OpFinished, OpOutput, OpProgress, OpStarted};
use gitaverse_kernel::Release;
use gitaverse_testing::{EventuallyOptions, eventually};
use serde_json::Value;

/// Runs `test` on an executor driven by the test thread, so every task the server and the
/// clients spawn runs here.
pub(crate) fn run<F, Fut>(test: F) -> Fut::Output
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
pub(crate) fn spawner_of(ex: &Arc<smol::Executor<'static>>) -> Spawner {
    let ex = Arc::clone(ex);
    Arc::new(move |fut| ex.spawn(fut).detach())
}

/// Unwraps a result in a test (TS `must`).
pub(crate) fn must<T>(r: Result<T, ErrorDto>) -> T {
    r.unwrap_or_else(|e| {
        panic!(
            "unexpected {:?}: {} {:?}",
            e.code, e.message.fallback, e.details
        )
    })
}

/// Waits (real time) until `pred` holds, failing after 5 s.
pub(crate) async fn wait_for(pred: impl FnMut() -> bool) {
    eventually(
        pred,
        EventuallyOptions {
            timeout: Duration::from_secs(5),
            ..EventuallyOptions::default()
        },
    )
    .await;
}

/// The events a client received, in order: `(name, payload as JSON)`.
#[derive(Clone, Default)]
pub(crate) struct Recorded {
    events: Arc<Mutex<Vec<(String, Value)>>>,
    releases: Arc<Mutex<Vec<Release>>>,
}

impl Recorded {
    fn subscribe<E: Event>(&self, client: &ApiClient) {
        let events = Arc::clone(&self.events);
        let release = client.on::<E>(move |payload| {
            let json = serde_json::to_value(payload).expect("payload as JSON");
            events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((E::NAME.to_owned(), json));
        });
        self.releases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(release);
    }

    /// Records the five events of the group on `client`.
    pub(crate) fn on(client: &ApiClient) -> Self {
        let r = Self::default();
        r.subscribe::<OpStarted>(client);
        r.subscribe::<OpOutput>(client);
        r.subscribe::<OpProgress>(client);
        r.subscribe::<OpFinished>(client);
        r.subscribe::<JournalChanged>(client);
        r
    }

    /// Everything so far.
    pub(crate) fn all(&self) -> Vec<(String, Value)> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether an event named `name` arrived.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.all().iter().any(|(n, _)| n == name)
    }

    /// The payloads of `name`, in order.
    pub(crate) fn named(&self, name: &str) -> Vec<Value> {
        self.all()
            .into_iter()
            .filter(|(n, _)| n == name)
            .map(|(_, p)| p)
            .collect()
    }

    /// The events whose payload's `opId` is `op_id`.
    pub(crate) fn of_op(&self, op_id: &str) -> Vec<(String, Value)> {
        self.all()
            .into_iter()
            .filter(|(_, p)| p.get("opId").and_then(Value::as_str) == Some(op_id))
            .collect()
    }
}
