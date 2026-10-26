//! Gitaverse hosting adapter for GitLab.com and self-managed GitLab (layer L4):
//! `HostingProviderPort` over `HttpClientPort` (REST API v4, F-103, F-110).
//!
//! Port of the TypeScript package `packages/adapter-hosting-gitlab`
//! (`@gitaverse/adapter-hosting-gitlab`, module M-35), see `docs/management/rust-port-plan.md`
//! (wave 3). The port traits and records live in `gitaverse-ports` (TS copies them into the
//! package); the shared contract suite is `gitaverse_testing::contracts::hosting_provider`.
//! Helpers the six hosting adapters share (JavaScript `Date.parse` and URI-encoding semantics,
//! JSON readers, the `Authorization` value, backoff, cancellable sleep) come from
//! `gitaverse-hosting-common`. Tests use recorded fixtures read in place from the TypeScript
//! package and a fake `HttpClientPort` or a loopback server, never a live endpoint.
//!
//! PAT and OAuth tokens are both sent as `Authorization: Bearer`; SSH key upload is
//! `POST /user/keys`. Behaviour kept from TypeScript:
//!
//! - [`create_gitlab_provider`] takes a [`RetryPolicy`] (attempts, backoff, longest
//!   `Retry-After` waited for); [`gitlab_provider`] uses [`DEFAULT_RETRY_POLICY`].
//! - Cursors are `p<page>` (GitLab offset pagination, `x-next-page`).
//! - Requests never follow redirects (the token must not travel to another origin); a 3xx is an
//!   `Io` error that names the base URL as the likely cause.
//! - Limits of the GitLab REST API, surfaced as documented behaviour:
//!   - `review` with `RequestChanges` is `Unsupported` (`details.feature`
//!     `review.requestChanges`); there is no REST endpoint for it.
//!   - A review posts line comments, then the summary note, then the approval; a failure part
//!     way leaves the earlier ones posted and reports `details.postedComments` (and, when the
//!     approval fails, `details.postedSummary`).
//!   - `merge` resolves an abbreviated `expected_head_sha` to the full head first (GitLab
//!     compares `sha` exactly).
//!   - `merge` with `Rebase` rebases first (polling up to 20 s), then merges the new head;
//!     GitLab applies the project's merge method otherwise.
//!   - `pull_requests().list` filters `head` by branch name only (`owner:` is ignored).
//!   - `review_state` of a listing comes from `detailed_merge_status` only; `get` also reads
//!     the approvals (best effort).
//!   - Labels must not contain commas (the API takes a comma-separated list).
//!   - `diff` uses `raw_diffs` and falls back to rendering `/changes` on older servers.
//!
//! Logging: one `debug` event `gitlab request` per attempt with `method`, `path`, `attempt`
//! and `status` (the HTTP status, or the error code of a failed transport); never the token,
//! the query or a body.

mod client;
mod errors;
mod mappers;
mod oauth;
mod provider;
mod urls;

use std::sync::Arc;

use gitaverse_ports::{
    HostingProviderPort, OAuthEndpoints, ProviderContext, ProviderFactory, RemotePathInput,
    RemotePathMatch,
};

pub use client::{DEFAULT_RETRY_POLICY, GitlabClient, RetryPolicy};
pub use errors::{RawResponse, map_http_error, parse_retry_after};
pub use oauth::{GITLAB_SCOPES, gitlab_oauth, parse_gitlab_remote_path};
pub use provider::GitlabProvider;
pub use urls::Bases;

/// Options of [`create_gitlab_provider`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GitlabProviderOptions {
    /// The retry policy of every connection the factory creates.
    pub retry: RetryPolicy,
}

/// The GitLab provider factory (GitLab.com and self-managed).
#[derive(Debug, Clone)]
pub struct GitlabProviderFactory {
    retry: RetryPolicy,
    default_hosts: Vec<String>,
}

/// Builds the GitLab factory; the retry policy applies to every connection it creates.
pub fn create_gitlab_provider(options: GitlabProviderOptions) -> GitlabProviderFactory {
    GitlabProviderFactory {
        retry: options.retry,
        default_hosts: vec!["gitlab.com".to_owned()],
    }
}

/// The GitLab provider factory with the default retry policy (TS `gitlabProvider`).
pub fn gitlab_provider() -> GitlabProviderFactory {
    create_gitlab_provider(GitlabProviderOptions::default())
}

impl ProviderFactory for GitlabProviderFactory {
    fn id(&self) -> &str {
        provider::GITLAB_ID
    }

    fn display_name(&self) -> &'static str {
        "GitLab"
    }

    fn default_hosts(&self) -> &[String] {
        &self.default_hosts
    }

    fn matches(&self, host: &str) -> bool {
        let lower = host.to_lowercase();
        lower.strip_suffix(":443").unwrap_or(&lower) == "gitlab.com"
    }

    fn parse_remote_path(&self, input: &RemotePathInput) -> RemotePathMatch {
        parse_gitlab_remote_path(input)
            .map_or(RemotePathMatch::NotARepository, RemotePathMatch::Repo)
    }

    fn oauth(&self, host: &str, base_url: Option<&str>) -> Option<OAuthEndpoints> {
        gitlab_oauth(host, base_url)
    }

    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        Arc::new(GitlabProvider::new(GitlabClient::new(ctx, self.retry)))
    }
}

#[cfg(test)]
mod test_harness;

#[cfg(test)]
mod client_tests;
#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod props;
#[cfg(test)]
mod provider_read_tests;
#[cfg(test)]
mod provider_write_tests;
