//! Local Launchpad (F-126): one inbox of pull requests, issues and work in progress across the
//! repositories of a workspace. Everything is read live from the hosting providers the user has
//! connected and from the local work trees; nothing is stored. A repository that cannot be read
//! (no connected account, rate limit, offline) is reported in `failures` and never hides the
//! items of the others. Port of `workspaces/launchpad-service.ts`.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use futures_lite::future::zip;
use gitaverse_app_integrations::{
    IssueListQuery, IssueService, PullRequestFilter, PullRequestListQuery, PullRequestService,
};
use gitaverse_app_session::{RepositorySession, SessionVisibility};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Priority, Result};
use gitaverse_ports::{
    FileKind, FileSystemPort, HostedIssue, HostedIssueState, HostedIssueStateFilter, HostedPage,
    HostedPageQuery, HostedPrQuery, HostedPrState, HostedPrStateFilter, HostedPullRequest,
    HostedReviewState,
};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::call::call_of;
use crate::errors::{fail, js_cmp, reason_of, ws_message};
use crate::model::WorkspaceRepo;
use crate::pool::{MAX_CONCURRENCY, Slot, clamp_option, map_pool};
use crate::sessions::{WithSessionOptions, WorkspaceSessions, with_session};
use crate::wip_service::{StatusReader, WipRead, WipRepo, WorkspaceSource, read_wip};

/// Lists pull requests for the Launchpad (TS `LaunchpadServiceDeps['pullRequests']`,
/// implemented by `PullRequestService`).
pub trait PullRequestLister: Send + Sync {
    /// One page of pull requests.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::list`.
    fn list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        query: &'a PullRequestListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>>;
}

impl PullRequestLister for PullRequestService {
    fn list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        query: &'a PullRequestListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(PullRequestService::list(self, session.as_ref(), query, o))
    }
}

/// Lists issues for the Launchpad (TS `LaunchpadServiceDeps['issues']`, implemented by
/// `IssueService`).
pub trait IssueLister: Send + Sync {
    /// One page of issues.
    ///
    /// # Errors
    ///
    /// See `IssueService::list`.
    fn list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        query: &'a IssueListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>>;
}

impl IssueLister for IssueService {
    fn list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        query: &'a IssueListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(IssueService::list(self, session.as_ref(), query, o))
    }
}

/// Where an inbox item comes from (TS `LaunchpadKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchpadKind {
    /// A pull request.
    Pr,
    /// An issue.
    Issue,
    /// A repository with uncommitted changes.
    Wip,
}

/// Every kind (TS `allKinds`).
const ALL_KINDS: [LaunchpadKind; 3] = [LaunchpadKind::Pr, LaunchpadKind::Issue, LaunchpadKind::Wip];

/// Whose items to show (TS `LaunchpadScope`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchpadScope {
    /// Everybody's.
    All,
    /// Authored by you.
    Mine,
    /// Assigned to you.
    Assigned,
    /// Your review is requested (pull requests only).
    ReviewRequested,
}

/// Fields every item has (TS `LaunchpadItemBase`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadItemBase {
    /// Stable across refreshes: `pr:<url>`, `issue:<url>`, `wip:<repoId>`.
    pub id: String,
    /// The repository record id.
    pub repo_id: String,
    /// Its path.
    pub repo_path: String,
    /// Its display name.
    pub repo_name: String,
    /// The title (the branch, or the repository name, for work in progress).
    pub title: String,
    /// Unix seconds; `None` (`null`) for work in progress (it is current by definition).
    pub updated_at: Option<i64>,
    /// The web page; `None` (`null`) for work in progress.
    pub web_url: Option<String>,
}

