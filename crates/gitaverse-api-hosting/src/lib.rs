//! Gitaverse `hosting` method group (layer L5): the port of `packages/api-hosting`
//! (`@gitaverse/api-hosting`, module M-40), the 0.5 functionality: hosting providers and
//! accounts (several per provider, F-111), OAuth sign-in with PKCE loopback and device flow
//! reported as events (F-102, F-103), repositories, forks, repository creation and SSH key
//! upload of an account, and for an open repository its hosted remotes, pull requests (list,
//! create, merge, review, diff, checkout including worktrees and forks, F-104 to F-106,
//! F-114), CI status and decorations (F-119), the issue tracker setting (F-125) and issues
//! with branch-from-issue (F-123).
//!
//! The rules every group follows are in rust-coding-standards.md §14. The group depends only
//! on `gitaverse-api` and the application layer, never on another group.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `hostingMethods(deps)`, `HostingDeps` | [`hosting_methods`], [`HostingDeps`] |
//! | `HostingApiServices` (a `Pick` of `IntegrationServices`) | [`HostingApiServices`]: one trait object per member ([`HostingRegistryApi`], [`HostingAccountsApi`], ...), [`HostingApiServices::from_integration`] |
//! | `sessions: Pick<RepositoryRegistry, 'get'>` | [`HostingSessions`] |
//! | `hostingMethodNames`, `hostingEventNames` | [`HOSTING_METHOD_NAMES`], [`HOSTING_EVENT_NAMES`] |
//! | `bridgeEvents(services, sink)` | [`bridge_events`] over the three event buses |
//! | `hostingSchemas`, `HostingMethods`, `HostingEvents` | the marker types of [`methods`] and [`events`] with the wire types of this crate's root |
//! | `hostingDto`, `redactedText` | the [`dto`] module, [`dto::redacted_text`] |
//! | `hasControl`, `maxBodyChars`, `maxDiffChars`, `maxListItems` | [`has_control`], [`MAX_BODY_CHARS`], [`MAX_DIFF_CHARS`], [`MAX_LIST_ITEMS`] |
//! | `accountSchema` | [`HostingAccountDto`] |
//! | `HostingCoreMethods`, `HostingCoreEvents` | nothing: a client is typed per call by marker |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`. The most visible: the
//! OAuth flow that `hosting.oauth.start` begins runs on a group task (the server spawns it on
//! the host's spawner), since a handler never spawns.

pub mod dto;
pub mod events;
mod group;
pub mod methods;
mod rules;
mod schemas;
mod services;

pub use group::{
    HOSTING_EVENT_NAMES, HOSTING_METHOD_NAMES, HostingDeps, bridge_events, hosting_methods,
};
pub use rules::{MAX_BODY_CHARS, MAX_DIFF_CHARS, MAX_LIST_ITEMS, has_control};
pub use schemas::*;
pub use services::{
    HostingAccountsApi, HostingApiServices, HostingBranchFromIssueApi, HostingDecorationsApi,
    HostingIssuesApi, HostingMatcherApi, HostingOAuthApi, HostingPullRequestsApi,
    HostingRegistryApi, HostingSessions, HostingTrackersApi,
};
