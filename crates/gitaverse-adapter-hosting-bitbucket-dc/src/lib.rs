//! Gitaverse hosting adapter for Bitbucket Data Center and Server (layer L4):
//! `HostingProviderPort` over `HttpClientPort` (REST 1.0 with access tokens as `Bearer`),
//! feature F-117.
//!
//! Port of the TypeScript package `packages/adapter-hosting-bitbucket-dc`
//! (`@gitaverse/adapter-hosting-bitbucket-dc`, M-37), see `docs/management/rust-port-plan.md`
//! (wave 3). The port traits and records live in `gitaverse-ports` (TS copies them into the
//! package); the shared contract suite is `gitaverse_testing::contracts::hosting_provider`.
//! Helpers the six hosting adapters share (JavaScript `Date.parse` and URI-encoding semantics,
//! JSON readers, auth headers, backoff, cancellable sleep, the loopback test server) come from
//! `gitaverse-hosting-common`. Tests use recorded fixtures read in place from the TypeScript
//! package, an in-memory Data Center behind `HttpClientPort` and a loopback server, never a
//! live endpoint.
//!
//! As-built notes carried over from TypeScript (`index.ts`):
//!
//! 1. Issues: Data Center has no tracker, every `issues()` call is `Unsupported`
//!    (`details.feature: issues`). `create_repo` with `initialize` is `Unsupported`
//!    (`initializeRepository`); `pull_requests().list` with `assignee` is `Unsupported`
//!    (`assignee`). Labels and assignees of `pull_requests().create` are dropped.
//! 2. Repository id: `owner` is the project key (`~user` for personal projects), `name` the
//!    slug. `parse_remote_path` understands `[context/]scm/KEY/slug` and ssh `KEY/slug`. The
//!    factory's `matches` is false for every host (self-hosted only); a connection matches its
//!    configured host by name.
//! 3. `current_user` uses `/plugins/servlet/applinks/whoami` (Data Center has no `/user`
//!    endpoint) followed by `/users/{name}`; the result is cached for 60 s per token.
//! 4. `pull_requests().list` cannot filter by source branch server-side: `head` narrows the
//!    fetched page, which can therefore hold fewer than `per_page` items.
//! 5. Pagination cursors are the server's numeric `nextPageStart`. Repositories do not report
//!    an update time (`updated_at: 0`); listings leave `default_branch` empty (only `repo()`
//!    queries it).
//! 6. `checkout_ref` is `refs/pull-requests/N/from`, which Data Center keeps in the target
//!    repository.
//! 7. `pull_requests().review` posts the body, the line comments, then the participant status.
//!    Data Center has no atomic review: when a step fails, the comments already posted are
//!    deleted again (best effort, newest first, even after cancellation) and the error carries
//!    `details.partial`, `postedComments` and `rolledBackComments`; the status is never changed.

mod client;
mod factory;
mod mappers;
mod provider;
mod urls;
mod util;

#[cfg(test)]
mod test_util;

pub use client::{DEFAULT_RETRY, RetryOptions, parse_retry_after};
pub use factory::{BitbucketDcFactory, bitbucket_dc_provider, create_bitbucket_dc_provider};
pub use provider::{BitbucketDcProvider, PROVIDER_ID};
pub use urls::{ServerBase, parse_dc_remote_path, resolve_server_base, strip_userinfo};