/// The fields of a pull request item (TS `LaunchpadPullRequest` beyond the base).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadPullRequest {
    /// The number.
    pub number: u64,
    /// Open, closed or merged.
    pub state: HostedPrState,
    /// A draft.
    pub draft: bool,
    /// The author's login.
    pub author: String,
    /// The head branch.
    pub head_branch: String,
    /// The base branch.
    pub base_branch: String,
    /// The review state.
    pub review_state: HostedReviewState,
    /// Mergeable, when known.
    pub mergeable: Option<bool>,
    /// Labels.
    pub labels: Vec<String>,
}

/// The fields of an issue item (TS `LaunchpadIssue` beyond the base).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadIssue {
    /// The number.
    pub number: u64,
    /// The tracker key (`#5`, `PROJ-5`).
    pub key: String,
    /// Open or closed.
    pub state: HostedIssueState,
    /// The author's login.
    pub author: String,
    /// Labels.
    pub labels: Vec<String>,
    /// Assignee logins.
    pub assignees: Vec<String>,
}

/// The fields of a work-in-progress item (TS `LaunchpadWip` beyond the base).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadWip {
    /// The WIP row.
    pub wip: WipRepo,
}

/// The kind-specific part of an item, tagged by `kind` as in TS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LaunchpadDetail {
    /// A pull request.
    Pr(LaunchpadPullRequest),
    /// An issue.
    Issue(LaunchpadIssue),
    /// Work in progress.
    Wip(LaunchpadWip),
}

/// One inbox item (TS `LaunchpadItem`, the union of the three item types).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchpadItem {
    /// The common fields.
    #[serde(flatten)]
    pub base: LaunchpadItemBase,
    /// The kind and its fields.
    #[serde(flatten)]
    pub detail: LaunchpadDetail,
}

impl LaunchpadItem {
    /// The item's kind.
    pub fn kind(&self) -> LaunchpadKind {
        match self.detail {
            LaunchpadDetail::Pr(_) => LaunchpadKind::Pr,
            LaunchpadDetail::Issue(_) => LaunchpadKind::Issue,
            LaunchpadDetail::Wip(_) => LaunchpadKind::Wip,
        }
    }
}

/// Which items to list (TS `LaunchpadFilters['state']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchpadStateFilter {
    /// Open items (default).
    Open,
    /// Open and closed items.
    All,
}

/// Filters of [`LaunchpadService::items`] (TS `LaunchpadFilters`).
#[derive(Debug, Clone, Default)]
pub struct LaunchpadFilters {
    /// Default: all three kinds.
    pub kinds: Option<Vec<LaunchpadKind>>,
    /// Pull requests: author / assignee / requested reviewer is you. Issues: author /
    /// assignee.
    pub scope: Option<LaunchpadScope>,
    /// Restrict to these repositories.
    pub repo_ids: Option<Vec<String>>,
    /// Case-insensitive text found in the title, repository, labels, branches or `#number`.
    pub text: Option<String>,
    /// Default `Open`.
    pub state: Option<LaunchpadStateFilter>,
    /// Show draft pull requests (default true).
    pub drafts: Option<bool>,
    /// Keep at most this many items (default 500, at least 1); `truncated` is set when more
    /// matched.
    pub limit: Option<usize>,
}

/// What a skipped or failed source was (TS `'pr' | 'issue' | 'wip' | 'repo'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchpadSource {
    /// Pull requests.
    Pr,
    /// Issues.
    Issue,
    /// Work in progress.
    Wip,
    /// The repository itself.
    Repo,
}

/// Why a source was left out without being an error (TS `LaunchpadSkipped['reason']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchpadSkipReason {
    /// No remote of a known hosting provider.
    NotHosted,
    /// No issue tracker configured.
    NoTracker,
    /// The folder is gone.
    Missing,
    /// A bare repository has no working tree.
    Bare,
    /// The scope does not apply (review requests of issues).
    NotApplicable,
}

/// A source of a repository left out without being an error (TS `LaunchpadSkipped`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadSkipped {
    /// The repository record id.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// The source.
    pub source: LaunchpadSource,
    /// Why.
    pub reason: LaunchpadSkipReason,
}

