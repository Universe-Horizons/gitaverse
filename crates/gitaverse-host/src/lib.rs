//! Gitaverse host (layer L6): the port of `packages/host-node` (`@gitaverse/host-node`, module
//! M-23) without its CLI (`src/cli`, `bin.ts`), which is `gitaverse-cli`.
//!
//! [`create_core`] is the composition root: it locates git (the bundled one first, F-155), wires
//! the scheduler and executor, one read engine per repository composed with a write engine, the
//! registry and governor, the query services and app state, the command pipeline (local and
//! signing handlers, undo journal, local services, `GpgCli`), the Round 2 features
//! ([`create_features`]: remote, rewrite, hosting, productivity, analysis, architecture, maintenance) and an `ApiServer`
//! serving the groups in the TS order (read, app state, local, remote, rewrite, hosting,
//! productivity, analysis, architecture, maintenance, then the caller's groups), plus an in-process `ApiClient`.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `createCore(options)` | [`create_core`]`(`[`CoreOptions`]`)`; the options take the embedder's [`Spawner`](gitaverse_api::Spawner) (rust-coding-standards.md §14.8) |
//! | `Core`, `Core.dispose()` | [`Core`], [`Core::dispose`] (steps [`DISPOSE_STEPS`]) |
//! | `CoreDeps`, `CoreCommands`, `QueryServices`, `CorePortOverrides` | [`CoreDeps`], [`CoreCommands`], [`QueryServices`], [`CorePortOverrides`] |
//! | `CoreDeps.logger` | [`CoreDeps::dispatch`] (a `tracing` dispatcher; [`Core::in_scope`]) |
//! | `LoggerSink` (with `flush`) | [`CoreSink`] (a kernel `LogSink` the core flushes) |
//! | `resolveCoreConfig`, `CoreLimits`, `CoreLimitsInput`, `defaultCoreLimits` | [`resolve_core_config`], [`CoreLimits`], [`CoreLimitsInput`], [`default_core_limits`] |
//! | `LogLevel \| 'silent'` | [`LogThreshold`] |
//! | `doctorChecks` | [`doctor_checks`] |
//! | `createFeatures`, `defaultHostingProviders`, `FeatureOptions`, `FeatureOverrides` | [`create_features`], [`default_hosting_providers`], [`FeatureOptions`], [`FeatureOverrides`] |
//! | `maintenanceMethods`, `maintenanceMethodNames`, `maintenanceSchemas` | [`maintenance_methods()`], [`MAINTENANCE_METHOD_NAMES`], the parameter and result types of [`maintenance_methods`](mod@maintenance_methods) |
//! | `HostMethods`, `HostEvents` | the marker modules [`methods`] and [`events`] |
//! | `AskpassBridge` runtime `{ executable: process.execPath }` plus the helper script | [`CoreOptions::askpass_helper`] and [`CoreOptions::askpass_helper_args`]; a host executable is its own helper through [`run_askpass_helper_mode`] and [`ASKPASS_HELPER_ARG`] |
//!
//! [`HostGlobalGitConfig`] (Rust addition) gives the profile service the user's global git
//! config, so the first profile is seeded from the identity commits already use and the
//! profile's identity sync (F-141) can write it.
//!
//! [`peek_app_state`] (Rust addition, F-020) reads one saved app-state document without starting
//! the core and without writing, so the desktop can open its window where it was.
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

mod askpass;
mod config;
mod core;
mod doctor;
mod features;
mod global_git_config;
mod logging;
pub mod maintenance_methods;
mod markers;
mod peek;
mod random;

#[cfg(feature = "test-support")]
pub mod test_support;

pub use crate::askpass::{ASKPASS_HELPER_ARG, askpass_helper_args, run_askpass_helper_mode};
pub use crate::config::{
    APP_NAME, ApiLimitsInput, ConfigInput, CoreConfig, CoreLimits, CoreLimitsInput,
    DEFAULT_LOG_LEVEL, LOG_LEVEL_ENV_VAR, LogThreshold, default_core_limits, resolve_core_config,
};
pub use crate::core::{
    CORE_VERSION, Core, CoreCommands, CoreDeps, CoreOptions, CorePortOverrides, DISPOSE_STEPS,
    GroupFactory, QueryServices, create_core,
};
pub use crate::doctor::{DoctorInputs, doctor_checks};
pub use crate::features::{
    CoreFeatures, DisposePools, FeatureDeps, FeatureOptions, FeatureOverrides, FeatureStack,
    ProductivityStack, create_features, default_hosting_providers,
};
pub use crate::global_git_config::HostGlobalGitConfig;
pub use crate::logging::CoreSink;
pub use crate::maintenance_methods::{
    DiagnosticsApi, MAINTENANCE_METHOD_NAMES, MaintenanceApi, MaintenanceMethodsDeps,
    MaintenanceSessions, maintenance_methods,
};
pub use crate::markers::{events, methods};
pub use crate::peek::peek_app_state;
pub use crate::random::OsRandom;
