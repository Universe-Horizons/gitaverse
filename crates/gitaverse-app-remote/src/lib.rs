//! Gitaverse application layer (L3), remote services: remotes, fetch with undo, auto-fetch, pull
//! strategies, push with upstream creation and lease suggestion, clone, the credential request
//! flow, proxy/CA settings, LFS basics and commit-and-push (features F-052, F-068, F-071–F-082,
//! F-084).
//!
//! Port of `packages/application/src/remote` (TS module M-27). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-local`,
//! `gitaverse-app-session` (the TS imports of `../<module>/index.js`), and only on their public
//! items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs). Network commands run through `RemotePort`.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `ports.ts` (structural copies of `RemotePort`, `CredentialStorePort`, `AskpassStarterPort`, `PullMergePort`, `PullRebasePort`) | the traits of `gitaverse-ports` (`MergePort`, `RebasePort` for the pull subsets); not re-exported here |
//! | `remoteCommandKinds`, `RemoteCommandParams[K]`, `RemoteCommandResults[K]` | [`REMOTE_COMMAND_KINDS`]; one params and one result type per kind ([`PullParams`], [`PushOutcome`], ...) |
//! | `RemoteHandler<K>` | not ported: each handler implements `gitaverse_app_commands::CommandHandler` with its own associated types |
//! | `string[] \| 'all'` | `gitaverse_ports::FetchRemotes` (JSON `"all"` or a list), [`TagSelection`] |
//! | `force: 'lease' \| false` | [`PushForce`] |
//! | `setUpstream?: boolean \| { remote, branch }` | [`PushUpstream`] |
//! | `.optional().nullable()` fields | `PushParams::expect` is a `gitaverse_ports::LeaseExpect`, `RemoteSetUrlResult::previous` a [`PreviousUrl`], `GitProxyChange` fields [`ConfigChange`] (absent / `null` / value) |
//! | `NetworkCallOptions extends RunOptions` (`onProgress`) | [`NetworkCallOptions`] (`run`, `on_progress`) |
//! | `Pick<FetchService, 'fetch'>` (auto-fetch) | [`RemoteFetcher`] |
//! | `CredentialResponse` union | [`CredentialResponse`] (`Credentials` / `HostKey`) |
//! | `CredentialScope.release()` | `Drop` (and [`CredentialScope::release`]) |
//! | `EventBus<CredentialFlowEvents>`, `EventBus<AutoFetchEvents>` | [`CredentialFlowEvent`], [`AutoFetchEvent`] (`name()` gives the TS event names) |
//! | `retryInMs: -1` (auto-fetch stopped) | `retry_in: None` |
//! | `CloneService.clone` | [`CloneService::clone_repository`] (`clone` is `Clone::clone`) |
//! | `LfsService.track` / `untrack` results `{ added }` / `{ removed }` | the pattern lists |
//! | `Logger` | `tracing` |
//!
//! The auto-fetch scheduler never spawns: its fetches are background futures the host drives
//! with [`AutoFetchScheduler::run`] (rust-coding-standards.md §13.2).
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Items other crates need beyond the TS barrel
//!
//! - [`remote_internal`]: the ref replay of fetch and pull undo (TS `internal/ref-changes.ts`),
//!   `readRefs`, `withNetworkOptions`/`runNetwork` and the remote name check (TS
//!   `internal/network.ts`, `internal/support.ts`). Outside the TS barrel; public for the
//!   ported tests (integration tests, `tests/`), which TS imports from the module's internal
//!   files.
//!
//! The test fixtures that the tests of integrations import from this module
//! (`__fixtures__/real.ts`) are ported into `gitaverse_application_testing::remote` (feature
//! `remote`).

// Tests assert emptiness with `assert!(x.is_empty())`, as the TS suites do.
#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        reason = "plain emptiness assertions in tests, as in gitaverse-testing"
    )
)]

mod auto_fetch;
mod composite;
mod credential_flow;
mod handlers;
mod lfs_service;
mod network;
mod proxy_service;
mod ref_changes;
mod remote_services;
mod services;
mod strategy;
mod support;
mod types;

pub use auto_fetch::{
    AutoFetchConfig, AutoFetchEvent, AutoFetchScheduler, AutoFetchSchedulerDeps, AutoFetchStatus,
};
pub use composite::{
    CompositeCommand, CompositeResult, CompositeStatus, CompositeStep, CompositeStepOutcome,
};
pub use credential_flow::{
    CredentialContext, CredentialFlowEvent, CredentialOutcome, CredentialRemember,
    CredentialRequestEvent, CredentialRequestFlow, CredentialRequestFlowDeps, CredentialResponse,
    CredentialScope,
};
pub use handlers::{
    RemoteHandlerDeps, register_remote_handlers, remote_handlers, tracking_ref_of,
    with_lease_suggestion,
};
pub use lfs_service::{
    LFS_ATTRIBUTES, LfsPatternsAdded, LfsPatternsRemoved, LfsService, LfsServiceDeps,
    add_lfs_patterns, is_valid_lfs_pattern, remove_lfs_patterns,
};
pub use network::{NetworkGate, NetworkRuntime, ProgressListener, ProxySource};
pub use proxy_service::{
    ConfigChange, GitProxyChange, GitProxyConfig, ProxyService, is_valid_proxy_url,
    validate_proxy_settings,
};
pub use remote_services::{RemoteServices, RemoteServicesDeps, create_remote_services};
pub use services::{
    CloneCallOptions, CloneService, CloneServiceDeps, DeleteRemoteRefsRequest, FetchCallOptions,
    FetchOutcome, FetchRequest, FetchService, LsRemoteRequest, NetworkCallOptions, PullRequest,
    PullService, PushRequest, PushService, PushTagsRequest, PushUpstream, RemoteAddRequest,
    RemoteFetcher, RemoteService, RemoteServiceDeps,
};
pub use strategy::{
    PullConfig, PullStrategy, PullStrategySource, parse_git_bool, select_pull_strategy,
};
pub use types::*;

/// Helpers outside the TS barrel (TS `remote/internal/*`) that the ported tests import
/// directly. Public for the integration tests in `tests/` and for hosts that need the same
/// building blocks.
pub mod remote_internal {
    pub use crate::network::{NetworkCall, run_network, with_network_options};
    pub use crate::ref_changes::{ReplayDirection, replay_ref_changes};
    pub use crate::support::{INTERNAL_REF_PREFIX, is_valid_remote_name, read_refs};
}
