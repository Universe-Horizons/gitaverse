//! Records exchanged with hosting providers. Port of the record half of
//! `packages/application/src/integrations/ports.ts`.

use serde::{Deserialize, Serialize};

/// Identifies a hosted repository. `owner` is everything before the repository name (a user,
/// an organisation, a GitLab group path `group/sub`, an Azure DevOps `org/project`, a
/// Bitbucket DC project key); `host` is the lower-case host name with `:port` when it is not
/// the default.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepoId {
    /// Lower-case host, `:port` when not the default.
    pub host: String,
    /// Everything before the repository name.
    pub owner: String,
    /// The repository name.
    pub name: String,
}

/// A user on a hosting provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedUser {
    /// Login name.
    pub login: String,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Avatar image URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

/// A hosted repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepo {
    /// Its id.
    pub id: HostedRepoId,
    /// Description (empty when none).
    pub description: String,
    /// Private repository.
    pub private: bool,
    /// A fork.
    pub fork: bool,
    /// The repository this one was forked from.
    pub parent: Option<HostedRepoId>,
    /// Default branch, `None` for an empty repository.
    pub default_branch: Option<String>,
    /// Web page.
    pub web_url: String,
    /// HTTPS clone URL.
    pub https_clone_url: String,
    /// SSH clone URL, when the provider offers one.
    pub ssh_clone_url: Option<String>,
    /// Last update, Unix seconds.
    pub updated_at: i64,
}

/// One page of a paginated listing; `next_cursor` is opaque and `None` on the last page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPage<T> {
    /// The items of this page.
    pub items: Vec<T>,
    /// Cursor of the next page.
    pub next_cursor: Option<String>,
}

/// Pagination input. `per_page` is clamped by the provider (1..=100).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPageQuery {
    /// Cursor from a previous page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Page size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
}

/// Which repositories [`HostingProviderPort::repos`](crate::HostingProviderPort::repos)
/// lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedAffiliation {
    /// Owned by the user.
    Mine,
    /// Every repository the user can access.
    Member,
}

/// Input of [`HostingProviderPort::repos`](crate::HostingProviderPort::repos) (TS extends
/// `HostedPageQuery`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepoQuery {
    /// Pagination.
    #[serde(flatten)]
    pub page: HostedPageQuery,
    /// Ownership filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affiliation: Option<HostedAffiliation>,
    /// Restrict to one owner (organisation, group).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Search text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
}

/// Input of [`HostingProviderPort::create_repo`](crate::HostingProviderPort::create_repo).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepoSpec {
    /// The name.
    pub name: String,
    /// Organisation or group; the user's namespace when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Private repository.
    pub private: bool,
    /// Create an initial commit (README).
    #[serde(default)]
    pub initialize: bool,
}

/// Input of [`HostingForks::create`](crate::HostingForks::create).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedForkSpec {
    /// Target organisation or group; the user's namespace when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Name of the fork; the source's name when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Combined CI state of a commit. `None`: no CI reported anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedCiState {
    /// Passed.
    Success,
    /// Failed.
    Failure,
    /// Running or queued.
    Pending,
    /// Errored.
    Error,
    /// Nothing reported.
    None,
}

/// One CI check or status context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedCiCheck {
    /// Check or context name.
    pub name: String,
    /// Its state.
    pub state: HostedCiState,
    /// Details page.
    pub url: Option<String>,
    /// Short description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// CI status of a commit (F-119).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedCiStatus {
    /// The commit.
    pub sha: String,
    /// Combined state.
    pub state: HostedCiState,
    /// Every check.
    pub checks: Vec<HostedCiCheck>,
    /// The provider's page for this commit's CI.
    pub url: Option<String>,
}

/// State of a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedPrState {
    /// Open.
    Open,
    /// Closed without merging.
    Closed,
    /// Merged.
    Merged,
}

/// Aggregated review state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedReviewState {
    /// Approved.
    Approved,
    /// Changes requested.
    ChangesRequested,
    /// A review is required.
    ReviewRequired,
    /// No review state.
    None,
}

/// One side of a pull request. `repo` / `clone_url` are `None` when the fork was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPrSide {
    /// Branch name (no `refs/heads/`).
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Tip commit.
    pub sha: String,
    /// The repository of the branch.
    pub repo: Option<HostedRepoId>,
    /// Its clone URL.
    pub clone_url: Option<String>,
}