/// A source that failed for one repository (TS `LaunchpadFailure`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadFailure {
    /// The repository record id.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// The source.
    pub source: LaunchpadSource,
    /// The error.
    pub error: AppError,
}

/// Matching items per kind before the limit (TS `LaunchpadResult['counts']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadCounts {
    /// Pull requests.
    pub pr: usize,
    /// Issues.
    pub issue: usize,
    /// Work in progress.
    pub wip: usize,
}

/// The inbox (TS `LaunchpadResult`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadResult {
    /// The items, work in progress first, then newest first.
    pub items: Vec<LaunchpadItem>,
    /// Sources left out.
    pub skipped: Vec<LaunchpadSkipped>,
    /// Sources that failed.
    pub failures: Vec<LaunchpadFailure>,
    /// Matching items per kind before the limit (for a status-bar summary).
    pub counts: LaunchpadCounts,
    /// More items matched than the limit, or a provider had more pages than were read.
    pub truncated: bool,
}

/// Call options of [`LaunchpadService::items`] (TS `LaunchpadOptions` without its
/// `CallOptions` half).
#[derive(Debug, Clone, Copy, Default)]
pub struct LaunchpadOptions {
    /// Repositories read at the same time (default 3, at most 16).
    pub concurrency: Option<u32>,
    /// Pages read per repository and kind (default 2, clamped to 1..=20).
    pub max_pages: Option<u32>,
    /// Items per page (default 50, clamped to 1..=100).
    pub per_page: Option<u32>,
}

/// Dependencies of [`LaunchpadService`] (TS `LaunchpadServiceDeps`).
#[derive(Clone)]
pub struct LaunchpadServiceDeps {
    /// Where the workspace comes from.
    pub workspaces: Arc<dyn WorkspaceSource>,
    /// The session registry and its leases.
    pub sessions: WorkspaceSessions,
    /// The file system (missing folders are skipped).
    pub fs: Arc<dyn FileSystemPort>,
    /// Pull request listing.
    pub pull_requests: Arc<dyn PullRequestLister>,
    /// Issue listing.
    pub issues: Arc<dyn IssueLister>,
    /// The shared status reader.
    pub status: Arc<dyn StatusReader>,
    /// Default concurrency (3).
    pub concurrency: Option<u32>,
}

impl fmt::Debug for LaunchpadServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchpadServiceDeps")
            .field("sessions", &self.sessions)
            .field("concurrency", &self.concurrency)
            .finish_non_exhaustive()
    }
}

/// Default item limit.
pub const DEFAULT_LAUNCHPAD_LIMIT: usize = 500;

/// Paging bounds: the inbox must never walk a provider's whole history.
const MAX_PAGES: usize = 20;
const MAX_PER_PAGE: usize = 100;

/// Pages and page size of `o`, defaulted and clamped.
fn paging(o: &LaunchpadOptions) -> (usize, u32) {
    let pages = clamp_option(o.max_pages, 2, MAX_PAGES);
    let per_page = clamp_option(o.per_page, 50, MAX_PER_PAGE);
    (pages, u32::try_from(per_page).unwrap_or(100))
}

/// What one repository contributed.
#[derive(Debug, Default)]
struct RepoRead {
    items: Vec<LaunchpadItem>,
    skipped: Vec<LaunchpadSkipped>,
    failures: Vec<LaunchpadFailure>,
    truncated: bool,
}

impl RepoRead {
    fn append(&mut self, other: Self) {
        self.items.extend(other.items);
        self.skipped.extend(other.skipped);
        self.failures.extend(other.failures);
        self.truncated |= other.truncated;
    }

