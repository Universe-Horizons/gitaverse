//! Test support of the productivity group: the executor on the test thread, the fakes, the
//! unit rig (port of `__fixtures__/unit-rig.ts`) and the real-git rig (`rig.ts`).

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test support: each test binary uses part of it; broken setups fail loudly"
)]

pub(crate) mod fake_pty;
pub(crate) mod fakes;
pub(crate) mod rig;
pub(crate) mod unit_rig;

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_lite::future;
use gitaverse_api::{ClientEvent, ErrorDto, Event, Spawner, decode_payload};
use gitaverse_kernel::ErrorCode;

/// Locks a test mutex (a poisoned one is still usable).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `test` on an executor driven by the test thread: every task the server, the clients
/// and the services' background loops spawn runs on this thread.
pub(crate) fn run<F, Fut>(test: F) -> Fut::Output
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

/// Lets queued tasks and in-process deliveries run (TS `settle`).
pub(crate) async fn settle() {
    for _ in 0..64 {
        future::yield_now().await;
    }
}

/// Unwraps a result in a test (TS `must`).
pub(crate) fn must<T>(r: Result<T, ErrorDto>) -> T {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code, e.message.fallback))
}

/// The error code of a failed result (TS `codeOf`).
pub(crate) fn code_of<T>(r: Result<T, ErrorDto>) -> ErrorCode {
    match r {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.code,
    }
}

/// Events a client received, in order (TS `Received[]`).
pub(crate) type Received = Arc<Mutex<Vec<ClientEvent>>>;

/// The payloads of event `E` among `events` (TS `named(events, name)`).
pub(crate) fn named<E: Event>(events: &Received) -> Vec<E::Payload> {
    lock(events)
        .iter()
        .filter(|e| e.name == E::NAME)
        .map(|e| decode_payload::<E::Payload>(e.payload.clone()).expect("payload"))
        .collect()
}

/// The names of the received events, in order.
pub(crate) fn names(events: &Received) -> Vec<String> {
    lock(events).iter().map(|e| e.name.clone()).collect()
}

/// Polls `check` until it holds, letting tasks run in between (TS `eventually`, `vi.waitFor`).
pub(crate) async fn eventually(mut check: impl FnMut() -> bool) {
    for _ in 0..2000 {
        if check() {
            return;
        }
        settle().await;
        // Real git work and real timers run on other threads: give them a moment.
        smol::Timer::after(std::time::Duration::from_millis(1)).await;
    }
    assert!(check(), "condition never held");
}
