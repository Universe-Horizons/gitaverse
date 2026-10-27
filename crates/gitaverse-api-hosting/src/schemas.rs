//! Wire types of the hosting group (port of `schemas.ts`): the parameters of every method
//! with their [`Validate`] refinements, the result DTOs and the event payloads.
//!
//! Two layers of validation, on purpose (as in TS): these types check shapes, limits and cheap
//! syntax (control characters, whitespace in tokens, URLs with embedded credentials,
//! lengths), so a bad request fails at the boundary; the services re-validate semantics
//! (branch names, numbers, titles, base URLs) and answer `InvalidArgument` themselves.
//!
//! No defaults: the handlers apply them. Tokens are plain strings on the wire (only in
//! [`HostingAccountConnectParams`]) and become a `Secret` in the handler; no result or payload
//! type has a field that could carry one. Parameter objects ignore unknown keys (TS non-strict
//! `z.object`).

use std::collections::BTreeMap;
use std::fmt;

use gitaverse_api::{EmptyParams, Issues, Validate, check};
use gitaverse_application::{
    AccountAuth, BranchSeparator, CheckoutPolicy, IssueTrackerSource, PullRequestCheckoutMode,
    PullRequestFilter,
};
use gitaverse_ports::{
    HostedAffiliation, HostedCiState, HostedDiffSide, HostedIssueState, HostedIssueStateFilter,
    HostedMergeMethod, HostedPrState, HostedPrStateFilter, HostedReviewEvent, HostedReviewState,
};
use serde::{Deserialize, Serialize};

use crate::rules::{self, MAX_SAFE_INTEGER};

// --- shared parameter shapes ------------------------------------------------------------------

/// `{ accountId }` (TS inline `z.object({ accountId: accountIdParam })`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountIdParams {
    /// The account.
    pub account_id: String,
}

impl Validate for AccountIdParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
    }
}

/// `{ repoId }` (TS `repoOnly`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoIdParams {
    /// The open repository (`repos.open`).
    pub repo_id: String,
}

impl Validate for RepoIdParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
    }
}

/// `{ repoId, number }` (TS `withRepo({ number: issueNumber })`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoNumberParams {
    /// The open repository.
    pub repo_id: String,
    /// The pull request or issue number.
    pub number: u64,
}

impl Validate for RepoNumberParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
    }
}

/// `{ accountId, owner, name }`: a repository on the account's host (TS `accountRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRepoParams {
    /// The account.
    pub account_id: String,
    /// The repository owner.
    pub owner: String,
    /// The repository name.
    pub name: String,
}

impl Validate for AccountRepoParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
        issues.field("owner", |i| rules::owner_name(i, &self.owner));
        issues.field("name", |i| rules::repo_name(i, &self.name));
    }
}

fn opt_str(issues: &mut Issues, name: &str, v: Option<&String>, f: fn(&mut Issues, &str)) {
    check::optional(issues, name, v, |i, s| f(i, s));
}

fn opt_list(
    issues: &mut Issues,
    name: &str,
    v: Option<&Vec<String>>,
    f: fn(&mut Issues, &[String]),
) {
    check::optional(issues, name, v, |i, items| f(i, items));
}

fn owners(issues: &mut Issues, items: &[String]) {
    check::max_items(issues, items.len(), 100);
    check::each(issues, items, |i, s| rules::owner_name(i, s));
}

fn page(issues: &mut Issues, cursor: Option<&String>, per_page: Option<u32>) {
    opt_str(issues, "cursor", cursor, rules::cursor);
    if let Some(n) = per_page {
        issues.field("perPage", |i| rules::per_page(i, n));
    }
}

// --- providers and accounts -------------------------------------------------------------------

/// Parameters of `hosting.provider.list` (TS non-strict `noParams`).
pub type HostingProviderListParams = EmptyParams;

/// A registered provider (an item of `hosting.provider.list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDto {
    /// The factory id.
    pub id: String,
    /// The display name.
    pub display_name: String,
    /// The hosted service's hosts.
    pub default_hosts: Vec<String>,
    /// Whether the provider can sign in with OAuth on its default host.
    pub oauth: bool,
}

/// Result of `hosting.provider.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingProviderListResult {
    /// The registered providers, in registration order.
    pub providers: Vec<ProviderDto>,
}

/// A connected account: never a token (TS `accountSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingAccountDto {
    /// `providerId:host:login`.
    pub id: String,
    /// The provider's factory id.
    pub provider_id: String,
    /// The host.
    pub host: String,
    /// API/web base URL of a self-hosted instance (redacted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The login.
    pub login: String,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Avatar image URL (redacted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// How the account was connected.
    pub auth: AccountAuth,
    /// Granted scopes.
    pub scopes: Vec<String>,
    /// Owners the account is preferred for.
    pub owners: Vec<String>,
    /// The host's default account.
    pub is_default: bool,
    /// Milliseconds since the epoch.
    pub added_at: u64,
}

/// Parameters of `hosting.account.list` (TS non-strict `noParams`).
pub type HostingAccountListParams = EmptyParams;

/// Result of `hosting.account.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingAccountListResult {
    /// The accounts, oldest first.
    pub accounts: Vec<HostingAccountDto>,
}

