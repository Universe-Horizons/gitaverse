//! Helpers of the unit tests (port of `__fixtures__/helpers.ts`).

use std::future::Future;
use std::pin::Pin;

use futures_lite::future::{block_on, poll_once};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, DetailValue, MessageParam, Result, Secret,
};
use gitaverse_ports::TokenSource;
use gitaverse_testing::FakeClock;

/// The error code of a result, `"ok"` for `Ok` (TS `code`).
pub(crate) fn code<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

/// The `reason` detail of an error (TS `reason`).
pub(crate) fn reason<T>(r: &Result<T>) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get("reason"))
        .and_then(DetailValue::as_str)
        .map(str::to_owned)
}

/// The error of an `Err` (TS `fail`).
pub(crate) fn fail<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got Ok({v:?})"),
        Err(e) => e,
    }
}

/// The value of an `Ok` (TS `val`).
pub(crate) fn val<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("expected Ok, got {:?}: {}", e.code(), e.message().fallback))
}

/// A text message parameter.
pub(crate) fn text_param(e: &AppError, name: &str) -> Option<String> {
    match e.message().param(name) {
        Some(MessageParam::Text(t)) => Some(t.clone()),
        Some(MessageParam::Number(n)) => Some(n.to_string()),
        None => None,
    }
}

/// A token source with a fixed answer (TS `token: () => Promise.resolve(ok(...))`).
pub(crate) struct StaticToken(Result<Option<Secret>>);

impl StaticToken {
    /// Answers `token` (anonymous for `None`).
    pub(crate) fn new(token: Option<&str>) -> Self {
        Self(Ok(token.map(Secret::new)))
    }

    /// Always fails with `error`.
    pub(crate) fn failing(error: AppError) -> Self {
        Self(Err(error))
    }
}

impl TokenSource for StaticToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

/// A pinned, boxed future that tests poll step by step.
pub(crate) type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Polls `fut` once.
pub(crate) fn step<T>(fut: &mut Pending<'_, T>) -> Option<T> {
    block_on(poll_once(fut))
}

/// Polls `fut` to its end, firing the clock's timers whenever it waits (TS
/// `await clock.advance(0); await clock.runAll()`).
pub(crate) fn drive<T>(mut fut: Pending<'_, T>, clock: &FakeClock) -> T {
    loop {
        if let Some(v) = step(&mut fut) {
            return v;
        }
        assert!(clock.run_next(), "the future waits but no timer is pending");
    }
}