    /// Records a failed source: a skip when it only means "not hosted" or "no tracker".
    fn fail(&mut self, repo: &WorkspaceRepo, source: LaunchpadSource, error: AppError) {
        match classify(&error) {
            Some(reason) => self.skipped.push(LaunchpadSkipped {
                repo_id: repo.id.clone(),
                path: repo.path.clone(),
                source,
                reason,
            }),
            None => self.failures.push(LaunchpadFailure {
                repo_id: repo.id.clone(),
                path: repo.path.clone(),
                source,
                error,
            }),
        }
    }

    fn skip(&mut self, repo: &WorkspaceRepo, source: LaunchpadSource, reason: LaunchpadSkipReason) {
        self.skipped.push(LaunchpadSkipped {
            repo_id: repo.id.clone(),
            path: repo.path.clone(),
            source,
            reason,
        });
    }
}

fn classify(e: &AppError) -> Option<LaunchpadSkipReason> {
    let reason = reason_of(e);
    match e.code() {
        ErrorCode::NotFound if matches!(reason, Some("noHostedRemote" | "unknownProvider")) => {
            Some(LaunchpadSkipReason::NotHosted)
        }
        ErrorCode::PreconditionFailed if reason == Some("noTracker") => {
            Some(LaunchpadSkipReason::NoTracker)
        }
        _ => None,
    }
}

/// Normalised text for case-insensitive matching (NFKC, lower case).
fn fold(s: &str) -> String {
    s.nfkc().collect::<String>().to_lowercase()
}

/// Whether `item` contains the folded `needle` (in the title, repository name, `#number`,
/// branches, author, labels, key or assignees).
pub fn matches_text(item: &LaunchpadItem, needle: &str) -> bool {
    let mut hay: Vec<String> = vec![item.base.title.clone(), item.base.repo_name.clone()];
    match &item.detail {
        LaunchpadDetail::Pr(pr) => {
            hay.push(format!("#{}", pr.number));
            hay.push(pr.head_branch.clone());
            hay.push(pr.base_branch.clone());
            hay.push(pr.author.clone());
            hay.extend(pr.labels.iter().cloned());
        }
        LaunchpadDetail::Issue(issue) => {
            hay.push(format!("#{}", issue.number));
            hay.push(issue.key.clone());
            hay.push(issue.author.clone());
            hay.extend(issue.labels.iter().cloned());
            hay.extend(issue.assignees.iter().cloned());
        }
        LaunchpadDetail::Wip(w) => {
            if let Some(branch) = &w.wip.branch {
                hay.push(branch.clone());
            }
        }
    }
    hay.iter().any(|h| fold(h).contains(needle))
}

/// Orders items: work in progress first (workspace order), then newest update first, then by
/// id.
pub fn compare_items(a: &LaunchpadItem, b: &LaunchpadItem) -> Ordering {
    let (aw, bw) = (
        a.kind() == LaunchpadKind::Wip,
        b.kind() == LaunchpadKind::Wip,
    );
    if aw || bw {
        return bw.cmp(&aw);
    }
    let d = b
        .base
        .updated_at
        .unwrap_or(0)
        .cmp(&a.base.updated_at.unwrap_or(0));
    if d != Ordering::Equal {
        return d;
    }
    js_cmp(&a.base.id, &b.base.id)
}

/// Aggregates pull requests, issues and WIP of a workspace.
pub struct LaunchpadService {
    deps: LaunchpadServiceDeps,
}

impl fmt::Debug for LaunchpadService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchpadService")
            .field("deps", &self.deps)
            .finish()
    }
}

impl LaunchpadService {
    /// The service over `deps`.
    pub fn new(deps: LaunchpadServiceDeps) -> Self {
        Self { deps }
    }