/// Parameters of `hosting.account.connect`: the only parameters that carry a token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingAccountConnectParams {
    /// The provider's factory id.
    pub provider_id: String,
    /// The host (default the provider's first default host).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub host: Option<String>,
    /// API/web base URL of a self-hosted instance.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub base_url: Option<String>,
    /// The access token (a `Secret` from the handler on).
    pub token: String,
    /// Granted scopes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub scopes: Option<Vec<String>>,
    /// Owner preferences.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub owners: Option<Vec<String>>,
    /// Make this the host's default account.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub make_default: Option<bool>,
}

impl fmt::Debug for HostingAccountConnectParams {
    /// Never prints the token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostingAccountConnectParams")
            .field("provider_id", &self.provider_id)
            .field("host", &self.host)
            .field("base_url", &self.base_url)
            .field("token", &"***")
            .field("scopes", &self.scopes)
            .field("owners", &self.owners)
            .field("make_default", &self.make_default)
            .finish()
    }
}

impl Validate for HostingAccountConnectParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("providerId", |i| rules::provider_id(i, &self.provider_id));
        opt_str(issues, "host", self.host.as_ref(), rules::host);
        opt_str(issues, "baseUrl", self.base_url.as_ref(), rules::base_url);
        issues.field("token", |i| rules::token(i, &self.token));
        check::optional(issues, "scopes", self.scopes.as_ref(), |i, items| {
            check::max_items(i, items.len(), 100);
            check::each(i, items, |i, s| rules::line(i, s, 255));
        });
        opt_list(issues, "owners", self.owners.as_ref(), owners);
    }
}

/// `{ account }` (results of `hosting.account.connect`, `.update` and `.setDefault`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountResult {
    /// The account.
    pub account: HostingAccountDto,
}

/// Result of `hosting.account.connect`.
pub type HostingAccountConnectResult = AccountResult;
/// Result of `hosting.account.update`.
pub type HostingAccountUpdateResult = AccountResult;
/// Result of `hosting.account.setDefault`.
pub type HostingAccountSetDefaultResult = AccountResult;

/// Parameters of `hosting.account.update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingAccountUpdateParams {
    /// The account.
    pub account_id: String,
    /// New owner preferences.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub owners: Option<Vec<String>>,
    /// New display name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub display_name: Option<String>,
}

impl Validate for HostingAccountUpdateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
        opt_list(issues, "owners", self.owners.as_ref(), owners);
        check::optional(issues, "displayName", self.display_name.as_ref(), |i, s| {
            rules::line(i, s, 255);
        });
    }
}

/// Parameters of `hosting.account.setDefault`.
pub type HostingAccountSetDefaultParams = AccountIdParams;
/// Parameters of `hosting.account.disconnect`.
pub type HostingAccountDisconnectParams = AccountIdParams;
/// Parameters of `hosting.account.user`.
pub type HostingAccountUserParams = AccountIdParams;

/// A user on the provider (TS `userSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedUserDto {
    /// The login.
    pub login: String,
    /// The display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Avatar image URL (redacted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

/// Result of `hosting.account.user`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingAccountUserResult {
    /// The user the stored token belongs to.
    pub user: HostedUserDto,
}

// --- OAuth ------------------------------------------------------------------------------------

/// Which OAuth flow to run (TS `z.enum(['pkce', 'device', 'auto'])`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OAuthFlowParam {
    /// Authorization code with PKCE over a loopback redirect.
    Pkce,
    /// Device authorization.
    Device,
    /// PKCE when a loopback listener exists, else the device flow.
    Auto,
}

/// What the client shows while a flow runs (TS `flowInfoSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OAuthFlowInfoDto {
    /// The browser flow.
    Pkce {
        /// Correlates the events of the flow.
        flow_id: String,
        /// The provider.
        provider_id: String,
        /// The host.
        host: String,
        /// Open in the system browser (redacted).
        authorize_url: String,
        /// Milliseconds since the epoch.
        expires_at: u64,
    },
    /// The device flow.
    Device {
        /// Correlates the events of the flow.
        flow_id: String,
        /// The provider.
        provider_id: String,
        /// The host.
        host: String,
        /// The code the user enters.
        user_code: String,
        /// Where the user enters it (redacted).
        verification_uri: String,
        /// The verification page with the code filled in (redacted).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verification_uri_complete: Option<String>,
        /// Milliseconds since the epoch.
        expires_at: u64,
    },
}

impl OAuthFlowInfoDto {
    /// The flow id.
    pub fn flow_id(&self) -> &str {
        match self {
            Self::Pkce { flow_id, .. } | Self::Device { flow_id, .. } => flow_id,
        }
    }
}

/// Parameters of `hosting.oauth.start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingOauthStartParams {
    /// The provider's factory id.
    pub provider_id: String,
    /// The host (default the provider's first default host).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub host: Option<String>,
    /// API/web base URL of a self-hosted instance.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub base_url: Option<String>,
    /// The flow (default `auto`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub flow: Option<OAuthFlowParam>,
    /// Owner preferences of the new account.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub owners: Option<Vec<String>>,
    /// Make the new account the host's default.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub make_default: Option<bool>,
}

impl Validate for HostingOauthStartParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("providerId", |i| rules::provider_id(i, &self.provider_id));
        opt_str(issues, "host", self.host.as_ref(), rules::host);
        opt_str(issues, "baseUrl", self.base_url.as_ref(), rules::base_url);
        opt_list(issues, "owners", self.owners.as_ref(), owners);
    }
}

