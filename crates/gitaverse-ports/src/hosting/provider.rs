//! The hosting provider port and its factory (plug-in point). Port of the port half of
//! `packages/application/src/integrations/ports.ts`.
//!
//! TypeScript groups some methods in member objects (`provider.forks.list`,
//! `provider.pullRequests.merge`, `provider.issues.get`). Rust keeps that shape with accessor
//! methods returning trait objects ([`HostingProviderPort::forks`],
//! [`HostingProviderPort::pull_requests`], [`HostingProviderPort::issues`]); an implementation
//! usually implements the group traits on itself and returns `self`.

use std::fmt;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use serde::{Deserialize, Serialize};

use super::records::{
    HostedCiStatus, HostedForkSpec, HostedIssue, HostedIssuePatch, HostedIssueQuery,
    HostedIssueSpec, HostedMergeResult, HostedMergeSpec, HostedPage, HostedPageQuery,
    HostedPrQuery, HostedPrSpec, HostedPrTemplate, HostedPullRequest, HostedRepo, HostedRepoId,
    HostedRepoQuery, HostedRepoSpec, HostedReview, HostedReviewSpec, HostedSshKey, HostedUser,
};
use crate::os::clock::ClockPort;
use crate::os::http::HttpClientPort;

/// Forks of a repository (TS `HostingProviderPort['forks']`).
pub trait HostingForks: Send + Sync {
    /// The forks of `repo`.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        page: &'a HostedPageQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>>;

    /// Forks `repo`.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>>;
}

/// Pull requests of a repository (TS `HostingProviderPort['pullRequests']`).
pub trait HostingPullRequests: Send + Sync {
    /// Lists pull requests.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedPrQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>>;

    /// One pull request.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown number, and the conventions of the module.
    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>>;

    /// Opens a pull request.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`alreadyExists`) for a duplicate, `InvalidArgument`, and the
    /// conventions of the module.
    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>>;

    /// Merges a pull request.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`headChanged`, `notMergeable`, `draft`), and the conventions of
    /// the module.
    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>>;

    /// Submits a review.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>>;

    /// The full unified diff of the pull request (F-115).
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>>;
}

/// Issues of a repository (TS `HostingProviderPort['issues']`).
pub trait HostingIssues: Send + Sync {
    /// Lists issues.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedIssueQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>>;

    /// One issue.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown number, and the conventions of the module.
    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>>;

    /// Opens an issue.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (for example a blank title), and the conventions of the module.
    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedIssueSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>>;

    /// Changes an issue.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn update<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        patch: &'a HostedIssuePatch,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>>;
}

/// One authenticated (or anonymous) connection to a hosting provider.
pub trait HostingProviderPort: Send + Sync {
    /// The factory id (`github`, `gitlab`, ...).
    fn id(&self) -> &str;

    /// Whether this connection serves `host` (lower case, `:port` optional).
    fn matches(&self, host: &str) -> bool;

    /// The authenticated user.
    ///
    /// # Errors
    ///
    /// `AuthFailed` when anonymous or the token is bad.
    fn current_user<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>>;

    /// Repositories of the user.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn repos<'a>(
        &'a self,
        query: &'a HostedRepoQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>>;

    /// One repository.
    ///
    /// # Errors
    ///
    /// `NotFound` for a missing repository, and the conventions of the module.
    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>>;

    /// Forks (TS `forks`).
    fn forks(&self) -> &dyn HostingForks;

    /// Creates a repository.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>>;

    /// Pull requests (TS `pullRequests`).
    fn pull_requests(&self) -> &dyn HostingPullRequests;

    /// Issues (TS `issues`).
    fn issues(&self) -> &dyn HostingIssues;

    /// CI status of a commit (sha) or branch head.
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn ci_status<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        reference: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedCiStatus>>;

    /// Pull request templates of the repository (empty when there are none).
    ///
    /// # Errors
    ///
    /// The provider error conventions of the module.
    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>>;

    /// Adds an OpenSSH public key (`type base64 [comment]`) to the user's account (F-112).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a malformed key, and the conventions of the module.
    fn upload_ssh_key<'a>(
        &'a self,
        title: &'a str,
        public_key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>>;
}

