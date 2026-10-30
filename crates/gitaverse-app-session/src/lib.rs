//! Gitaverse application layer (L3), repository sessions: registry, reader-writer lock,
//! generations, caches, refresh, watcher fan-out, resource governance and engine composition
//! (architecture.md §9).
//!
//! Port of `packages/application/src/session` (TS module M-12). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on no other application module.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `GenerationClock` | [`GenerationClock`] |
//! | `RepoLock` (interface) and `SessionRepoLock` | [`RepoLock`] (one struct, closure-scoped `snapshot_read`/`worktree_read`/`write` over RAII holds), [`RepoWriteOptions`], [`RepoLockDeps`] |
//! | `SessionCaches`, `liveCacheKeyPrefix`, `sessionCacheAreas`, `CommitDetails`, `SessionCacheName` | [`SessionCaches`] (`load_refs`/`load_status`/`load_op_state` for `load(name)`), [`LIVE_CACHE_KEY_PREFIX`], [`session_cache_areas`], [`CommitDetails`], [`SessionCacheName`] |
//! | `PathClassifier`, `PathClassification` | [`PathClassifier`], [`PathClassification`] |
//! | `RefreshScheduler`, `RefreshChange`, `RefreshSchedulerDeps`/`Options`, `RefreshStats` | same names |
//! | `SessionCore` (interface), `RepositorySession` | [`SessionCore`] (a struct of shared handles), [`RepositorySession`] (derefs to its core; built only by the registry) |
//! | `RepoEventMap` | [`RepoEvent`] (variants named after the TS events, `name()`) |
//! | `WatcherHub`, `WatchedSession` | [`WatcherHub`], trait [`WatchedSession`] |
//! | `ResourceGovernor`, `visibilityWeights`, `GovernedSession` | [`ResourceGovernor`], [`visibility_weight`], trait [`GovernedSession`] |
//! | `createCompositeEngine` | [`create_composite_engine`] over [`PartialEngine`]s |
//! | `CommitGraphMaintenance`, `MaintainedSession` | [`CommitGraphMaintenance`], trait [`MaintainedSession`] |
//! | `RepositoryRegistry`, `EngineFactory`, `OpenOptions`, `RegistryEvents`, `RepoSummary` | same names ([`RegistryEvent`] for the events) |
//!
//! # Background work
//!
//! TypeScript starts follow-up work with `void promise` (a debounced refresh, the refresh after
//! a write, status reloads, the idle `update-index --refresh`, worktree watch restarts,
//! commit-graph writes). Libraries never spawn (rust-coding-standards.md §9, §13.2): that work
//! goes to a [`BackgroundTasks`] set, and the host spawns `RepositoryRegistry::run` (or
//! `RefreshScheduler::run`, `CommitGraphMaintenance::run`). APIs that wait for work they started
//! (`force_refresh`, `WatcherHub::attach`, `CommitGraphMaintenance::when_idle`) run it themselves.
//!
//! # Items other crates need beyond the TS barrel
//!
//! - [`BackgroundTasks`]: the Rust form of the TS event loop's background promises; hosts and
//!   test harnesses (`gitaverse-application-testing`) drive it (`RepositoryRegistry::run`).
//! - `RepositorySession::unregistered`: a session no registry owns, for the test fakes of the
//!   modules above (TS tests cast structural fakes to `RepositorySession`).
//! - [`PartialEngine`], [`SessionCoreInit`], [`RepoLockDeps`], [`SessionValueCache`],
//!   [`SessionCached`], [`CommitDetailsCache`], [`LiveKeyLru`], [`DiffValue`], [`RegistryEvent`],
//!   [`CatFileStats`]: Rust forms of TS barrel types (construction parameters, field types).
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

// Tests assert emptiness with `assert!(x.is_empty())`, as the TS suites do (and as
// `gitaverse-testing` allows crate-wide).
#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        reason = "plain emptiness assertions in tests, as in gitaverse-testing"
    )
)]

mod commit_graph_maintenance;
mod composite_engine;
mod fingerprint;
mod generation_clock;
mod path_classifier;
mod paths;
mod refresh_scheduler;
mod repo_lock;
mod repository_registry;
mod repository_session;
mod resource_governor;
mod session_caches;
mod session_types;
mod tasks;
mod watcher_hub;

#[cfg(test)]
mod props;
#[cfg(test)]
mod test_harness;

pub use commit_graph_maintenance::{CommitGraphMaintenance, MaintainedSession};
pub use composite_engine::{PartialEngine, create_composite_engine};
pub use generation_clock::GenerationClock;
pub use path_classifier::{PathClassification, PathClassifier};
pub use refresh_scheduler::{
    DEGRADED_UNTRACKED, DEGRADED_WATCH, DEGRADED_WORKTREE_WATCH, MAX_ECHO_PATHS_PER_AREA,
    RefreshChange, RefreshScheduler, RefreshSchedulerDeps, RefreshSchedulerOptions, RefreshStats,
};
pub use repo_lock::{
    LOCK_HOLD_METRIC, LOCK_PREEMPTED_METRIC, RepoLock, RepoLockDeps, RepoWriteOptions,
};
pub use repository_registry::{
    EngineFactory, OpenOptions, RegistryEvent, RepoSummary, RepositoryRegistry,
    RepositoryRegistryDeps,
};
pub use repository_session::{RepositorySession, SessionCore, SessionCoreInit};
pub use resource_governor::{
    CatFileStats, GovernedSession, GovernedSessionStats, ResourceGovernor, ResourceGovernorOptions,
    ResourceGovernorStats, visibility_weight,
};
pub use session_caches::{
    CommitDetails, CommitDetailsCache, DETAILS_MAX_BYTES, DiffValue, LIVE_CACHE_KEY_PREFIX,
    LiveKeyLru, SessionCacheName, SessionCached, SessionCaches, SessionCachesOptions,
    SessionCachesStats, SessionValueCache, session_cache_areas,
};
pub use session_types::{
    CommitGraphState, RefreshCause, RepoChanged, RepoEvent, RepoLockEvent, RepoLockState,
    SessionVisibility,
};
pub use tasks::BackgroundTasks;
pub use watcher_hub::{WatchedSession, WatcherHub, WatcherHubStats};