/// Result of `hosting.oauth.start`: the flow's info; its outcome is an `oauth.completed` or
/// `oauth.failed` event with the same `flowId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingOauthStartResult {
    /// What to open or show.
    pub flow: OAuthFlowInfoDto,
}

/// Parameters of `hosting.oauth.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingOauthCancelParams {
    /// The flow.
    pub flow_id: String,
}

impl Validate for HostingOauthCancelParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("flowId", |i| rules::line(i, &self.flow_id, 256));
    }
}

/// Result of `hosting.oauth.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingOauthCancelResult {
    /// False when the flow is unknown or finished.
    pub cancelled: bool,
}

/// Parameters of `hosting.oauth.active` (TS non-strict `noParams`).
pub type HostingOauthActiveParams = EmptyParams;

/// Result of `hosting.oauth.active`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingOauthActiveResult {
    /// The running flows, oldest first.
    pub flows: Vec<OAuthFlowInfoDto>,
}

// --- repositories of an account ---------------------------------------------------------------

/// A hosted repository's identity (TS `repoIdSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepoIdDto {
    /// The host.
    pub host: String,
    /// The owner.
    pub owner: String,
    /// The name.
    pub name: String,
}

/// A hosted repository (TS `hostedRepoSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepoDto {
    /// Its identity.
    pub id: HostedRepoIdDto,
    /// The description.
    pub description: String,
    /// Private.
    pub private: bool,
    /// A fork.
    pub fork: bool,
    /// The fork's parent; `null`: not a fork.
    pub parent: Option<HostedRepoIdDto>,
    /// The default branch; `null`: empty repository.
    pub default_branch: Option<String>,
    /// The web page (redacted).
    pub web_url: String,
    /// The HTTPS clone URL (redacted).
    pub https_clone_url: String,
    /// The SSH clone URL (redacted); `null`: none.
    pub ssh_clone_url: Option<String>,
    /// Seconds since the epoch.
    pub updated_at: i64,
}

/// One page of a list (TS `pageOf(item)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPageDto<T> {
    /// The items.
    pub items: Vec<T>,
    /// The cursor of the next page; `null`: the last page.
    pub next_cursor: Option<String>,
}

/// Parameters of `hosting.repo.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingRepoListParams {
    /// The account.
    pub account_id: String,
    /// `mine` (owned by the account) or `member`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub affiliation: Option<HostedAffiliation>,
    /// Only this owner's repositories.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub owner: Option<String>,
    /// A name filter.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub search: Option<String>,
    /// The page cursor.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub cursor: Option<String>,
    /// Items per page (1 to 100).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub per_page: Option<u32>,
}

impl Validate for HostingRepoListParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
        opt_str(issues, "owner", self.owner.as_ref(), rules::owner_name);
        opt_str(issues, "search", self.search.as_ref(), rules::search_text);
        page(issues, self.cursor.as_ref(), self.per_page);
    }
}

/// Result of `hosting.repo.list`.
pub type HostingRepoListResult = HostedPageDto<HostedRepoDto>;

/// Parameters of `hosting.repo.get`.
pub type HostingRepoGetParams = AccountRepoParams;

/// `{ repo }` (results of `hosting.repo.get`, `hosting.repo.create`, `hosting.fork.create`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoResult {
    /// The repository.
    pub repo: HostedRepoDto,
}

/// Result of `hosting.repo.get`.
pub type HostingRepoGetResult = RepoResult;
/// Result of `hosting.repo.create`.
pub type HostingRepoCreateResult = RepoResult;
/// Result of `hosting.fork.create`.
pub type HostingForkCreateResult = RepoResult;

/// Parameters of `hosting.repo.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingRepoCreateParams {
    /// The account.
    pub account_id: String,
    /// The new repository's name.
    pub name: String,
    /// An organisation or group (default the account's namespace).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub owner: Option<String>,
    /// The description.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub description: Option<String>,
    /// Private.
    pub private: bool,
    /// Create with an initial commit.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub initialize: Option<bool>,
}

impl Validate for HostingRepoCreateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
        issues.field("name", |i| rules::repo_name(i, &self.name));
        opt_str(issues, "owner", self.owner.as_ref(), rules::owner_name);
        check::optional(issues, "description", self.description.as_ref(), |i, s| {
            rules::free_text(i, s, 4096);
        });
    }
}

/// Parameters of `hosting.fork.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingForkListParams {
    /// The account.
    pub account_id: String,
    /// The parent's owner.
    pub owner: String,
    /// The parent's name.
    pub name: String,
    /// The page cursor.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub cursor: Option<String>,
    /// Items per page (1 to 100).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub per_page: Option<u32>,
}

impl Validate for HostingForkListParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
        issues.field("owner", |i| rules::owner_name(i, &self.owner));
        issues.field("name", |i| rules::repo_name(i, &self.name));
        page(issues, self.cursor.as_ref(), self.per_page);
    }
}

/// Result of `hosting.fork.list`.
pub type HostingForkListResult = HostedPageDto<HostedRepoDto>;

/// Parameters of `hosting.fork.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingForkCreateParams {
    /// The account.
    pub account_id: String,
    /// The parent's owner.
    pub owner: String,
    /// The parent's name.
    pub name: String,
    /// The fork's owner (default the account's namespace).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub fork_owner: Option<String>,
    /// The fork's name (default the parent's).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub fork_name: Option<String>,
}

