//! Gitaverse application layer (L3), integration core: hosting provider registry, accounts,
//! OAuth, pull requests, issues and decorations (features F-104–F-106, F-111–F-116, F-119,
//! F-123–F-125).
//!
//! Port of `packages/application/src/integrations` (TS module M-33). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-local`,
//! `gitaverse-app-remote`, `gitaverse-app-session` (the TS imports of `../<module>/index.js`), and
//! only on their public items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs). Providers are reached through
//! `HostingProviderPort`, the OAuth redirect through `LoopbackListenerPort`, tokens through
//! `CredentialStorePort`.
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `ports.ts` (`HostingProviderPort`, `ProviderFactory`, `ProviderContext`, the `Hosted*` records, `LoopbackListenerPort`, `SecureRandomPort`) | the traits and records of `gitaverse-ports` (port consolidation); the barrel's `export * from './ports.js'` is not repeated: dependants use `gitaverse_ports` directly |
//! | `ProviderRegistry.register` throws on a duplicate id | [`ProviderRegistry::register`] returns `PreconditionFailed`; the returned `Release` unregisters when dropped ([`Release::detach`](gitaverse_kernel::Release::detach) keeps the factory) |
//! | `registry.for(url, accounts)` | [`ProviderRegistry::provider_for`] (`for` is a keyword) |
//! | `RemoteMatcher.match` / `AccountService.match` | [`RemoteMatcher::match_all`] / [`AccountService::match_owner`] (`match` is a keyword) |
//! | `ProviderContext.token` closure, `ProviderRegistryDeps.token` | `gitaverse_ports::TokenSource`, [`AccountTokenSource`] |
//! | `Pick<RemoteService, ...>`, `Pick<FetchService, 'fetch'>`, `Pick<BranchService, ...>`, `Pick<WorktreeService, 'add'>` | [`RemoteLister`], [`RemoteCommands`], `gitaverse_app_remote::RemoteFetcher`, [`BranchCommands`], [`WorktreeCommands`] (implemented by the real services) |
//! | `accounts: { list }`, `Pick<AccountService, 'connect'>`, `TokenRefresher` closure, `Pick<DefaultTrackerService, 'links'>` | [`AccountLister`], [`AccountConnector`], [`TokenRefresher`], [`IssueLinkSource`] |
//! | `OAuthFlow { info, result, cancel }` | [`OAuthFlow`]: [`OAuthFlow::result`] is the flow itself (a `Send + 'static` future the host awaits or spawns; nothing is spawned here) |
//! | `OAuthFlowKind \| 'auto'` | `Option<`[`OAuthFlowKind`]`>` (`None` is `auto`) |
//! | `PullRequestService.checkout(session, number \| pr)` | [`PullRequestTarget`] (`From<u64>`, `From<HostedPullRequest>`) |
//! | `PullRequestListQuery extends HostedPrQuery` | [`PullRequestListQuery`] with a `query` field |
//! | `BranchFromIssueRequest extends BranchNameOptions` | [`BranchFromIssueRequest`] with a `naming` field |
//! | `CommandResult<BranchCreateResult> \| CommandResult<CheckoutResult>` | [`BranchFromIssueCreated`] |
//! | `{ repoId } \| 'all'` | [`TrackerScope`] |
//! | `EventBus<...Events>` | [`AccountEvent`], [`OAuthEvent`], [`CircuitEvent`], [`ProviderRegistryEvent`], [`PrDecorationEvent`] (`name()` gives the TS event names) |
//! | `Logger` | `tracing` |
//! | `createIntegrationServices` | [`create_integration_services`] (returns `PreconditionFailed` for duplicate provider ids) |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None: dependants import only the items of the TS barrel (`index.ts`), which this crate
//! re-exports at its root under their Rust names (rust-coding-standards.md §4). The test
//! fixtures (`__fixtures__`) are used by this module's tests only and live in `tests/support/`.

// Tests assert emptiness with `assert!(x.is_empty())`, as the TS suites do.
#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        reason = "plain emptiness assertions in tests, as in gitaverse-testing"
    )
)]

mod accounts;
mod branch_from_issue;
mod circuit_breaker;
mod decorations;
mod documents;
mod facades;
mod integration_services;
mod issues;
mod oauth;
mod pull_requests;
mod ref_fetcher;
mod registry;
mod remote_matcher;
mod remote_url;
mod sha256;
mod support;
mod trackers;

pub use accounts::{
    ACCOUNTS_DOCUMENT_NAME, ACCOUNTS_DOCUMENT_VERSION, AccountConnector, AccountEvent,
    AccountLister, AccountPatch, AccountService, AccountServiceDeps, ConnectAccountRequest,
    OAuthTokenSet, TokenRefresher, account_id, token_url,
};
pub use branch_from_issue::{
    BranchFromIssue, BranchFromIssueCreated, BranchFromIssueDeps, BranchFromIssueRequest,
    BranchFromIssueResult, BranchNameContext, BranchNameOptions, BranchSeparator,
    DEFAULT_BRANCH_TEMPLATE, issue_branch_type, render_branch_name,
};
pub use circuit_breaker::{
    CircuitBreaker, CircuitBreakerOptions, CircuitEvent, CircuitState, FailurePredicate,
    is_circuit_open, is_transient_failure, with_circuit_breaker,
};
pub use decorations::{
    PrBranchEntry, PrDecorationEvent, PrDecorationLoader, PrDecorationLoaderDeps,
    PrDecorationProvider, PrDecorationSnapshot,
};
pub use facades::{BranchCommands, RemoteCommands, WorktreeCommands};
pub use integration_services::{
    IntegrationServices, IntegrationServicesDeps, create_integration_services,
};
pub use issues::{
    IssueCreateRequest, IssueListQuery, IssueService, IssueServiceDeps, IssueTracker,
};
pub use oauth::{
    OAuthClient, OAuthClientSource, OAuthEvent, OAuthFlow, OAuthFlowInfo, OAuthFlowKind,
    OAuthService, OAuthServiceDeps, OAuthStartRequest, PkcePair, create_pkce, pkce_challenge,
    safe_equal, with_query,
};
pub use pull_requests::{
    PullRequestCheckoutMode, PullRequestCheckoutOptions, PullRequestCheckoutResult,
    PullRequestCreateRequest, PullRequestFilter, PullRequestListQuery, PullRequestRefFetcher,
    PullRequestService, PullRequestServiceDeps, PullRequestTarget, default_worktree_path,
    fork_remote_name,
};
pub use ref_fetcher::remote_port_ref_fetcher;
pub use registry::{
    AccountAuth, AccountTokenSource, HostingAccount, ProviderRegistry, ProviderRegistryDeps,
    ProviderRegistryEvent, ProviderResolution, match_account,
};
pub use remote_matcher::{HostedRemote, RemoteLister, RemoteMatcher, RemoteMatcherDeps};
pub use remote_url::{
    ParsedRemoteUrl, generic_repo_id, parse_remote_url, repo_full_name, repo_id_of_remote,
    same_repo,
};
pub use trackers::{
    DefaultTrackerService, IssueLink, IssueLinkSource, IssueTrackerConfig, IssueTrackerSource,
    MAX_ISSUE_LINKS_PER_REPO, TRACKERS_DOCUMENT_NAME, TRACKERS_DOCUMENT_VERSION, TrackerScope,
    TrackerSetting,
};
