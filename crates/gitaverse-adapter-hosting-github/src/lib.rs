//! Gitaverse hosting adapter for GitHub.com, GitHub Enterprise Cloud (`*.ghe.com`) and GitHub
//! Enterprise Server (layer L4): `HostingProviderPort` over `HttpClientPort` (REST v3 plus
//! GraphQL, `Link`-header pagination, rate limits, retry with backoff, PAT and OAuth tokens).
//!
//! Port of the TypeScript package `packages/adapter-hosting-github`
//! (`@gitaverse/adapter-hosting-github`, module M-34), see `docs/management/rust-port-plan.md`
//! (wave 3). The port traits and records live in `gitaverse-ports` (TS copies them into the
//! package); the shared contract suite is `gitaverse_testing::contracts::hosting_provider`.
//! JavaScript semantics the adapter relies on (`Date.parse`, `Number`, `encodeURIComponent`,
//! `URLSearchParams`, `TextDecoder`), the JSON readers, backoff and the cancellable sleep come
//! from `gitaverse-hosting-common`.
//!
//! Public API (TS `index.ts`): [`GithubProviderFactory`] (TS `githubProvider`),
//! [`GithubProvider`], [`GITHUB_SCOPES`] (TS `githubScopes`), [`resolve_endpoints`] and
//! [`Endpoints`].
//!
//! Behaviour kept from TypeScript:
//!
//! - `pull_requests().list` leaves `review_state` as `None` and `mergeable` as `None` (the REST
//!   list does not carry them; `get` fills both through GraphQL). Filters by author, assignee,
//!   reviewer, free text or the `merged` state use the search API and then read each pull
//!   request in full (at most five at a time).
//! - `pull_requests().create` requests reviewers, labels and assignees in follow-up calls; if
//!   those fail the pull request is still returned and the failure is logged (no rollback).
//! - `repos` with a free-text `search` and member affiliation filters each fetched page
//!   locally.
//! - Cursors are page numbers, never URLs, so a token can never be sent to a foreign origin;
//!   redirects are followed only within the API origin.
//!
//! Logging uses `tracing` (`github.retry`, `github.graphql.skipped`,
//! `github.pr.reviewersFailed`, `github.pr.metadataFailed`, `github.pr.deleteBranchFailed`),
//! never with a token. Deviations from TypeScript are listed in `PARITY.md`.

mod client;
mod config;
mod errors;
mod factory;
mod mappers;
mod provider;
#[cfg(test)]
mod test_util;

pub use config::{Endpoints, resolve_endpoints};
pub use factory::{GITHUB_SCOPES, GithubProviderFactory};
pub use provider::GithubProvider;