impl Validate for HostingForkCreateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
        issues.field("owner", |i| rules::owner_name(i, &self.owner));
        issues.field("name", |i| rules::repo_name(i, &self.name));
        opt_str(
            issues,
            "forkOwner",
            self.fork_owner.as_ref(),
            rules::owner_name,
        );
        opt_str(
            issues,
            "forkName",
            self.fork_name.as_ref(),
            rules::repo_name,
        );
    }
}

/// Parameters of `hosting.sshKey.upload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingSshKeyUploadParams {
    /// The account.
    pub account_id: String,
    /// The key's title on the provider.
    pub title: String,
    /// One OpenSSH public key line (`type base64 [comment]`).
    pub public_key: String,
}

impl Validate for HostingSshKeyUploadParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("accountId", |i| rules::account_id(i, &self.account_id));
        issues.field("title", |i| rules::line(i, &self.title, 255));
        issues.field("publicKey", |i| rules::ssh_public_key(i, &self.public_key));
    }
}

/// Result of `hosting.sshKey.upload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingSshKeyUploadResult {
    /// The key's id on the provider.
    pub id: String,
    /// Its title.
    pub title: String,
}

// --- hosted remotes ---------------------------------------------------------------------------

/// Parameters of `hosting.remote.list`.
pub type HostingRemoteListParams = RepoIdParams;

/// A git remote resolved to a hosted repository (TS `hostedRemoteSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRemoteDto {
    /// The git remote's name.
    pub remote: String,
    /// Its URL (redacted).
    pub url: String,
    /// The provider's factory id.
    pub provider_id: String,
    /// The hosted repository.
    pub repo: HostedRepoIdDto,
    /// The matched account's id; `null`: anonymous access.
    pub account_id: Option<String>,
}

/// Result of `hosting.remote.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingRemoteListResult {
    /// The hosted remotes, in configuration order.
    pub remotes: Vec<HostedRemoteDto>,
}

// --- pull requests ----------------------------------------------------------------------------

/// One side of a pull request (TS `prSideSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSideDto {
    /// The branch.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Its commit.
    pub sha: String,
    /// The repository; `null`: a deleted fork.
    pub repo: Option<HostedRepoIdDto>,
    /// Its clone URL (redacted); `null`: unknown.
    pub clone_url: Option<String>,
}

/// A pull request (TS `pullRequestSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPullRequestDto {
    /// The number.
    pub number: u64,
    /// The title.
    pub title: String,
    /// The description, verbatim.
    pub body: String,
    /// Open, closed or merged.
    pub state: HostedPrState,
    /// A draft.
    pub draft: bool,
    /// The author.
    pub author: HostedUserDto,
    /// The web page (redacted).
    pub web_url: String,
    /// The head.
    pub head: PrSideDto,
    /// The base.
    pub base: PrSideDto,
    /// A ref on the base repository that holds the head (`refs/pull/7/head`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_ref: Option<String>,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignees.
    pub assignees: Vec<HostedUserDto>,
    /// Requested reviewers.
    pub reviewers: Vec<HostedUserDto>,
    /// The review decision.
    pub review_state: HostedReviewState,
    /// Mergeable; `null`: not computed yet.
    pub mergeable: Option<bool>,
    /// Seconds since the epoch.
    pub created_at: i64,
    /// Seconds since the epoch.
    pub updated_at: i64,
    /// Seconds since the epoch; `null`: not merged.
    pub merged_at: Option<i64>,
}

/// Parameters of `hosting.pull.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullListParams {
    /// The open repository.
    pub repo_id: String,
    /// The base repository's remote (default the primary one).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub remote: Option<String>,
    /// The state (default open).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub state: Option<HostedPrStateFilter>,
    /// A quick filter.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub filter: Option<PullRequestFilter>,
    /// Author login (`@me`: the account).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub author: Option<String>,
    /// Assignee login.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub assignee: Option<String>,
    /// Requested reviewer login.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub reviewer: Option<String>,
    /// Head branch.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub head: Option<String>,
    /// Base branch.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub base: Option<String>,
    /// A title filter.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub search: Option<String>,
    /// The page cursor.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub cursor: Option<String>,
    /// Items per page (1 to 100).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub per_page: Option<u32>,
}

impl Validate for HostingPullListParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        opt_str(issues, "remote", self.remote.as_ref(), rules::remote_name);
        opt_str(issues, "author", self.author.as_ref(), rules::login);
        opt_str(issues, "assignee", self.assignee.as_ref(), rules::login);
        opt_str(issues, "reviewer", self.reviewer.as_ref(), rules::login);
        opt_str(issues, "head", self.head.as_ref(), rules::ref_text);
        opt_str(issues, "base", self.base.as_ref(), rules::ref_text);
        opt_str(issues, "search", self.search.as_ref(), rules::search_text);
        page(issues, self.cursor.as_ref(), self.per_page);
    }
}

/// Result of `hosting.pull.list`.
pub type HostingPullListResult = HostedPageDto<HostedPullRequestDto>;

/// Parameters of `hosting.pull.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullGetParams {
    /// The open repository.
    pub repo_id: String,
    /// The pull request.
    pub number: u64,
    /// The base repository's remote (default the primary one).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub remote: Option<String>,
}

