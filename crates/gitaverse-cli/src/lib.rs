//! The `gitaverse-core` developer CLI (layer L6): the port of `packages/host-node/src/cli`
//! (`run.ts`, `format.ts`, `serve.ts`, `serve-worker.ts`) and `bin.ts`, on `clap` instead of
//! commander (rust-coding-standards.md §14.9).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `runCli(argv, io, options)` | [`run_cli`]`(args, &io, `[`RunCliOptions`]`)`; the options carry the executor's [`Spawner`](gitaverse_api::Spawner) |
//! | `exitCodes` | [`EXIT_OK`], [`EXIT_FAILURE`], [`EXIT_USAGE`], [`EXIT_CANCELLED`] |
//! | `TextSink`, `CliIo` | [`TextSink`], [`CliIo`] ([`CliIo::process`] for the process streams) |
//! | `RunCliOptions.signal` | [`RunCliOptions::cancel`] (a kernel `CancellationToken`) |
//! | `RunCliOptions.create` (a stub `Core`) | [`RunCliOptions::create`] returning a [`CliCore`] |
//! | `PrintableError`, `formatError`, `formatErrorJson`, `renderMessage`, `render*` | the wire [`ErrorDto`](gitaverse_api::ErrorDto), [`format_error`], [`format_error_json`], [`render_message`], [`render_doctor`], [`render_graph`], [`render_refs`], [`render_status`], [`render_diff`], [`render_history`], [`render_details`], [`render_file_diff`] |
//! | `startCoreWorker`, `CoreWorker`, `CoreWorkerOptions`, `WorkerCoreOptions` | [`start_core_worker`], [`CoreWorker`] (the [`ServedWorker`] seam), [`CoreWorkerOptions`], [`WorkerCoreOptions`] |
//! | `serveOnPort`, `serve-worker.ts`, `WorkerReport` | [`serve_on_transport`], [`serve_core_worker`], [`WorkerReport`] |
//! | `bin.ts` | `src/main.rs`: askpass helper mode first (`gitaverse_host::run_askpass_helper_mode`), then a [`Runtime`], SIGINT/SIGTERM as cancellation, [`run_cli`] with the binary as [`RunCliOptions::askpass_helper`] |
//!
//! The worker thread and `MessagePort` of `serve` are a thread with its own executor reached
//! over the channel transport. Deviations from TypeScript are listed in this crate's
//! `PARITY.md`.

mod format;
mod io;
mod run;
mod runtime;
mod serve;

pub use crate::format::{
    format_error, format_error_json, render_details, render_diff, render_doctor, render_file_diff,
    render_graph, render_history, render_message, render_refs, render_status, to_js_json,
};
pub use crate::io::{CliIo, ProcessStderr, ProcessStdout, TextSink};
pub use crate::run::{
    CliCore, CreateCoreFn, EXIT_CANCELLED, EXIT_FAILURE, EXIT_OK, EXIT_USAGE, RunCliOptions,
    StartWorkerFn, VIEWS, WorkerSettings, run_cli,
};
pub use crate::runtime::Runtime;
pub use crate::serve::{
    CoreWorker, CoreWorkerOptions, DEFAULT_EXIT_TIMEOUT, ServedCore, ServedWorker,
    WorkerCoreOptions, WorkerMain, WorkerReport, WorkerReporter, WorkerStart, serve_core_worker,
    serve_on_transport, start_core_worker,
};
