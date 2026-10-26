//! Helpers of the unit tests (test-only module).

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_lite::future::{block_on, poll_once};
use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use gitaverse_ports::TokenSource;
use gitaverse_testing::FakeClock;

type TokenFn = dyn Fn() -> Result<Option<Secret>> + Send + Sync;

/// A [`TokenSource`] computed by a function on every call.
pub(crate) struct FnToken(Box<TokenFn>);

impl FnToken {
    pub(crate) fn new(f: impl Fn() -> Result<Option<Secret>> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self(Box::new(f)))
    }

    /// Always `token` (anonymous for `None`).
    pub(crate) fn fixed(token: Option<&str>) -> Arc<Self> {
        let token = token.map(Secret::new);
        Self::new(move || Ok(token.clone()))
    }

    /// The tokens `prefix-1`, `prefix-2`, ... one per call.
    pub(crate) fn counting(prefix: &str) -> Arc<Self> {
        let prefix = prefix.to_owned();
        let calls = Mutex::new(0u32);
        Self::new(move || {
            let mut n = calls.lock().unwrap_or_else(PoisonError::into_inner);
            *n += 1;
            Ok(Some(Secret::new(format!("{prefix}-{n}"))))
        })
    }
}

impl TokenSource for FnToken {
    fn token<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        let result = opts.cancel.check().and_then(|()| (self.0)());
        Box::pin(std::future::ready(result))
    }
}

/// Runs `fut`, advancing the fake clock by a second whenever it is pending (TS `settle`).
pub(crate) fn settle<T>(clock: &FakeClock, fut: impl Future<Output = T>) -> T {
    let mut fut = pin!(fut);
    for _ in 0..50 {
        if let Some(v) = block_on(poll_once(fut.as_mut())) {
            return v;
        }
        clock.advance(Duration::from_secs(1));
    }
    block_on(fut)
}
