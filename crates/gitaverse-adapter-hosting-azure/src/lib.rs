//! Gitaverse hosting adapter for Azure DevOps (layer L4): `HostingProviderPort` for Azure DevOps
//! Services (`dev.azure.com`, legacy `*.visualstudio.com`) and Azure DevOps Server (`base_url`),
//! over REST 7.1 through the injected `HttpClientPort`. PATs (Basic) and Entra ID OAuth tokens
//! (Bearer, recognised by their JWT shape) are both accepted from `ProviderContext::token`.
//!
//! Port of the TypeScript package `packages/adapter-hosting-azure`
//! (`@gitaverse/adapter-hosting-azure`, M-38), see `docs/management/rust-port-plan.md` (wave 3).
//! The port traits and records live in `gitaverse-ports` (TS copies them into the package); the
//! shared contract suite is `gitaverse_testing::contracts::hosting_provider`. Helpers the six
//! hosting adapters share (JavaScript `Number` and URI-encoding semantics, JSON readers, auth
//! headers, backoff, cancellable sleep) come from `gitaverse-hosting-common`.
//!
//! Behaviour the TypeScript package documents, kept here:
//!
//! 1. Repository ids are `{ owner: "<organization>/<project>", name }` (`collection/project` on
//!    Server); `create_repo` therefore needs `owner`, and `forks().create` accepts a project
//!    name.
//! 2. Azure has no repository description or visibility (the project's applies), no pull
//!    request assignees (non-empty `assignees` and the `assignee` filter are `Unsupported`) and
//!    no ref that holds a pull request head, so `checkout_ref` is `None`. Work items back the
//!    issues (one assignee, tags as labels, HTML descriptions converted to text); suggestions
//!    in review comments are rendered as fenced blocks. `upload_ssh_key` is `Unsupported` (no
//!    public API).
//! 3. The pull request diff is assembled locally from iteration changes and file contents (no
//!    patch endpoint exists), capped at 500 files, 2 MiB per file (larger: "Binary files
//!    differ") and 32 MiB in total (`PreconditionFailed`, `reason: tooLarge`).
//! 4. Merge completion is asynchronous on Azure; `merge` polls for about 12 s and returns
//!    `{ merged: false, sha: None }` when the server is still working.
//! 5. Without a token, `current_user` is `AuthFailed`; other reads try anonymously (public
//!    projects).
//!
//! Tests use the recorded fixtures of the TypeScript package (read in place), an in-memory
//! Azure DevOps behind `gitaverse_testing::FakeHttpClient`, and a loopback server; never a live
//! endpoint.

mod api;
mod ci;
mod errors;
mod issues;
mod json;
mod mappers;
mod provider;
mod pull_requests;
mod remote_path;
mod repos;
mod transport;
mod unified_diff;
mod util;

#[cfg(test)]
mod test_clock;

#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod api_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod issues_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod json_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod mappers_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod remote_path_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod repos_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod transport_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::unnecessary_wraps,
    clippy::format_collect,
    reason = "test style: plain emptiness assertions, fixture helpers shaped like the TS ones"
)]
mod unified_diff_tests;

pub use provider::{
    AzureProvider, AzureProviderFactory, AzureProviderOptions, create_azure_provider,
};
pub use remote_path::{is_azure_cloud_host, parse_azure_remote_path};
pub use transport::RetryPolicy;