/// A pull (merge) request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPullRequest {
    /// Number within the repository.
    pub number: u64,
    /// Title.
    pub title: String,
    /// Description.
    pub body: String,
    /// State.
    pub state: HostedPrState,
    /// Draft.
    pub draft: bool,
    /// Author.
    pub author: HostedUser,
    /// Web page.
    pub web_url: String,
    /// Source side.
    pub head: HostedPrSide,
    /// Target side.
    pub base: HostedPrSide,
    /// A ref on the base repository that holds the head commit (`refs/pull/7/head`,
    /// `refs/merge-requests/7/head`); `None` when the provider has none (Bitbucket).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_ref: Option<String>,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignees.
    pub assignees: Vec<HostedUser>,
    /// Requested reviewers.
    pub reviewers: Vec<HostedUser>,
    /// Aggregated review state.
    pub review_state: HostedReviewState,
    /// `None`: unknown or still being computed.
    pub mergeable: Option<bool>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
    /// Unix seconds.
    pub merged_at: Option<i64>,
}

/// State filter of a pull request listing (TS `HostedPrState | 'all'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedPrStateFilter {
    /// Open only (the default when `None`).
    Open,
    /// Closed only.
    Closed,
    /// Merged only.
    Merged,
    /// Every state.
    All,
}

/// Input of [`HostingPullRequests::list`](crate::HostingPullRequests::list).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPrQuery {
    /// Pagination.
    #[serde(flatten)]
    pub page: HostedPageQuery,
    /// `Open` when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<HostedPrStateFilter>,
    /// Author login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Assignee login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// Requested reviewer login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    /// Head branch name (same repository or `owner:branch` for a fork).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Base branch name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Provider-native search syntax.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
}

/// Head of a new pull request: `repo` names the fork it lives in (the base repository when
/// `None`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPrHead {
    /// Branch name.
    pub branch: String,
    /// Fork holding the branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<HostedRepoId>,
}

/// Input of [`HostingPullRequests::create`](crate::HostingPullRequests::create) (F-104, F-113).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPrSpec {
    /// Title.
    pub title: String,
    /// Description.
    pub body: String,
    /// Source branch.
    pub head: HostedPrHead,
    /// Target branch.
    pub base: String,
    /// Open as a draft.
    pub draft: bool,
    /// Reviewer logins.
    pub reviewers: Vec<String>,
    /// Assignee logins.
    pub assignees: Vec<String>,
    /// Labels.
    pub labels: Vec<String>,
}

/// Merge methods (F-114).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedMergeMethod {
    /// A merge commit.
    Merge,
    /// Squash and merge.
    Squash,
    /// Rebase and merge.
    Rebase,
}

/// Input of [`HostingPullRequests::merge`](crate::HostingPullRequests::merge).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedMergeSpec {
    /// How to merge.
    pub method: HostedMergeMethod,
    /// Refuse (`PreconditionFailed`, `reason: headChanged`) if the head moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_head_sha: Option<String>,
    /// Commit title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Commit message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Delete the head branch afterwards. `None` (TS `deleteBranch` absent) leaves it to the
    /// provider's default (GitLab: the merge request's own "delete source branch" flag);
    /// `Some(false)` asks to keep it where the provider lets the request say so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branch: Option<bool>,
}

impl HostedMergeSpec {
    /// A merge with `method` and no guard, title, message or branch deletion.
    pub fn new(method: HostedMergeMethod) -> Self {
        Self {
            method,
            expected_head_sha: None,
            title: None,
            message: None,
            delete_branch: None,
        }
    }
}

/// What a merge did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedMergeResult {
    /// The pull request was merged.
    pub merged: bool,
    /// The resulting commit.
    pub sha: Option<String>,
}

/// Side of a review line comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedDiffSide {
    /// The old side.
    Left,
    /// The new side.
    Right,
}

/// A line comment of a review (F-116); `suggestion` renders as a suggested change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedReviewComment {
    /// File path.
    pub path: String,
    /// 1-based line.
    pub line: u32,
    /// Diff side.
    pub side: HostedDiffSide,
    /// Comment text.
    pub body: String,
    /// Suggested replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// The verdict of a review (TS `HostedReviewSpec['event']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedReviewEvent {
    /// Approve.
    Approve,
    /// Request changes.
    RequestChanges,
    /// Comment only.
    Comment,
}

