//! Unit-test support (port of `rewrite/__fixtures__/fake-repo.ts` and `checks.ts`): a small
//! in-memory repository model (commits, refs, HEAD, `ORIG_HEAD`, operation state, index tree,
//! status, config) with read and write ports that keep it consistent, a real (unregistered)
//! session and a command context over it, scriptable rewrite ports, and an executor whose
//! handlers record what the services ask for.
//!
//! Every mutating call is logged in `calls`; `fail_next(method, error)` makes the next call of
//! a method fail and `fail_nth(method, n, error)` the n-th call from now (TS tests replace a
//! port method for that, e.g. `engine.refUpdate.update = ...`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    reason = "test fixtures: a broken fixture is a failed test"
)]

pub(crate) mod fake_repo;
pub(crate) mod ports;
pub(crate) mod recorder;

use std::future::Future;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};

pub(crate) use fake_repo::{FakeRepo, entry, snap, status_entry};
pub(crate) use ports::{PortsBuilder, fake_ports};
pub(crate) use recorder::{Recorder, executor_with, recorder};

/// A fake error with a code (`fake.<code>`).
pub(crate) fn fake_error(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("fake", code.as_str()))
}

/// The value of an `Ok`, failing the test with the error otherwise (TS `expectOk`).
#[track_caller]
pub(crate) fn expect_ok<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!(
            "expected Ok, got {:?} {}: {} {:?}",
            e.code(),
            e.message().key,
            e.message().fallback,
            e.details()
        ),
    }
}

/// The error of an `Err` with the expected code, failing the test otherwise (TS `expectErr`).
#[track_caller]
pub(crate) fn expect_err<T: std::fmt::Debug>(r: Result<T>, code: ErrorCode) -> AppError {
    match r {
        Ok(v) => panic!("expected Err {code:?}, got Ok({v:?})"),
        Err(e) => {
            assert_eq!(
                e.code(),
                code,
                "{} {} {:?}",
                e.message().key,
                e.message().fallback,
                e.details()
            );
            e
        }
    }
}

/// The error of an `Err` of any code.
#[track_caller]
pub(crate) fn expect_any_err<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got Ok({v:?})"),
        Err(e) => e,
    }
}

/// Runs a future to completion on the current thread.
pub(crate) fn block<F: Future>(f: F) -> F::Output {
    futures_lite::future::block_on(f)
}
