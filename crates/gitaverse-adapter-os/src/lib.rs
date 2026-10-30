//! Gitaverse OS adapter (layer L4): the Rust implementations of the OS ports.
//!
//! Port of the TypeScript package `packages/adapter-node` (`@gitaverse/adapter-node`), see
//! `docs/management/rust-port-plan.md` (wave 3) and ADR-0005 (HTTP client and file watcher).
//! Deviations from TypeScript are listed in `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `NodeProcessSpawner` (`resolve-executable.ts`, `pipe-iterable.ts`) | [`OsProcessSpawner`]: `ProcessSpawnerPort` on `async-process`, a process group per child on POSIX (kill tree: `SIGTERM`, then `SIGKILL`), `taskkill /T /F` on Windows |
//! | `NodeFileSystem`, `long-path.ts` | [`OsFileSystem`]: `FileSystemPort` on `std::fs` and the `blocking` pool, atomic writes, retries, Windows long paths ([`to_native_path`]) |
//! | `NodeFileWatcher` (`fs-watch.ts`, `shallow-tree.ts`, `batch-coalescer.ts`) | [`OsFileWatcher`]: `FileWatcherPort` on `notify`, two levels, coalesced on the injected clock |
//! | `SystemClock` | [`SystemClock`]: `ClockPort` with a timer thread |
//! | `NodeEnv` | [`OsEnv`]: `EnvPort` over a snapshot of the process ([`ProcessFacts`]) |
//! | `JsonFileDocumentStore` | [`JsonFileDocumentStore`]: `DocumentStorePort` over JSON files |
//! | `NodeHttpClient` (undici) | [`OsHttpClient`]: `HttpClientPort` on `ureq` with rustls (ring, OS trust store) |
//! | `RingBufferSink`, `ConsoleLoggerSink`, `PinoLoggerSink` | [`RingBufferSink`], [`ConsoleLogSink`], [`JsonLinesSink`]: kernel `LogSink`s |
//!
//! Every adapter takes its clock (deadlines, retry back-off, kill grace, coalescing) as an
//! option and defaults to a [`SystemClock`]. Blocking work runs on the `blocking` pool or on
//! the adapter's own threads (clock, watcher dispatch, log writer); nothing is spawned on an
//! executor.

mod clock;
mod env;
mod fs;
mod http;
mod internal;
mod log;
mod process;
mod store;
mod watch;

pub use clock::SystemClock;
pub use env::{
    MALLOC_ARENA_ENV, OsEnv, ProcessFacts, RELAUNCH_ADDED_ENV, RELAUNCH_ENV, RELAUNCH_MALLOC_ENV,
    host_platform, relaunch_only_env, to_platform, without_relaunch_env,
};
pub use fs::long_path::{LONG_PATH_THRESHOLD, from_native_path, to_native_path};
pub use fs::{OsFileSystem, OsFileSystemOptions, RetryPolicy};
pub use http::{OsHttpClient, OsHttpClientOptions};
pub use log::{
    ConsoleLogSink, JsonLinesSink, JsonLinesSinkOptions, RingBufferSink, Stderr, TextStream,
};
pub use process::{OsProcessSpawner, OsProcessSpawnerOptions};
pub use store::{JsonFileDocumentStore, is_valid_document_name};
pub use watch::{OsFileWatcher, OsFileWatcherOptions};
