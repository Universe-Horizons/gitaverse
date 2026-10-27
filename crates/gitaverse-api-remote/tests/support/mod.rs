//! Shared test support: an executor driven by the test thread with the host-style `Spawner`,
//! `flush`, and the TS `must`/`code` helpers. The rigs are ports of `src/__fixtures__/`.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test support: each test file uses part of it; broken setups fail loudly"
)]

pub(crate) mod fake_services;
pub(crate) mod rig;
pub(crate) mod unit_rig;

use std::future::Future;
use std::sync::Arc;

use futures_lite::future;
use gitaverse_api::{ErrorDto, Spawner};

/// The executor of a test and the spawner over it.
#[derive(Clone)]
pub(crate) struct Rt {
    pub(crate) ex: Arc<smol::Executor<'static>>,
    pub(crate) spawn: Spawner,
}

impl Rt {
    /// Spawns `fut` and returns its task (await it, or drop it to cancel).
    pub(crate) fn task<T: Send + 'static>(
        &self,
        fut: impl Future<Output = T> + Send + 'static,
    ) -> smol::Task<T> {
        self.ex.spawn(fut)
    }
}

/// Runs `test` on an executor driven by the test thread, so every task the server, the clients
/// and the test spawn runs here.
pub(crate) fn run<F, Fut>(test: F) -> Fut::Output
where
    F: FnOnce(Rt) -> Fut,
    Fut: Future,
{
    let ex = Arc::new(smol::Executor::new());
    let spawn: Spawner = {
        let ex = Arc::clone(&ex);
        Arc::new(move |fut| ex.spawn(fut).detach())
    };
    let fut = test(Rt {
        ex: Arc::clone(&ex),
        spawn,
    });
    smol::block_on(ex.run(fut))
}

/// Lets spawned tasks and in-process deliveries run (several hops; TS `flush`).
pub(crate) async fn flush() {
    for _ in 0..64 {
        future::yield_now().await;
    }
}

/// Unwraps a result in a test (TS `must`).
pub(crate) fn must<T>(r: Result<T, ErrorDto>) -> T {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code, e.message.fallback))
}

/// The error code of a failed result (TS `code`).
pub(crate) fn code<T: std::fmt::Debug>(r: Result<T, ErrorDto>) -> String {
    match r {
        Ok(v) => panic!("expected an error, got {v:?}"),
        Err(e) => e.code.as_str().to_owned(),
    }
}