// ---------------------------------------------------------------------------------------------
// Factories (plug-in point)
// ---------------------------------------------------------------------------------------------

/// OAuth 2 endpoints of a provider for one host (RFC 6749, 7636 PKCE, 8628 device flow).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthEndpoints {
    /// Authorization endpoint.
    pub authorize_url: String,
    /// Token endpoint.
    pub token_url: String,
    /// Device authorization endpoint; no device flow when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_authorization_url: Option<String>,
    /// Requested scopes.
    pub scopes: Vec<String>,
    /// Separator of the `scope` parameter; a space when `None` (some providers use `,`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_separator: Option<String>,
    /// Whether the authorization-code flow accepts PKCE; `true` when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pkce: Option<bool>,
}

/// The access token of each request (TS `ProviderContext.token`). Called per request so a
/// refreshed token is picked up.
pub trait TokenSource: Send + Sync {
    /// The token, or `None` for anonymous access.
    ///
    /// # Errors
    ///
    /// `AuthFailed` when the stored token is gone, `Cancelled` / `Timeout` from `opts`.
    fn token<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>>;
}

/// What a factory gets to build one connection. TS `logger` is dropped: providers log through
/// `tracing` (coding standards §8).
#[derive(Clone)]
pub struct ProviderContext {
    /// HTTP client.
    pub http: Arc<dyn HttpClientPort>,
    /// Clock (rate-limit resets, retries).
    pub clock: Arc<dyn ClockPort>,
    /// Lower-case host (`github.com`, `ghe.example.com:8443`).
    pub host: String,
    /// API or web base URL for self-hosted instances; the provider's default when `None`.
    pub base_url: Option<String>,
    /// The access token of each request.
    pub token: Arc<dyn TokenSource>,
}

impl fmt::Debug for ProviderContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderContext")
            .field("host", &self.host)
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// URL scheme of a remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteScheme {
    /// `https://`.
    Https,
    /// `http://`.
    Http,
    /// `ssh://` or scp-like.
    Ssh,
    /// `git://`.
    Git,
}

/// A remote URL to split into a repository id (provider-specific layouts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePathInput {
    /// Lower-case host.
    pub host: String,
    /// Path without leading `/`, trailing `/` and `.git` (`acme/app`, `scm/PRJ/app`).
    pub path: String,
    /// The URL's scheme.
    pub scheme: RemoteScheme,
}

/// What [`ProviderFactory::parse_remote_path`] decided. TypeScript distinguishes an absent
/// `parseRemotePath` (use the generic split) from one returning `undefined` (not a
/// repository); this enum keeps the three cases.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum RemotePathMatch {
    /// The provider has no special layout: the registry's generic `owner/name` split applies
    /// (TS: no `parseRemotePath`).
    #[default]
    Generic,
    /// The repository the path names.
    Repo(HostedRepoId),
    /// The path names no repository (TS `undefined`).
    NotARepository,
}

/// Builds connections for one provider (GitHub, GitLab, ...). Registered in the application's
/// provider registry.
pub trait ProviderFactory: Send + Sync {
    /// Stable id (`github`, `gitlab`, `bitbucketCloud`, `bitbucketDc`, `azure`, `gitea`).
    fn id(&self) -> &str;

    /// Name shown to the user.
    fn display_name(&self) -> &str;

    /// Hosts served without configuration (`github.com`); empty for self-hosted only.
    fn default_hosts(&self) -> &[String];

    /// Whether a remote on `host` belongs to this provider without an account (hosted
    /// service hosts).
    fn matches(&self, host: &str) -> bool;

    /// The repository a remote path names, for layouts the generic `owner/name` split gets
    /// wrong (Azure `org/project/_git/repo`, Bitbucket DC `scm/PRJ/repo`).
    fn parse_remote_path(&self, input: &RemotePathInput) -> RemotePathMatch {
        let _ = input;
        RemotePathMatch::Generic
    }

    /// OAuth endpoints for `host` (and `base_url`); token (PAT) only when `None`.
    fn oauth(&self, host: &str, base_url: Option<&str>) -> Option<OAuthEndpoints> {
        let _ = (host, base_url);
        None
    }

    /// Builds one connection.
    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort>;
}
