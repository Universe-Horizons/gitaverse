//! Gitaverse hosting adapter for Gitea and Forgejo (layer L4): `HostingProviderPort` over
//! `HttpClientPort` (REST API v1, personal access tokens). Feature F-118.
//!
//! Port of the TypeScript package `packages/adapter-hosting-gitea`
//! (`@gitaverse/adapter-hosting-gitea`, module M-39), see `docs/management/rust-port-plan.md`
//! (wave 3). The port traits and records live in `gitaverse-ports` (TS copies them into the
//! package); the shared contract suite is `gitaverse_testing::contracts::hosting_provider`.
//! JavaScript semantics the TypeScript code relies on (`Date.parse`, `Number`,
//! `encodeURIComponent`, `URLSearchParams`, `TextDecoder`) and the cancellable backoff sleep come
//! from `gitaverse-hosting-common`. Every request goes through `HttpClientPort`, so the host's
//! proxy and CA settings apply; tests use an in-memory Gitea behind a fake `HttpClientPort` or a
//! loopback server, never a live endpoint. Deviations from TypeScript are listed in `PARITY.md`.
//!
//! As-built notes (the TypeScript package header):
//!
//! 1. Exports: [`GiteaProviderFactory`] (TS `giteaProvider`), [`GiteaProvider`] (direct
//!    construction and a custom `id`, for example a Forgejo-labelled connection) with
//!    [`GiteaProviderOptions`] and [`RetryPolicy`], and [`resolve_endpoints`] with
//!    [`Endpoints`].
//! 2. Gitea has no server-side filter for pull request `assignee`, `reviewer`, `head`, `base`
//!    and `search`, nor for the `merged` state: they are applied to each page, so a page may
//!    hold fewer than `per_page` items while `next_cursor` still points on. `search` is a
//!    case-insensitive substring match on title and body (Gitea has no PR search syntax); for
//!    repositories it is `/repos/search`. Gitea clamps `per_page` to its `MAX_RESPONSE_ITEMS`
//!    (50 by default).
//! 3. Drafts are the `WIP:` title prefix (Gitea's default and Forgejo's); `title` is returned
//!    without it and `draft` is true. `warning` commit statuses map to `Pending` (not green).
//! 4. `pull_requests().get` also reads the review list (open pull requests only) for
//!    `review_state`; the list view derives only `ReviewRequired` from the requested reviewers.
//! 5. Multi-step writes roll back: a `pull_requests().create` whose reviewer request fails
//!    closes the new pull request again and returns the reviewer error; an `issues().update`
//!    whose label write fails restores the previous title, body, state and assignees.
//! 6. Pull request templates are found by reading the root, `.gitea`, `.github` and `docs`
//!    directories (`PULL_REQUEST_TEMPLATE[.md|.txt]` is `default`; a `PULL_REQUEST_TEMPLATE/`
//!    directory yields one template per file), at most 20.
//! 7. OAuth: authorization code with PKCE against `<web>/login/oauth/*`; Gitea has no device
//!    flow. The OAuth application (client id) is registered per server, so the host supplies
//!    it.
//! 8. `parse_remote_path` takes the last two path segments as `owner/name`, so remotes of a
//!    sub-path installation (`https://example.com/gitea/owner/name.git`) are recognised.
//! 9. `pull_requests().merge` with `expected_head_sha` (full or abbreviated) checks it against
//!    the pull request first and sends the full head as `head_commit_id` (Gitea compares it
//!    exactly).

mod client;
mod config;
mod errors;
mod factory;
mod mappers;
mod provider;

#[cfg(test)]
mod props;
#[cfg(test)]
mod test_util;

pub use client::RetryPolicy;
pub use config::{Endpoints, normalize_host, resolve_endpoints};
pub use factory::{GITEA_SCOPES, GiteaProviderFactory};
pub use provider::{GiteaProvider, GiteaProviderOptions};
