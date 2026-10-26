//! Gitaverse hosting adapter for Bitbucket Cloud (layer L4): `HostingProviderPort` over
//! `HttpClientPort` (REST 2.0).
//!
//! Port of the TypeScript package `packages/adapter-hosting-bitbucket-cloud`
//! (`@gitaverse/adapter-hosting-bitbucket-cloud`, module M-36), see
//! `docs/management/rust-port-plan.md` (wave 3). The port traits and records live in
//! `gitaverse-ports` (TS copies them into `provider-types.ts`); the shared contract suite is
//! `gitaverse_testing::contracts::hosting_provider`. Helpers the six hosting adapters share
//! (JavaScript `Date.parse` and URI-encoding semantics, JSON readers, auth headers, backoff,
//! cancellable sleep) come from `gitaverse-hosting-common`.
//!
//! Behaviour kept from the TypeScript package (its `index.ts` notes):
//!
//! 1. Credentials: a stored token containing `:` is an app password (`user:app_password`, HTTP
//!    Basic); anything else is an OAuth 2 access token (Bearer). The header is a `Secret`.
//! 2. Bitbucket has no pull request labels or assignees, no checkout ref and no templates API:
//!    labels and assignees are `Unsupported` (`details.feature`), `checkout_ref` is `None` and
//!    `templates()` is empty. Issues have one assignee and no labels.
//! 3. `mergeable` is always `None`. `expected_head_sha` is checked against a fresh read of the
//!    pull request just before merging (Bitbucket has no atomic guard).
//! 4. Retry with backoff (3 attempts, 200 ms then 800 ms, on the injected clock) applies to GET
//!    and HEAD only: transport `Io`, 502/503/504 and rate limits that ask for at most 5 s.
//!    Writes never retry. `opts.timeout` is one deadline per public operation (every request,
//!    retry wait and merge poll).
//! 5. Credentials never leave the API origin: pagination cursors, task links and redirects that
//!    point elsewhere are refused.
//! 6. `review` posts line comments, the body, then approves or requests changes; on a failure it
//!    deletes the comments already posted and reports `details.partial`.
//! 7. OAuth endpoints are the documented authorize and token URLs; there is no device flow.
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

mod api;
mod errors;
mod factory;
mod json;
mod mappers;
mod provider;
mod syntax;

pub use api::DEFAULT_API_BASE;
pub use factory::{BitbucketCloudFactory, OAUTH_SCOPES};
pub use provider::{BitbucketCloudProvider, DEFAULT_HOSTS, PROVIDER_ID};
