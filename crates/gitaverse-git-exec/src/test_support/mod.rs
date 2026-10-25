//! Test doubles for this crate's unit tests: the parts of `@gitaverse/testing` the TypeScript
//! tests use (`FakeClock`, `FakeMetrics`, `FakeProcessSpawner`, `ControllableProcessSpawner`,
//! `FakeEnv`, `InMemoryFileSystem`, `RecordingLogger`) and the helpers of
//! `src/__fixtures__/helpers.ts`. Proposed for `gitaverse-testing` in `PARITY.md`.

mod clock;
mod env_fs;
mod helpers;
mod logs;
mod metrics;
mod process;

pub(crate) use clock::FakeClock;
pub(crate) use env_fs::{FakeEnv, InMemoryFileSystem};
pub(crate) use helpers::{
    ARGV_PREFIX, ExecOpts, InstOpts, Stack, TestEx, dec, fake_installation, fake_repo,
    make_executor, unwrap_err,
};
pub(crate) use logs::{LogRecord, capture_logs};
pub(crate) use metrics::FakeMetrics;
pub(crate) use process::{
    Controllable, ControllableProcessSpawner, FakeProcessSpawner, fake_error,
};