impl Validate for HostingPullGetParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
        opt_str(issues, "remote", self.remote.as_ref(), rules::remote_name);
    }
}

/// `{ pullRequest }` (results of `hosting.pull.get` and `hosting.pull.create`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestResult {
    /// The pull request.
    pub pull_request: HostedPullRequestDto,
}

/// Result of `hosting.pull.get`.
pub type HostingPullGetResult = PullRequestResult;
/// Result of `hosting.pull.create`.
pub type HostingPullCreateResult = PullRequestResult;

/// Parameters of `hosting.pull.forBranch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullForBranchParams {
    /// The open repository.
    pub repo_id: String,
    /// The head branch (short name).
    pub branch: String,
}

impl Validate for HostingPullForBranchParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("branch", |i| rules::ref_text(i, &self.branch));
    }
}

/// Result of `hosting.pull.forBranch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullForBranchResult {
    /// The open pull request of the branch; `null`: none.
    pub pull_request: Option<HostedPullRequestDto>,
}

/// Parameters of `hosting.pull.templates`.
pub type HostingPullTemplatesParams = RepoIdParams;

/// A pull request template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrTemplateDto {
    /// The template's name.
    pub name: String,
    /// Its text.
    pub body: String,
}

/// Result of `hosting.pull.templates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullTemplatesResult {
    /// The templates.
    pub templates: Vec<PrTemplateDto>,
}

/// Parameters of `hosting.pull.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullCreateParams {
    /// The open repository.
    pub repo_id: String,
    /// The title (trimmed by the service).
    pub title: String,
    /// The description (default the template's text).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub body: Option<String>,
    /// The template to use when `body` is absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub template: Option<String>,
    /// The head branch (pushed already).
    pub branch: String,
    /// The remote the head was pushed to (a fork).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub head_remote: Option<String>,
    /// The base branch (default the repository's default branch).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub base: Option<String>,
    /// Open as a draft.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub draft: Option<bool>,
    /// Reviewer logins.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub reviewers: Option<Vec<String>>,
    /// Assignee logins.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub assignees: Option<Vec<String>>,
    /// Labels.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub labels: Option<Vec<String>>,
    /// The base repository's remote (default the primary one).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub remote: Option<String>,
}

impl Validate for HostingPullCreateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("title", |i| rules::title_text(i, &self.title));
        opt_str(issues, "body", self.body.as_ref(), rules::body_text);
        check::optional(issues, "template", self.template.as_ref(), |i, s| {
            rules::line(i, s, 255);
        });
        issues.field("branch", |i| rules::ref_text(i, &self.branch));
        opt_str(
            issues,
            "headRemote",
            self.head_remote.as_ref(),
            rules::remote_name,
        );
        opt_str(issues, "base", self.base.as_ref(), rules::ref_text);
        opt_list(
            issues,
            "reviewers",
            self.reviewers.as_ref(),
            rules::login_list,
        );
        opt_list(
            issues,
            "assignees",
            self.assignees.as_ref(),
            rules::login_list,
        );
        opt_list(issues, "labels", self.labels.as_ref(), rules::label_list);
        opt_str(issues, "remote", self.remote.as_ref(), rules::remote_name);
    }
}

/// Parameters of `hosting.pull.merge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullMergeParams {
    /// The open repository.
    pub repo_id: String,
    /// The pull request.
    pub number: u64,
    /// Merge, squash or rebase.
    pub method: HostedMergeMethod,
    /// Refuse when the head moved (a full object id, any case).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub expected_head_sha: Option<String>,
    /// The merge commit's title.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub title: Option<String>,
    /// The merge commit's message.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub message: Option<String>,
    /// Delete the head branch afterwards.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub delete_branch: Option<bool>,
}

impl Validate for HostingPullMergeParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
        opt_str(
            issues,
            "expectedHeadSha",
            self.expected_head_sha.as_ref(),
            rules::full_object_id,
        );
        opt_str(issues, "title", self.title.as_ref(), rules::title_text);
        opt_str(issues, "message", self.message.as_ref(), rules::body_text);
    }
}

/// Result of `hosting.pull.merge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullMergeResult {
    /// Whether it merged.
    pub merged: bool,
    /// The merge commit; `null`: unknown.
    pub sha: Option<String>,
}

/// A line comment of a review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCommentParam {
    /// The file.
    pub path: String,
    /// The line (1-based).
    pub line: u64,
    /// The side of the diff.
    pub side: HostedDiffSide,
    /// The comment.
    pub body: String,
    /// A suggested replacement of the line.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub suggestion: Option<String>,
}

impl Validate for ReviewCommentParam {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| rules::line(i, &self.path, 4096));
        issues.field("line", |i| {
            check::between(i, self.line, 1, MAX_SAFE_INTEGER);
        });
        issues.field("body", |i| rules::body_text(i, &self.body));
        opt_str(
            issues,
            "suggestion",
            self.suggestion.as_ref(),
            rules::body_text,
        );
    }
}

/// Parameters of `hosting.pull.review`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullReviewParams {
    /// The open repository.
    pub repo_id: String,
    /// The pull request.
    pub number: u64,
    /// Approve, request changes or comment.
    pub event: HostedReviewEvent,
    /// The review text.
    pub body: String,
    /// Line comments (at most 500; required, possibly empty).
    pub comments: Vec<ReviewCommentParam>,
}

