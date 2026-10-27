//! The method markers of the hosting group (rust-coding-standards.md §14.2): one type per TS
//! method name, in the TS order of `methodSchemas`. A client calls
//! `client.call::<HostingPullList>(params, &opts)`.

use gitaverse_api::api_method;

use crate::schemas::{
    HostingAccountConnectParams, HostingAccountConnectResult, HostingAccountDisconnectParams,
    HostingAccountListParams, HostingAccountListResult, HostingAccountSetDefaultParams,
    HostingAccountSetDefaultResult, HostingAccountUpdateParams, HostingAccountUpdateResult,
    HostingAccountUserParams, HostingAccountUserResult, HostingCiStatusParams,
    HostingCiStatusResult, HostingDecorationsGetParams, HostingDecorationsGetResult,
    HostingDecorationsRefreshParams, HostingDecorationsRefreshResult, HostingForkCreateParams,
    HostingForkCreateResult, HostingForkListParams, HostingForkListResult,
    HostingIssueBranchNameParams, HostingIssueBranchNameResult, HostingIssueCreateBranchParams,
    HostingIssueCreateBranchResult, HostingIssueCreateParams, HostingIssueCreateResult,
    HostingIssueGetParams, HostingIssueGetResult, HostingIssueListParams, HostingIssueListResult,
    HostingIssueUpdateParams, HostingIssueUpdateResult, HostingOauthActiveParams,
    HostingOauthActiveResult, HostingOauthCancelParams, HostingOauthCancelResult,
    HostingOauthStartParams, HostingOauthStartResult, HostingProviderListParams,
    HostingProviderListResult, HostingPullCheckoutParams, HostingPullCheckoutResult,
    HostingPullCreateParams, HostingPullCreateResult, HostingPullDiffParams, HostingPullDiffResult,
    HostingPullForBranchParams, HostingPullForBranchResult, HostingPullGetParams,
    HostingPullGetResult, HostingPullListParams, HostingPullListResult, HostingPullMergeParams,
    HostingPullMergeResult, HostingPullReviewParams, HostingPullReviewResult,
    HostingPullTemplatesParams, HostingPullTemplatesResult, HostingRemoteListParams,
    HostingRemoteListResult, HostingRepoCreateParams, HostingRepoCreateResult,
    HostingRepoGetParams, HostingRepoGetResult, HostingRepoListParams, HostingRepoListResult,
    HostingSshKeyUploadParams, HostingSshKeyUploadResult, HostingTrackerClearParams,
    HostingTrackerGetParams, HostingTrackerGetResult, HostingTrackerSetParams,
};

