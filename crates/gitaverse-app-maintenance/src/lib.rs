//! Gitaverse application layer (L3), maintenance and diagnostics (module M-49, milestone 1.0):
//! [`MaintenanceService`] runs `maintenance run`, `gc`, the commit-graph write and LFS prune
//! with structured results (F-070); [`DiagnosticsService`] exports a redacted diagnostics
//! bundle (F-148).
//!
//! Port of `packages/application/src/maintenance` (TS module M-49). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-session` (the TS imports
//! of `../<module>/index.js`), and only on their public items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Behaviour (TS `index.ts`)
//!
//! 1. **Command.** `run` goes through the pipeline as the `maintenance.run` command (category
//!    `maintenance`, not undoable, `Kill` cancellation, touches `objects` and `refs`),
//!    registered from [`create_maintenance_services`]`(..).handlers`.
//! 2. **Tasks beyond the engine.** `MaintenancePort` covers `gc` and the commit-graph only.
//!    `git maintenance run` and `git lfs prune` are the optional members of the injected
//!    [`MaintenanceExtrasPort`] (defined in `gitaverse-ports`, re-exported here as in the TS
//!    barrel); without them the task is reported `skipped` with reason `unsupported`, never an
//!    error. Shallow repositories skip the commit-graph (`shallow`).
//! 3. **Results.** One task failing does not stop the others (`partial`); cancellation is an
//!    `Ok` report with `status: cancelled` and the unreached tasks `skipped: cancelled`, so the
//!    caller learns what completed (`Err(Cancelled)` only when it was cancelled before
//!    starting). `objectsBytesBefore/After` come from walking `objects/` when a file system is
//!    injected. Disposing the object reader pools before `gc` is done by the engine's
//!    `MaintenancePort` itself.
//! 4. **Diagnostics.** Sources are injected closures (log snapshot, doctor, scheduler and
//!    governor statistics, sessions), because the application layer may not depend on adapters
//!    or hosts. Everything is sanitised ([`sanitize`]); [`serialize_bundle`] caps the JSON size.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `maintenanceTasks`, `MaintenanceTask` | [`MAINTENANCE_TASKS`], [`MaintenanceTask`] (`FromStr` rejects unknown names with `maintenance.unknownTask`) |
//! | `MaintenanceOptions` (`gc`, `commitGraph`) | [`MaintenanceOptions`] ([`MaintenanceGcOptions`], [`MaintenanceCommitGraphOptions`]) |
//! | `TaskResult` (`status`, `error`) | [`TaskResult`] ([`MaintenanceTaskStatus`], [`MaintenanceTaskError`]) |
//! | `maintenanceCommandKind` | [`MAINTENANCE_COMMAND_KIND`] |
//! | `maintenanceParamsSchema` (zod) | serde on [`MaintenanceRunParams`] + [`validate_maintenance_params`]; `parseParams` is [`parse_maintenance_params`] |
//! | `maintenanceRunHandler`, `MaintenanceHandlerDeps` | [`maintenance_run_handler`] / [`MaintenanceRunHandler`], [`MaintenanceHandlerDeps`] (no `join`: paths are `Path`s) |
//! | `MaintenanceService({ executor: Pick<CommandExecutor, 'run'>, extras })` | [`MaintenanceService::new`] over an `Arc<CommandExecutor>` |
//! | `MaintenanceRunOptions` (`RunOptions & MaintenanceOptions`) | [`MaintenanceRunOptions`] |
//! | `StatsSource`, `logs.snapshot()`, `doctor`, `sessions` | [`StatsSource`], [`LogSnapshotSource`], [`DoctorSource`], [`SessionsSource`] (closures returning `Result`) |
//! | `diagnosticsSchemaVersion` | [`DIAGNOSTICS_SCHEMA_VERSION`] |
//! | `homeScrubber(home)` (a function) | [`home_scrubber`] → [`HomeScrubber`] |
//! | `Safe`, `SanitizeLimits` (partial) | [`Safe`] (`serde_json::Value`), [`SanitizeLimits`] (`Default`), [`SanitizeOptions`] |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None: dependants import only the items of the TS barrel (`index.ts`), which this crate
//! re-exports at its root under their Rust names (rust-coding-standards.md §4).

mod diagnostics;
mod handler;
mod maintenance_service;
mod measure;
mod sanitize;
mod tasks;
mod types;

#[cfg(test)]
mod diagnostics_tests;
#[cfg(test)]
mod measure_tests;
#[cfg(test)]
mod props;
#[cfg(test)]
mod sanitize_tests;
#[cfg(test)]
mod tasks_tests;

pub use diagnostics::{
    BundleLogRecord, BundleLogs, DEFAULT_BUNDLE_MAX_BYTES, DIAGNOSTICS_SCHEMA_VERSION,
    DiagnosticSession, DiagnosticsBundle, DiagnosticsCheck, DiagnosticsDeps, DiagnosticsOptions,
    DiagnosticsService, DoctorSource, LogSnapshotSource, SessionsSource, StatsSource,
    serialize_bundle,
};
pub use gitaverse_ports::{ExtraTaskOutcome, MaintenanceExtrasPort};
pub use handler::{
    MaintenanceHandlerDeps, MaintenanceRunHandler, execute_maintenance, maintenance_run_handler,
};
pub use maintenance_service::{
    MaintenanceCapabilities, MaintenanceRunOptions, MaintenanceService, MaintenanceServices,
    MaintenanceServicesDeps, create_maintenance_services,
};
pub use sanitize::{
    HomeScrubber, Safe, SanitizeLimits, SanitizeOptions, home_scrubber, sanitize, truncate,
};
pub use tasks::{
    is_valid_prune, normalize_tasks, overall_status, parse_maintenance_params,
    validate_maintenance_params,
};
pub use types::{
    MAINTENANCE_COMMAND_KIND, MAINTENANCE_TASKS, MaintenanceCommitGraphOptions,
    MaintenanceGcOptions, MaintenanceOptions, MaintenanceReport, MaintenanceRunParams,
    MaintenanceStatus, MaintenanceTask, MaintenanceTaskError, MaintenanceTaskStatus, SkipReason,
    TaskResult,
};