/// Input of [`HostingPullRequests::review`](crate::HostingPullRequests::review).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedReviewSpec {
    /// The verdict.
    pub event: HostedReviewEvent,
    /// Summary text.
    pub body: String,
    /// Line comments.
    pub comments: Vec<HostedReviewComment>,
}

/// A submitted review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedReview {
    /// Provider id.
    pub id: String,
    /// The verdict.
    pub state: HostedReviewEvent,
    /// Web page.
    pub web_url: Option<String>,
}

/// State of an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedIssueState {
    /// Open.
    Open,
    /// Closed.
    Closed,
}

/// An issue (F-123).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedIssue {
    /// Number within the repository.
    pub number: u64,
    /// Display key (`#12`, `PROJ-12`).
    pub key: String,
    /// Title.
    pub title: String,
    /// Description.
    pub body: String,
    /// State.
    pub state: HostedIssueState,
    /// Author.
    pub author: HostedUser,
    /// Web page.
    pub web_url: String,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignees.
    pub assignees: Vec<HostedUser>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// State filter of an issue listing (TS `HostedIssueState | 'all'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostedIssueStateFilter {
    /// Open only (the default when `None`).
    Open,
    /// Closed only.
    Closed,
    /// Every state.
    All,
}

/// Input of [`HostingIssues::list`](crate::HostingIssues::list).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedIssueQuery {
    /// Pagination.
    #[serde(flatten)]
    pub page: HostedPageQuery,
    /// `Open` when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<HostedIssueStateFilter>,
    /// Assignee login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// Author login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Labels (all must match); empty: no label filter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// Provider-native filter syntax (F-123).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
}

/// Input of [`HostingIssues::create`](crate::HostingIssues::create).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedIssueSpec {
    /// Title.
    pub title: String,
    /// Description.
    pub body: String,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignee logins.
    pub assignees: Vec<String>,
}

/// Input of [`HostingIssues::update`](crate::HostingIssues::update); `None` fields stay.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedIssuePatch {
    /// New title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// New description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// New state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<HostedIssueState>,
    /// New labels (replacing the old ones).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    /// New assignees (replacing the old ones).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<String>>,
}

/// A pull request template of a repository (F-113).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedPrTemplate {
    /// File name, or `default`.
    pub name: String,
    /// Template text.
    pub body: String,
}

/// An uploaded SSH key (F-112).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedSshKey {
    /// Provider id.
    pub id: String,
    /// Title.
    pub title: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_flatten_pagination_and_records_use_the_ts_keys() {
        let query = HostedPrQuery {
            page: HostedPageQuery {
                cursor: Some("c2".to_owned()),
                per_page: Some(1),
            },
            state: Some(HostedPrStateFilter::All),
            ..HostedPrQuery::default()
        };
        let json = serde_json::to_value(&query).unwrap();
        assert_eq!(json["cursor"], "c2");
        assert_eq!(json["perPage"], 1);
        assert_eq!(json["state"], "all");
        let back: HostedPrQuery = serde_json::from_value(json).unwrap();
        assert_eq!(back, query);

        let side = HostedPrSide {
            ref_name: "feature".to_owned(),
            sha: "b".repeat(40),
            repo: None,
            clone_url: None,
        };
        let json = serde_json::to_value(&side).unwrap();
        assert_eq!(json["ref"], "feature");
        assert_eq!(json["cloneUrl"], serde_json::Value::Null);
        assert_eq!(
            serde_json::to_value(HostedReviewState::ChangesRequested).unwrap(),
            "changesRequested"
        );
        assert_eq!(serde_json::to_value(HostedCiState::None).unwrap(), "none");
        let merge = HostedMergeSpec::new(HostedMergeMethod::Squash);
        assert!(merge.expected_head_sha.is_none() && merge.delete_branch.is_none());
        let json = serde_json::to_value(&merge).unwrap();
        assert!(json.get("deleteBranch").is_none());
        let keep = HostedMergeSpec {
            delete_branch: Some(false),
            ..merge
        };
        assert_eq!(serde_json::to_value(&keep).unwrap()["deleteBranch"], false);
    }
}