impl Validate for HostingPullReviewParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
        issues.field("body", |i| rules::body_text(i, &self.body));
        issues.field("comments", |i| {
            check::max_items(i, self.comments.len(), 500);
            self.comments.validate(i);
        });
    }
}

/// Result of `hosting.pull.review`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullReviewResult {
    /// The review's id.
    pub id: String,
    /// The submitted event.
    pub state: HostedReviewEvent,
    /// Its web page; `null`: none.
    pub web_url: Option<String>,
}

/// Parameters of `hosting.pull.diff`.
pub type HostingPullDiffParams = RepoNumberParams;

/// Result of `hosting.pull.diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullDiffResult {
    /// The unified diff, cut at [`MAX_DIFF_CHARS`](crate::MAX_DIFF_CHARS).
    pub diff: String,
    /// Whether it was cut.
    pub truncated: bool,
}

/// Parameters of `hosting.pull.checkout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullCheckoutParams {
    /// The open repository.
    pub repo_id: String,
    /// The pull request.
    pub number: u64,
    /// Switch this worktree (default) or add a new one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub mode: Option<PullRequestCheckoutMode>,
    /// Native absolute path of the new worktree.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub worktree_path: Option<String>,
    /// The local branch's name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub branch_name: Option<String>,
    /// Local changes on switch (default refuse).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub policy: Option<CheckoutPolicy>,
    /// The base repository's remote (default the primary one).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub remote: Option<String>,
}

impl Validate for HostingPullCheckoutParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
        check::optional(
            issues,
            "worktreePath",
            self.worktree_path.as_ref(),
            |i, s| {
                rules::line(i, s, 4096);
            },
        );
        opt_str(
            issues,
            "branchName",
            self.branch_name.as_ref(),
            rules::ref_text,
        );
        opt_str(issues, "remote", self.remote.as_ref(), rules::remote_name);
    }
}

/// What a pull request checkout did (TS `checkoutResultSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCheckoutDto {
    /// The pull request.
    pub pull_request: HostedPullRequestDto,
    /// The local branch.
    pub branch: String,
    /// The remote the head was fetched from.
    pub remote: String,
    /// A fork remote was added.
    pub added_remote: bool,
    /// An existing branch was reused.
    pub reused_branch: bool,
    /// The branch tracks the head.
    pub tracking: bool,
    /// What the branch was created from.
    pub start_point: String,
    /// The new worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Journal entries of the git changes.
    pub journal_entry_ids: Vec<String>,
}

/// Result of `hosting.pull.checkout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingPullCheckoutResult {
    /// The operation id (the request's correlation id).
    pub op_id: String,
    /// One entry per remote add, fetch, branch and upstream step, each undoable.
    pub journal_entry_ids: Vec<String>,
    /// What happened.
    pub checkout: PullRequestCheckoutDto,
}

// --- CI and decorations -----------------------------------------------------------------------

/// One CI check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiCheckDto {
    /// The check's name.
    pub name: String,
    /// Its state.
    pub state: HostedCiState,
    /// Its page (redacted); `null`: none.
    pub url: Option<String>,
    /// A short description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The CI status of a commit (TS `ciStatusSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedCiStatusDto {
    /// The commit.
    pub sha: String,
    /// The combined state.
    pub state: HostedCiState,
    /// The checks.
    pub checks: Vec<CiCheckDto>,
    /// The run's page (redacted); `null`: none.
    pub url: Option<String>,
}

/// Parameters of `hosting.ci.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingCiStatusParams {
    /// The open repository.
    pub repo_id: String,
    /// A commit, branch or tag.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// The remote whose hosted repository to ask (default the primary one).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub remote: Option<String>,
}

impl Validate for HostingCiStatusParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("ref", |i| rules::ref_text(i, &self.ref_name));
        opt_str(issues, "remote", self.remote.as_ref(), rules::remote_name);
    }
}

/// Result of `hosting.ci.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingCiStatusResult {
    /// The status.
    pub status: HostedCiStatusDto,
}

/// An issue a branch was created from (TS `issueLinkSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueLinkDto {
    /// The provider.
    pub provider_id: String,
    /// The issue's host.
    pub host: String,
    /// The repository owner.
    pub owner: String,
    /// The repository name.
    pub name: String,
    /// The issue number.
    pub number: u64,
    /// The display key.
    pub key: String,
    /// The title.
    pub title: String,
    /// The issue's page (redacted).
    pub web_url: String,
}

/// A pull request on a remote branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecorationEntryDto {
    /// The git remote.
    pub remote: String,
    /// The branch on that remote.
    pub branch: String,
    /// The pull request whose head it is.
    pub pull_request: HostedPullRequestDto,
}

/// The decorations of a repository (TS `decorationsSchema`). The maps are keyed by provider
/// data (shas, branch names), so their keys are `$`-escaped on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecorationsDto {
    /// The provider.
    pub provider_id: String,
    /// Some data could not be loaded.
    pub partial: bool,
    /// Pull requests on remote branches.
    pub entries: Vec<DecorationEntryDto>,
    /// CI status by commit.
    #[serde(with = "gitaverse_api::wire::keyed")]
    pub ci: BTreeMap<String, HostedCiStatusDto>,
    /// Issue links by local branch.
    #[serde(with = "gitaverse_api::wire::keyed")]
    pub issue_links: BTreeMap<String, IssueLinkDto>,
}