    /// The inbox of `workspace_id`.
    ///
    /// - Items that several repositories of the workspace share (two clones of one hosted
    ///   repository) appear once, under the first repository.
    /// - `ReviewRequested` has no meaning for issues: they are left out (`NotApplicable`).
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown workspace, `InvalidArgument` for bad filters, `Cancelled` /
    /// `Timeout`; per-repository problems are in `failures` / `skipped`.
    pub async fn items(
        &self,
        workspace_id: &str,
        filters: &LaunchpadFilters,
        lo: &LaunchpadOptions,
        o: &CallOptions,
    ) -> Result<LaunchpadResult> {
        let limit = filters.limit.unwrap_or(DEFAULT_LAUNCHPAD_LIMIT);
        if limit < 1 {
            return Err(fail(
                ErrorCode::InvalidArgument,
                ws_message!("launchpad.limit", "The item limit must be at least 1."),
            ));
        }
        let kinds: HashSet<LaunchpadKind> = filters.kinds.as_ref().map_or_else(
            || ALL_KINDS.into_iter().collect(),
            |k| k.iter().copied().collect(),
        );
        let ws = self.deps.workspaces.get(workspace_id, o).await?;
        let wanted: Option<HashSet<&str>> = filters
            .repo_ids
            .as_ref()
            .map(|ids| ids.iter().map(String::as_str).collect());
        let repos: Vec<&WorkspaceRepo> = ws
            .repos
            .iter()
            .filter(|r| {
                wanted
                    .as_ref()
                    .is_none_or(|ids| ids.contains(r.id.as_str()))
            })
            .collect();
        let call = call_of(o, Some(Priority::Background));
        let limit_repos = clamp_option(
            lo.concurrency,
            self.deps
                .concurrency
                .map_or(3, |c| usize::try_from(c).unwrap_or(usize::MAX)),
            MAX_CONCURRENCY,
        );
        let kinds = &kinds;
        let call = &call;
        let slots = map_pool(
            &repos,
            limit_repos,
            |repo, _| self.read_repo(repo, kinds, filters, lo, call),
            Some(&o.cancel),
        )
        .await;
        if o.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        let mut all: Vec<LaunchpadItem> = Vec::new();
        let mut skipped = Vec::new();
        let mut failures = Vec::new();
        let mut truncated = false;
        let mut seen: HashSet<String> = HashSet::new();
        for slot in slots {
            let Slot::Ran(r) = slot else {
                continue;
            };
            skipped.extend(r.skipped);
            failures.extend(r.failures);
            truncated |= r.truncated;
            for item in r.items {
                if seen.insert(item.base.id.clone()) {
                    all.push(item);
                }
            }
        }
        let needle = filters
            .text
            .as_deref()
            .map(|t| fold(crate::errors::js_trim(t)))
            .unwrap_or_default();
        let drafts = filters.drafts.unwrap_or(true);
        let mut matching: Vec<LaunchpadItem> = all
            .into_iter()
            .filter(|i| needle.is_empty() || matches_text(i, &needle))
            .filter(|i| drafts || !matches!(&i.detail, LaunchpadDetail::Pr(pr) if pr.draft))
            .collect();
        // `sort_by` is stable: equal items keep workspace order.
        matching.sort_by(compare_items);
        let count = |k: LaunchpadKind| matching.iter().filter(|i| i.kind() == k).count();
        let counts = LaunchpadCounts {
            pr: count(LaunchpadKind::Pr),
            issue: count(LaunchpadKind::Issue),
            wip: count(LaunchpadKind::Wip),
        };
        let truncated = truncated || matching.len() > limit;
        matching.truncate(limit);
        Ok(LaunchpadResult {
            items: matching,
            skipped,
            failures,
            counts,
            truncated,
        })
    }

