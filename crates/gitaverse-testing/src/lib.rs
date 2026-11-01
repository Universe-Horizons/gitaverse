//! Gitaverse testing (test crate, dev-dependency only): fakes and harnesses shared by every
//! crate's tests.
//!
//! Port of `packages/testing` (`@gitaverse/testing`, module M-09), see
//! `docs/management/rust-port-plan.md` (wave 2). Deviations from TypeScript are listed in this
//! crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `process/` | [`process`]: [`FakeProcessSpawner`](process::FakeProcessSpawner) (scripted output per argv pattern), [`ControllableProcessSpawner`](process::ControllableProcessSpawner) (the test drives every process), argv matchers |
//! | `clock/` | [`FakeClock`]: a manual [`ClockPort`](gitaverse_ports::ClockPort) |
//! | `env/`, `fs/`, `watcher/`, `store/`, `http/` | [`FakeEnv`], [`InMemoryFileSystem`], [`FakeFileWatcher`], [`InMemoryDocumentStore`], [`FakeHttpClient`] |
//! | `observability/` | [`FakeMetrics`]; `RecordingLogger` is [`RecordingLogger`] on the kernel's `RedactingSubscriber` (coding standards §8), plus [`capture_raw_logs`] |
//! | `read-model/` | [`read_model`]: [`InMemoryReadModel`](read_model::InMemoryReadModel) (every read port from data), [`ScenarioBuilder`](read_model::ScenarioBuilder) (object ids as git computes them), [`scenario_from_snapshot`](read_model::scenario_from_snapshot) |
//! | `scripted/` | [`scripted`]: the [`scripted_port!`] macro and its [`Scripted`](scripted::Scripted) recorder |
//! | `contract/` | [`contract`]: the scenario-based harness (`defineContract`), [`ContractScenarioName`](contract::ContractScenarioName) and [`bind_contract!`] |
//! | `read-model/read-engine-smoke.contract.ts` and the wave 2 shared suites | [`contracts`]: `read_engine_smoke`, `credential_store`, `hosting_provider` |
//! | `golden/` | [`golden`]: record/verify helpers, the `Golden*` JSON encodings, [`chunked_variants`](golden::chunked_variants), and the corpus helpers of `gitaverse-test-support` |
//! | `async/` | [`eventually`], [`interleave`] with a proptest-chosen [`Scheduler`] |
//! | `arb/` | [`arb`]: `proptest` strategies |
//!
//! Conventions: every fake is `Send + Sync`, takes `&CallOptions` like the port it implements
//! and returns `Cancelled` for a cancelled token; injected failures are [`ErrorLike`] values
//! (`fail_next`); fakes record what they saw for assertions. Test helpers panic on a broken
//! setup, like assertions. Tests that run real git run with
//! the rest (plain `cargo test`), each in its own isolated environment.

// Test helpers report a broken test setup or a failed contract case by panicking with a clear
// message, like an assertion (as in gitaverse-test-support). `assert!(x.is_empty())` is the
// plain emptiness assertion of this crate's suites and tests; `assert_is_empty` would turn each
// into `assert_eq!(x, [] as [T; 0])`.
#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::missing_panics_doc,
    clippy::assert_is_empty
)]

pub mod arb;
pub mod asynchrony;
pub mod clock;
pub mod contract;
pub mod contracts;
pub mod env;
mod fault;
pub mod fs;
pub mod golden;
pub mod http;
mod internal;
pub mod language_model;
pub mod observability;
pub mod process;
pub mod read_model;
pub mod scripted;
pub mod store;
pub mod watcher;

pub use asynchrony::{
    EventuallyOptions, InterleavedTask, Scheduler, arb_scheduler, eventually, eventually_async,
    interleave,
};
pub use clock::{FAKE_CLOCK_EPOCH, FakeClock, RUN_ALL_LIMIT, SETTLE_YIELDS};
pub use env::{FakeEnv, FakeEnvOptions};
pub use fault::ErrorLike;
pub use fs::{FileSystemOp, FsListEntry, InMemoryFileSystem, InMemoryFileSystemOptions};
pub use http::{
    FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer, UrlPattern,
};
pub use language_model::{FakeLanguageModel, InMemorySecretStore, ModelOutcome};
pub use observability::{
    FakeMetrics, RawLogRecord, RecordingLogger, capture_raw_logs, keep_tracing_interest,
};
pub use store::{DocumentStoreOp, InMemoryDocumentStore, StoreWrite};
pub use watcher::{FakeFileWatcher, FakeWatch, WatchKind};

#[doc(hidden)]
pub mod __private {
    //! Items the binding macros use; not part of the API.
    pub use futures_lite::future::block_on;
    pub use gitaverse_kernel::{BoxFuture, TimerSource};
}

/// Expands one `#[test]` per case of a contract suite; used by the binding macros, which bring
/// the suite module into scope as `suite`.
#[doc(hidden)]
#[macro_export]
macro_rules! __contract_cases {
    ($make:expr; $($case:ident),+ $(,)?) => {
        $(
            #[test]
            fn $case() {
                let make = $make;
                $crate::__private::block_on(async move {
                    suite::$case(make().await).await;
                });
            }
        )+
    };
}