/// Parameters of `hosting.decorations.refresh`.
pub type HostingDecorationsRefreshParams = RepoIdParams;
/// Result of `hosting.decorations.refresh`.
pub type HostingDecorationsRefreshResult = DecorationsDto;
/// Parameters of `hosting.decorations.get`.
pub type HostingDecorationsGetParams = RepoIdParams;
/// Result of `hosting.decorations.get`.
pub type HostingDecorationsGetResult = DecorationsDto;

// --- issue tracker and issues -----------------------------------------------------------------

/// A repository's issue tracker (TS `trackerConfigSchema`, a closed union on `kind`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TrackerConfigDto {
    /// The hosted repository behind a git remote (default the primary one).
    Remote {
        /// The remote (`.optional()`: `null` is refused, it is also a parameter).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "gitaverse_api::wire::present"
        )]
        remote: Option<String>,
    },
    /// Another hosted repository.
    Repository {
        /// The provider.
        provider_id: String,
        /// Its host.
        host: String,
        /// The owner.
        owner: String,
        /// The name.
        name: String,
    },
    /// No issue tracker.
    None {},
}

impl Validate for TrackerConfigDto {
    fn validate(&self, issues: &mut Issues) {
        match self {
            Self::Remote { remote } => {
                opt_str(issues, "remote", remote.as_ref(), rules::remote_name);
            }
            Self::Repository {
                provider_id,
                host,
                owner,
                name,
            } => {
                issues.field("providerId", |i| rules::provider_id(i, provider_id));
                issues.field("host", |i| rules::host(i, host));
                issues.field("owner", |i| rules::owner_name(i, owner));
                issues.field("name", |i| rules::repo_name(i, name));
            }
            Self::None {} => {}
        }
    }
}

/// Parameters of `hosting.tracker.get`.
pub type HostingTrackerGetParams = RepoIdParams;

/// Result of `hosting.tracker.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingTrackerGetResult {
    /// The tracker.
    pub config: TrackerConfigDto,
    /// Which setting decided it.
    pub source: IssueTrackerSource,
}

/// Parameters of `hosting.tracker.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingTrackerSetParams {
    /// The repository; absent: the setting applies to every repository.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
    /// The tracker.
    pub config: TrackerConfigDto,
}

impl Validate for HostingTrackerSetParams {
    fn validate(&self, issues: &mut Issues) {
        check::optional(issues, "repoId", self.repo_id.as_ref(), |i, s| {
            check::repo_id(i, s);
        });
        issues.nested("config", &self.config);
    }
}

/// Parameters of `hosting.tracker.clear`.
pub type HostingTrackerClearParams = RepoIdParams;

/// An issue (TS `issueSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedIssueDto {
    /// The number.
    pub number: u64,
    /// The display key (`#12`, `PROJ-12`).
    pub key: String,
    /// The title.
    pub title: String,
    /// The description, verbatim.
    pub body: String,
    /// Open or closed.
    pub state: HostedIssueState,
    /// The author.
    pub author: HostedUserDto,
    /// The web page (redacted).
    pub web_url: String,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignees.
    pub assignees: Vec<HostedUserDto>,
    /// Seconds since the epoch.
    pub created_at: i64,
    /// Seconds since the epoch.
    pub updated_at: i64,
}

/// Parameters of `hosting.issue.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingIssueListParams {
    /// The open repository.
    pub repo_id: String,
    /// The state (default open).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub state: Option<HostedIssueStateFilter>,
    /// Assignee login (`@me`: the account).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub assignee: Option<String>,
    /// Author login (`@me`: the account).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub author: Option<String>,
    /// Every label must be set.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub labels: Option<Vec<String>>,
    /// A title filter.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub search: Option<String>,
    /// The page cursor.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub cursor: Option<String>,
    /// Items per page (1 to 100).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub per_page: Option<u32>,
}

impl Validate for HostingIssueListParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        opt_str(issues, "assignee", self.assignee.as_ref(), rules::login);
        opt_str(issues, "author", self.author.as_ref(), rules::login);
        opt_list(issues, "labels", self.labels.as_ref(), rules::label_list);
        opt_str(issues, "search", self.search.as_ref(), rules::search_text);
        page(issues, self.cursor.as_ref(), self.per_page);
    }
}

/// Result of `hosting.issue.list`.
pub type HostingIssueListResult = HostedPageDto<HostedIssueDto>;

/// Parameters of `hosting.issue.get`.
pub type HostingIssueGetParams = RepoNumberParams;

/// `{ issue }` (results of `hosting.issue.get`, `.create` and `.update`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueResult {
    /// The issue.
    pub issue: HostedIssueDto,
}

/// Result of `hosting.issue.get`.
pub type HostingIssueGetResult = IssueResult;
/// Result of `hosting.issue.create`.
pub type HostingIssueCreateResult = IssueResult;
/// Result of `hosting.issue.update`.
pub type HostingIssueUpdateResult = IssueResult;

/// Parameters of `hosting.issue.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingIssueCreateParams {
    /// The open repository.
    pub repo_id: String,
    /// The title (trimmed by the service).
    pub title: String,
    /// The description.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub body: Option<String>,
    /// Labels.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub labels: Option<Vec<String>>,
    /// Assignee logins.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub assignees: Option<Vec<String>>,
}