    async fn read_repo(
        &self,
        repo: &WorkspaceRepo,
        kinds: &HashSet<LaunchpadKind>,
        filters: &LaunchpadFilters,
        lo: &LaunchpadOptions,
        call: &CallOptions,
    ) -> RepoRead {
        let mut out = RepoRead::default();
        let stat = match self.deps.fs.stat(Path::new(&repo.path), call).await {
            Ok(stat) => stat,
            Err(error) => {
                out.failures.push(LaunchpadFailure {
                    repo_id: repo.id.clone(),
                    path: repo.path.clone(),
                    source: LaunchpadSource::Repo,
                    error,
                });
                return out;
            }
        };
        if stat.map(|s| s.kind) != Some(FileKind::Directory) {
            out.skip(repo, LaunchpadSource::Repo, LaunchpadSkipReason::Missing);
            return out;
        }
        let opened = with_session(
            &self.deps.sessions,
            &repo.path,
            WithSessionOptions {
                visibility: Some(SessionVisibility::Background),
                keep_open: false,
            },
            call,
            |session, _| async move {
                let session = &session;
                let wip = async {
                    if kinds.contains(&LaunchpadKind::Wip) {
                        self.wip(session, repo, call).await
                    } else {
                        RepoRead::default()
                    }
                };
                let prs = async {
                    if kinds.contains(&LaunchpadKind::Pr) {
                        self.prs(session, repo, filters, lo, call).await
                    } else {
                        RepoRead::default()
                    }
                };
                let issues = async {
                    if kinds.contains(&LaunchpadKind::Issue) {
                        self.issues(session, repo, filters, lo, call).await
                    } else {
                        RepoRead::default()
                    }
                };
                let (wip, (prs, issues)) = zip(wip, zip(prs, issues)).await;
                let mut read = wip;
                read.append(prs);
                read.append(issues);
                Ok(read)
            },
        )
        .await;
        match opened {
            Ok(read) => out.append(read),
            Err(error) => out.failures.push(LaunchpadFailure {
                repo_id: repo.id.clone(),
                path: repo.path.clone(),
                source: LaunchpadSource::Repo,
                error,
            }),
        }
        out
    }

    async fn wip(
        &self,
        session: &Arc<RepositorySession>,
        repo: &WorkspaceRepo,
        call: &CallOptions,
    ) -> RepoRead {
        let mut out = RepoRead::default();
        match read_wip(self.deps.status.as_ref(), session, repo, call).await {
            Err(e) => out.fail(repo, LaunchpadSource::Wip, e),
            Ok(WipRead::Bare) => out.skip(repo, LaunchpadSource::Wip, LaunchpadSkipReason::Bare),
            Ok(WipRead::Row(row)) => {
                if row.dirty {
                    out.items.push(LaunchpadItem {
                        base: LaunchpadItemBase {
                            id: format!("wip:{}", repo.id),
                            repo_id: repo.id.clone(),
                            repo_path: repo.path.clone(),
                            repo_name: repo.name.clone(),
                            title: row.branch.clone().unwrap_or_else(|| repo.name.clone()),
                            updated_at: None,
                            web_url: None,
                        },
                        detail: LaunchpadDetail::Wip(LaunchpadWip { wip: row }),
                    });
                }
            }
        }
        out
    }