api_method! {
    /// `hosting.provider.list`: the registered providers and whether OAuth is possible.
    pub HostingProviderList = "hosting.provider.list" (HostingProviderListParams) -> HostingProviderListResult;
    /// `hosting.account.list`: the connected accounts (never a token).
    pub HostingAccountList = "hosting.account.list" (HostingAccountListParams) -> HostingAccountListResult;
    /// `hosting.account.connect`: verifies and stores a personal access token.
    pub HostingAccountConnect = "hosting.account.connect" (HostingAccountConnectParams) -> HostingAccountConnectResult;
    /// `hosting.account.update`: owner preferences and display name.
    pub HostingAccountUpdate = "hosting.account.update" (HostingAccountUpdateParams) -> HostingAccountUpdateResult;
    /// `hosting.account.setDefault`: the default account of its host.
    pub HostingAccountSetDefault = "hosting.account.setDefault" (HostingAccountSetDefaultParams) -> HostingAccountSetDefaultResult;
    /// `hosting.account.disconnect`: erases the token and removes the account.
    pub HostingAccountDisconnect = "hosting.account.disconnect" (HostingAccountDisconnectParams) -> ();
    /// `hosting.account.user`: the user of the stored token (verifies it).
    pub HostingAccountUser = "hosting.account.user" (HostingAccountUserParams) -> HostingAccountUserResult;
    /// `hosting.oauth.start`: starts a sign-in; the outcome is an `oauth.*` event.
    pub HostingOauthStart = "hosting.oauth.start" (HostingOauthStartParams) -> HostingOauthStartResult;
    /// `hosting.oauth.cancel`: ends a running flow with `Cancelled`.
    pub HostingOauthCancel = "hosting.oauth.cancel" (HostingOauthCancelParams) -> HostingOauthCancelResult;
    /// `hosting.oauth.active`: the running flows.
    pub HostingOauthActive = "hosting.oauth.active" (HostingOauthActiveParams) -> HostingOauthActiveResult;
    /// `hosting.repo.list`: repositories of an account.
    pub HostingRepoList = "hosting.repo.list" (HostingRepoListParams) -> HostingRepoListResult;
    /// `hosting.repo.get`: one repository on the account's host.
    pub HostingRepoGet = "hosting.repo.get" (HostingRepoGetParams) -> HostingRepoGetResult;
    /// `hosting.repo.create`: creates a repository.
    pub HostingRepoCreate = "hosting.repo.create" (HostingRepoCreateParams) -> HostingRepoCreateResult;
    /// `hosting.fork.list`: forks of a repository.
    pub HostingForkList = "hosting.fork.list" (HostingForkListParams) -> HostingForkListResult;
    /// `hosting.fork.create`: forks a repository.
    pub HostingForkCreate = "hosting.fork.create" (HostingForkCreateParams) -> HostingForkCreateResult;
    /// `hosting.sshKey.upload`: uploads an SSH public key.
    pub HostingSshKeyUpload = "hosting.sshKey.upload" (HostingSshKeyUploadParams) -> HostingSshKeyUploadResult;
    /// `hosting.remote.list`: the hosted remotes of an open repository.
    pub HostingRemoteList = "hosting.remote.list" (HostingRemoteListParams) -> HostingRemoteListResult;
    /// `hosting.pull.list`: pull requests.
    pub HostingPullList = "hosting.pull.list" (HostingPullListParams) -> HostingPullListResult;
    /// `hosting.pull.get`: one pull request.
    pub HostingPullGet = "hosting.pull.get" (HostingPullGetParams) -> HostingPullGetResult;
    /// `hosting.pull.forBranch`: the open pull request of a head branch.
    pub HostingPullForBranch = "hosting.pull.forBranch" (HostingPullForBranchParams) -> HostingPullForBranchResult;
    /// `hosting.pull.templates`: pull request templates.
    pub HostingPullTemplates = "hosting.pull.templates" (HostingPullTemplatesParams) -> HostingPullTemplatesResult;
    /// `hosting.pull.create`: opens a pull request.
    pub HostingPullCreate = "hosting.pull.create" (HostingPullCreateParams) -> HostingPullCreateResult;
    /// `hosting.pull.merge`: merges a pull request on the server.
    pub HostingPullMerge = "hosting.pull.merge" (HostingPullMergeParams) -> HostingPullMergeResult;
    /// `hosting.pull.review`: submits a review.
    pub HostingPullReview = "hosting.pull.review" (HostingPullReviewParams) -> HostingPullReviewResult;
    /// `hosting.pull.diff`: the unified diff (cut and flagged when huge).
    pub HostingPullDiff = "hosting.pull.diff" (HostingPullDiffParams) -> HostingPullDiffResult;
    /// `hosting.pull.checkout`: checks out a pull request (journaled).
    pub HostingPullCheckout = "hosting.pull.checkout" (HostingPullCheckoutParams) -> HostingPullCheckoutResult;
    /// `hosting.ci.status`: the CI status of a ref.
    pub HostingCiStatus = "hosting.ci.status" (HostingCiStatusParams) -> HostingCiStatusResult;
    /// `hosting.decorations.refresh`: reloads and answers the decorations.
    pub HostingDecorationsRefresh = "hosting.decorations.refresh" (HostingDecorationsRefreshParams) -> HostingDecorationsRefreshResult;
    /// `hosting.decorations.get`: the current decorations.
    pub HostingDecorationsGet = "hosting.decorations.get" (HostingDecorationsGetParams) -> HostingDecorationsGetResult;
    /// `hosting.tracker.get`: the issue tracker setting of a repository.
    pub HostingTrackerGet = "hosting.tracker.get" (HostingTrackerGetParams) -> HostingTrackerGetResult;
    /// `hosting.tracker.set`: sets it for one or every repository.
    pub HostingTrackerSet = "hosting.tracker.set" (HostingTrackerSetParams) -> ();
    /// `hosting.tracker.clear`: removes a repository's own setting.
    pub HostingTrackerClear = "hosting.tracker.clear" (HostingTrackerClearParams) -> ();
    /// `hosting.issue.list`: issues.
    pub HostingIssueList = "hosting.issue.list" (HostingIssueListParams) -> HostingIssueListResult;
    /// `hosting.issue.get`: one issue.
    pub HostingIssueGet = "hosting.issue.get" (HostingIssueGetParams) -> HostingIssueGetResult;
    /// `hosting.issue.create`: opens an issue.
    pub HostingIssueCreate = "hosting.issue.create" (HostingIssueCreateParams) -> HostingIssueCreateResult;
    /// `hosting.issue.update`: edits an issue.
    pub HostingIssueUpdate = "hosting.issue.update" (HostingIssueUpdateParams) -> HostingIssueUpdateResult;
    /// `hosting.issue.branchName`: the branch name an issue gives.
    pub HostingIssueBranchName = "hosting.issue.branchName" (HostingIssueBranchNameParams) -> HostingIssueBranchNameResult;
    /// `hosting.issue.createBranch`: creates (and links) a branch from an issue (journaled).
    pub HostingIssueCreateBranch = "hosting.issue.createBranch" (HostingIssueCreateBranchParams) -> HostingIssueCreateBranchResult;
}