impl Validate for HostingIssueCreateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("title", |i| rules::title_text(i, &self.title));
        opt_str(issues, "body", self.body.as_ref(), rules::body_text);
        opt_list(issues, "labels", self.labels.as_ref(), rules::label_list);
        opt_list(
            issues,
            "assignees",
            self.assignees.as_ref(),
            rules::login_list,
        );
    }
}

/// Parameters of `hosting.issue.update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingIssueUpdateParams {
    /// The open repository.
    pub repo_id: String,
    /// The issue.
    pub number: u64,
    /// A new title.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub title: Option<String>,
    /// A new description.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub body: Option<String>,
    /// Open or close.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub state: Option<HostedIssueState>,
    /// New labels.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub labels: Option<Vec<String>>,
    /// New assignees.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub assignees: Option<Vec<String>>,
}

impl Validate for HostingIssueUpdateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
        opt_str(issues, "title", self.title.as_ref(), rules::title_text);
        opt_str(issues, "body", self.body.as_ref(), rules::body_text);
        opt_list(issues, "labels", self.labels.as_ref(), rules::label_list);
        opt_list(
            issues,
            "assignees",
            self.assignees.as_ref(),
            rules::login_list,
        );
    }
}

fn branch_name_options(issues: &mut Issues, template: Option<&String>, max_length: Option<u32>) {
    check::optional(issues, "template", template, |i, s| rules::line(i, s, 512));
    if let Some(n) = max_length {
        issues.field("maxLength", |i| check::between(i, n, 8, 255));
    }
}

/// Parameters of `hosting.issue.branchName`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingIssueBranchNameParams {
    /// The open repository.
    pub repo_id: String,
    /// The issue.
    pub number: u64,
    /// The name template (default `{type}/{number}-{title}`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub template: Option<String>,
    /// Longest name (8 to 255; default 60).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_length: Option<u32>,
    /// Lower-case the name (default true).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub lowercase: Option<bool>,
    /// The word separator (default `-`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub separator: Option<BranchSeparator>,
}

impl Validate for HostingIssueBranchNameParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
        branch_name_options(issues, self.template.as_ref(), self.max_length);
    }
}

/// Result of `hosting.issue.branchName`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingIssueBranchNameResult {
    /// The rendered branch name.
    pub name: String,
}

/// Parameters of `hosting.issue.createBranch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingIssueCreateBranchParams {
    /// The open repository.
    pub repo_id: String,
    /// The issue.
    pub number: u64,
    /// An exact name instead of the template.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub name: Option<String>,
    /// The start point (default HEAD).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub start_point: Option<String>,
    /// Switch to the new branch with this policy for local changes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub checkout: Option<CheckoutPolicy>,
    /// The name template.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub template: Option<String>,
    /// Longest name (8 to 255).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_length: Option<u32>,
    /// Lower-case the name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub lowercase: Option<bool>,
    /// The word separator.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub separator: Option<BranchSeparator>,
}

impl Validate for HostingIssueCreateBranchParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("number", |i| rules::issue_number(i, self.number));
        opt_str(issues, "name", self.name.as_ref(), rules::ref_text);
        opt_str(
            issues,
            "startPoint",
            self.start_point.as_ref(),
            rules::ref_text,
        );
        branch_name_options(issues, self.template.as_ref(), self.max_length);
    }
}

/// Result of `hosting.issue.createBranch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostingIssueCreateBranchResult {
    /// The operation id of the branch command.
    pub op_id: String,
    /// Its journal entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_entry_id: Option<String>,
    /// The branch (short name).
    pub branch: String,
    /// Whether the branch → issue link was recorded.
    pub linked: bool,
    /// The issue.
    pub issue: HostedIssueDto,
}

// --- events -----------------------------------------------------------------------------------

/// Payload of `oauth.started`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OauthStartedPayload {
    /// The flow (the same info `hosting.oauth.start` answered).
    pub info: OAuthFlowInfoDto,
}

/// Payload of `oauth.completed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OauthCompletedPayload {
    /// The flow.
    pub flow_id: String,
    /// The connected account.
    pub account_id: String,
}

/// Payload of `oauth.failed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OauthFailedPayload {
    /// The flow.
    pub flow_id: String,
    /// The error code.
    pub code: String,
    /// The error's `details.reason`, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Payload of `account.connected`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountConnectedPayload {
    /// The account.
    pub account: HostingAccountDto,
}

/// Payload of `account.updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUpdatedPayload {
    /// The account.
    pub account: HostingAccountDto,
}

/// Payload of `account.disconnected`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountDisconnectedPayload {
    /// The account id.
    pub id: String,
    /// Its provider.
    pub provider_id: String,
    /// Its host.
    pub host: String,
}

/// Payload of `circuit.opened`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircuitOpenedPayload {
    /// The breaker (`providerId:host`).
    pub name: String,
    /// When a probe is allowed again (milliseconds since the epoch).
    pub retry_at: u64,
    /// `failures`, `rateLimited` or `probeFailed`.
    pub reason: String,
}

/// Payload of `circuit.halfOpened`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircuitHalfOpenedPayload {
    /// The breaker.
    pub name: String,
}

/// Payload of `circuit.closed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CircuitClosedPayload {
    /// The breaker.
    pub name: String,
}