    async fn prs(
        &self,
        session: &Arc<RepositorySession>,
        repo: &WorkspaceRepo,
        filters: &LaunchpadFilters,
        lo: &LaunchpadOptions,
        call: &CallOptions,
    ) -> RepoRead {
        let mut out = RepoRead::default();
        let (pages, per_page) = paging(lo);
        let filter = match filters.scope.unwrap_or(LaunchpadScope::All) {
            LaunchpadScope::All => None,
            LaunchpadScope::Mine => Some(PullRequestFilter::Mine),
            LaunchpadScope::Assigned => Some(PullRequestFilter::Assigned),
            LaunchpadScope::ReviewRequested => Some(PullRequestFilter::ReviewRequested),
        };
        let mut query = PullRequestListQuery {
            query: HostedPrQuery {
                page: HostedPageQuery {
                    cursor: None,
                    per_page: Some(per_page),
                },
                state: Some(match filters.state.unwrap_or(LaunchpadStateFilter::Open) {
                    LaunchpadStateFilter::Open => HostedPrStateFilter::Open,
                    LaunchpadStateFilter::All => HostedPrStateFilter::All,
                }),
                ..HostedPrQuery::default()
            },
            filter,
            remote: None,
        };
        for _ in 0..pages {
            let page = match self.deps.pull_requests.list(session, &query, call).await {
                Ok(page) => page,
                Err(e) => {
                    out.fail(repo, LaunchpadSource::Pr, e);
                    return out;
                }
            };
            for pr in page.items {
                out.items.push(LaunchpadItem {
                    base: LaunchpadItemBase {
                        id: format!("pr:{}", pr.web_url),
                        repo_id: repo.id.clone(),
                        repo_path: repo.path.clone(),
                        repo_name: repo.name.clone(),
                        title: pr.title,
                        updated_at: Some(pr.updated_at),
                        web_url: Some(pr.web_url),
                    },
                    detail: LaunchpadDetail::Pr(LaunchpadPullRequest {
                        number: pr.number,
                        state: pr.state,
                        draft: pr.draft,
                        author: pr.author.login,
                        head_branch: pr.head.ref_name,
                        base_branch: pr.base.ref_name,
                        review_state: pr.review_state,
                        mergeable: pr.mergeable,
                        labels: pr.labels,
                    }),
                });
            }
            match page.next_cursor {
                None => return out,
                Some(cursor) => query.query.page.cursor = Some(cursor),
            }
        }
        out.truncated = true;
        out
    }

    async fn issues(
        &self,
        session: &Arc<RepositorySession>,
        repo: &WorkspaceRepo,
        filters: &LaunchpadFilters,
        lo: &LaunchpadOptions,
        call: &CallOptions,
    ) -> RepoRead {
        let mut out = RepoRead::default();
        let scope = filters.scope.unwrap_or(LaunchpadScope::All);
        if scope == LaunchpadScope::ReviewRequested {
            out.skip(
                repo,
                LaunchpadSource::Issue,
                LaunchpadSkipReason::NotApplicable,
            );
            return out;
        }
        let (pages, per_page) = paging(lo);
        let mut query = IssueListQuery {
            page: HostedPageQuery {
                cursor: None,
                per_page: Some(per_page),
            },
            state: Some(match filters.state.unwrap_or(LaunchpadStateFilter::Open) {
                LaunchpadStateFilter::Open => HostedIssueStateFilter::Open,
                LaunchpadStateFilter::All => HostedIssueStateFilter::All,
            }),
            author: (scope == LaunchpadScope::Mine).then(|| "@me".to_owned()),
            assignee: (scope == LaunchpadScope::Assigned).then(|| "@me".to_owned()),
            ..IssueListQuery::default()
        };
        for _ in 0..pages {
            let page = match self.deps.issues.list(session, &query, call).await {
                Ok(page) => page,
                Err(e) => {
                    out.fail(repo, LaunchpadSource::Issue, e);
                    return out;
                }
            };
            for issue in page.items {
                out.items.push(LaunchpadItem {
                    base: LaunchpadItemBase {
                        id: format!("issue:{}", issue.web_url),
                        repo_id: repo.id.clone(),
                        repo_path: repo.path.clone(),
                        repo_name: repo.name.clone(),
                        title: issue.title,
                        updated_at: Some(issue.updated_at),
                        web_url: Some(issue.web_url),
                    },
                    detail: LaunchpadDetail::Issue(LaunchpadIssue {
                        number: issue.number,
                        key: issue.key,
                        state: issue.state,
                        author: issue.author.login,
                        labels: issue.labels,
                        assignees: issue.assignees.into_iter().map(|a| a.login).collect(),
                    }),
                });
            }
            match page.next_cursor {
                None => return out,
                Some(cursor) => query.page.cursor = Some(cursor),
            }
        }
        out.truncated = true;
        out
    }
}

#[cfg(test)]
#[path = "launchpad_service_tests.rs"]
mod tests;
