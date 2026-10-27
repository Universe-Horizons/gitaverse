//! `PullRequestService` (port of `integrations/pull-requests.ts`): pull requests of the
//! repository's hosted remote — list with filters (F-105), create with templates and drafts
//! (F-104, F-113), detail, merge and review (F-114, F-116), diff (F-115), and checkout into a
//! branch or a new worktree, also from forks (F-106).
//!
//! Checkout uses the remote services (adding a fork's remote and fetching it, both undoable)
//! and the local branch/worktree commands, so every git change is journaled. A failure after a
//! fork remote was added removes that remote again (rollback).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::RunOptions;
use gitaverse_app_local::{CheckoutPolicy, CheckoutRequest, WorktreeAddRequest};
use gitaverse_app_remote::{
    FetchCallOptions, FetchRequest, NetworkCallOptions, RemoteAddRequest, RemoteFetcher,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{Ref, RefName};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    FetchRemotes, HostedMergeResult, HostedMergeSpec, HostedPage, HostedPageQuery, HostedPrHead,
    HostedPrQuery, HostedPrSpec, HostedPrStateFilter, HostedPrTemplate, HostedPullRequest,
    HostedRepoId, HostedReview, HostedReviewSpec, RefListOptions,
};
use serde::{Deserialize, Serialize};

use crate::facades::{BranchCommands, RemoteCommands, WorktreeCommands};
use crate::issues::{anonymous_filter, check_number, resolve_me};
use crate::remote_matcher::{HostedRemote, RemoteMatcher};
use crate::remote_url::same_repo;
use crate::support::{integration_error, js_len, js_trim, same_text, strip_marks};

/// Fetches one refspec from a remote (`git fetch <remote> <refspec>`); for deleted forks.
pub trait PullRequestRefFetcher: Send + Sync {
    /// Fetches `refspec` from `remote`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a refspec that is not a pull request ref, and the fetch's
    /// errors.
    fn fetch_ref<'a>(
        &'a self,
        session: &'a RepositorySession,
        remote: &'a str,
        refspec: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

/// Dependencies of [`PullRequestService`] (subsets of the local and remote facades).
#[derive(Clone)]
pub struct PullRequestServiceDeps {
    /// The hosted remotes.
    pub matcher: Arc<RemoteMatcher>,
    /// Remotes: list, add (fork remotes), remove (rollback).
    pub remotes: Arc<dyn RemoteCommands>,
    /// Fetches the head's remote.
    pub fetch: Arc<dyn RemoteFetcher>,
    /// Checks out and tracks the head branch. The local module's checkout and worktree add
    /// start from the resolved commit, so tracking is set here.
    pub branches: Arc<dyn BranchCommands>,
    /// New linked worktrees.
    pub worktrees: Arc<dyn WorktreeCommands>,
    /// Fetches `checkout_ref` when the head repository is gone; `None`: such PRs fail.
    pub ref_fetcher: Option<Arc<dyn PullRequestRefFetcher>>,
}

impl fmt::Debug for PullRequestServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PullRequestServiceDeps")
            .field("ref_fetcher", &self.ref_fetcher.is_some())
            .finish_non_exhaustive()
    }
}

/// Quick filters of the PR list (F-105).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestFilter {
    /// No personal filter.
    All,
    /// Authored by the account.
    Mine,
    /// The account's review is requested.
    ReviewRequested,
    /// Assigned to the account.
    Assigned,
}

/// Input of [`PullRequestService::list`] (TS `PullRequestListQuery extends HostedPrQuery`).
/// `@me` in author/assignee/reviewer is the account.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullRequestListQuery {
    /// The provider query.
    pub query: HostedPrQuery,
    /// A quick filter.
    pub filter: Option<PullRequestFilter>,
    /// Remote whose hosted repository to list (default the primary one).
    pub remote: Option<String>,
}

/// Input of [`PullRequestService::create`] (F-104, F-113).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullRequestCreateRequest {
    /// The title (trimmed).
    pub title: String,
    /// `None`: the repository's PR template (`template`), else empty.
    pub body: Option<String>,
    /// Name of the template to use (default the first one) when `body` is `None`.
    pub template: Option<String>,
    /// Head branch name (short, or `refs/heads/...`).
    pub branch: String,
    /// The git remote the head branch was pushed to (a fork); default the branch's upstream
    /// remote.
    pub head_remote: Option<String>,
    /// Base branch; default the repository's default branch.
    pub base: Option<String>,
    /// Open as a draft.
    pub draft: Option<bool>,
    /// Reviewer logins.
    pub reviewers: Option<Vec<String>>,
    /// Assignee logins.
    pub assignees: Option<Vec<String>>,
    /// Labels.
    pub labels: Option<Vec<String>>,
    /// Base repository's remote (default the primary one).
    pub remote: Option<String>,
}

/// Where a pull request is checked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestCheckoutMode {
    /// Switch this worktree (the default).
    #[default]
    Branch,
    /// A new linked worktree.
    Worktree,
}

/// Input of [`PullRequestService::checkout`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PullRequestCheckoutOptions {
    /// `Branch` (default): switch this worktree; `Worktree`: a new linked worktree.
    pub mode: Option<PullRequestCheckoutMode>,
    /// Native absolute path of the new worktree (default `<repo>-pr-<n>` next to the repo).
    pub worktree_path: Option<String>,
    /// Local branch name (default: the head branch, `<owner>-<branch>` for forks).
    pub branch_name: Option<String>,
    /// Local changes on switch (default `Refuse`).
    pub policy: Option<CheckoutPolicy>,
    /// Base repository's remote (default the primary one).
    pub remote: Option<String>,
}

/// The pull request to check out: by number, or already loaded (TS `number |
/// HostedPullRequest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestTarget {
    /// Fetched from the provider first.
    Number(u64),
    /// Used as is.
    PullRequest(Box<HostedPullRequest>),
}

impl From<u64> for PullRequestTarget {
    fn from(n: u64) -> Self {
        Self::Number(n)
    }
}

impl From<HostedPullRequest> for PullRequestTarget {
    fn from(pr: HostedPullRequest) -> Self {
        Self::PullRequest(Box::new(pr))
    }
}

/// Outcome of a PR checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCheckoutResult {
    /// The pull request.
    pub pull_request: HostedPullRequest,
    /// The local branch.
    pub branch: String,
    /// The remote the head was fetched from.
    pub remote: String,
    /// A fork remote was added for this checkout.
    pub added_remote: bool,
    /// The local branch existed already (tracking the PR head) and was reused.
    pub reused_branch: bool,
    /// The new branch tracks the PR head's remote-tracking branch. False when the head came
    /// from a PR ref (`origin/pr/7`, nothing to track) or setting the upstream failed (the
    /// checkout stands; the branch just has no upstream).
    pub tracking: bool,
    /// What the branch was created from (`origin/feature`, `origin/pr/7`).
    pub start_point: String,
    /// The new worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Journal entries of the git changes (remote add, fetch, checkout / worktree add,
    /// upstream).
    pub journal_entry_ids: Vec<String>,
}

/// `<repo>-pr-<n>` next to the repository's worktree, keeping the path's separator style;
/// `None` for a bare repository.
pub fn default_worktree_path(worktree: Option<&str>, pr_number: u64) -> Option<String> {
    let trimmed = worktree?.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("{trimmed}-pr-{pr_number}"))
}

/// A remote name for a fork owner: `[A-Za-z0-9._-]`, unique among `taken`.
pub fn fork_remote_name<S: std::hash::BuildHasher>(
    owner: &str,
    taken: &HashSet<String, S>,
) -> String {
    let mut replaced = String::with_capacity(owner.len());
    let mut in_run = false;
    for c in strip_marks(owner).chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            replaced.push(c);
            in_run = false;
        } else if !in_run {
            replaced.push('-');
            in_run = true;
        }
    }
    let trimmed = replaced.trim_matches(['-', '.']);
    let mut base = String::with_capacity(trimmed.len());
    for c in trimmed.chars() {
        if c == '.' && base.ends_with('.') {
            continue;
        }
        base.push(c);
    }
    base.truncate(64);
    if base.is_empty() || base.to_ascii_lowercase().ends_with(".lock") {
        "fork".clone_into(&mut base);
    }
    let mut name = base.clone();
    let mut i = 2;
    while taken.contains(&name) {
        name = format!("{base}-{i}");
        i += 1;
    }
    name
}

const MAX_TITLE_LENGTH: usize = 1024;

/// A valid short branch name that git cannot mistake for an option.
fn is_branch_name(name: &str) -> bool {
    !name.starts_with('-') && RefName::parse(&format!("refs/heads/{name}")).is_ok()
}

fn invalid(key: &'static str, fallback: &'static str) -> AppError {
    integration_error(ErrorCode::InvalidArgument, key, fallback)
}

async fn list_refs(
    session: &RepositorySession,
    pattern: &str,
    o: &CallOptions,
) -> Result<Vec<Ref>> {
    session
        .engine
        .refs
        .list(
            &session.info,
            &RefListOptions {
                patterns: vec![pattern.to_owned()],
            },
            o,
        )
        .await
}

/// Where the head was fetched from.
struct HeadSource {
    remote: String,
    start_point: String,
    tracking_ref: Option<String>,
    added_remote: bool,
}

/// Pull requests of a repository's hosted remote.
#[derive(Debug, Clone)]
pub struct PullRequestService {
    deps: PullRequestServiceDeps,
}

impl PullRequestService {
    /// The service over `deps`.
    pub fn new(deps: PullRequestServiceDeps) -> Self {
        Self { deps }
    }

    /// The hosted remote PR operations use (`remote`, else upstream/origin).
    ///
    /// # Errors
    ///
    /// `NotFound` (`reason: noHostedRemote`) and the matcher's errors.
    pub async fn context(
        &self,
        session: &RepositorySession,
        remote: Option<&str>,
        o: &CallOptions,
    ) -> Result<HostedRemote> {
        self.deps.matcher.primary(session, remote, o).await
    }

    /// Lists pull requests (F-105). Filters: `Mine` (author is the account), `Assigned`,
    /// `ReviewRequested`; `@me` in explicit fields works the same way.
    ///
    /// # Errors
    ///
    /// `AuthFailed` (`reason: anonymous`) when a personal filter is used without an account,
    /// `NotFound` when no remote is hosted, and the provider's errors.
    pub async fn list(
        &self,
        session: &RepositorySession,
        query: &PullRequestListQuery,
        o: &CallOptions,
    ) -> Result<HostedPage<HostedPullRequest>> {
        let ctx = self.context(session, query.remote.as_deref(), o).await?;
        let mut with_filter = query.query.clone();
        match query.filter {
            Some(PullRequestFilter::Mine) => with_filter.author = Some("@me".to_owned()),
            Some(PullRequestFilter::Assigned) => with_filter.assignee = Some("@me".to_owned()),
            Some(PullRequestFilter::ReviewRequested) => {
                with_filter.reviewer = Some("@me".to_owned());
            }
            Some(PullRequestFilter::All) | None => {}
        }
        let login = ctx.account.as_ref().map(|a| a.login.as_str());
        let mut q = resolve_me(&with_filter, login)?;
        if q.reviewer.as_deref() == Some("@me") {
            let Some(login) = login else {
                return Err(anonymous_filter());
            };
            q.reviewer = Some(login.to_owned());
        }
        ctx.provider.pull_requests().list(&ctx.repo, &q, o).await
    }

    /// One pull request, of `remote`'s repository (default the primary one).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad number, `NotFound`, and the provider's errors.
    pub async fn get(
        &self,
        session: &RepositorySession,
        number: u64,
        remote: Option<&str>,
        o: &CallOptions,
    ) -> Result<HostedPullRequest> {
        check_number(number)?;
        let ctx = self.context(session, remote, o).await?;
        ctx.provider.pull_requests().get(&ctx.repo, number, o).await
    }

    /// The open pull request whose head is `branch` (short name) on the hosted repository.
    ///
    /// # Errors
    ///
    /// `NotFound` when no remote is hosted, and the provider's errors.
    pub async fn for_branch(
        &self,
        session: &RepositorySession,
        branch: &str,
        o: &CallOptions,
    ) -> Result<Option<HostedPullRequest>> {
        let ctx = self.context(session, None, o).await?;
        let q = HostedPrQuery {
            page: HostedPageQuery {
                cursor: None,
                per_page: Some(10),
            },
            state: Some(HostedPrStateFilter::Open),
            head: Some(branch.to_owned()),
            ..HostedPrQuery::default()
        };
        let page = ctx.provider.pull_requests().list(&ctx.repo, &q, o).await?;
        Ok(page.items.into_iter().find(|p| p.head.ref_name == branch))
    }

    /// PR templates of the repository (F-113).
    ///
    /// # Errors
    ///
    /// `NotFound` when no remote is hosted, and the provider's errors.
    pub async fn templates(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<Vec<HostedPrTemplate>> {
        let ctx = self.context(session, None, o).await?;
        ctx.provider.templates(&ctx.repo, o).await
    }

    /// Creates a pull request (F-104) from `branch`, which must already be pushed. A head
    /// pushed to a fork (`head_remote`, or the branch's upstream remote) becomes a
    /// cross-repository PR.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (empty title or branch, no base, head equals base), `NotFound`
    /// (no hosted remote, unknown template or head remote), and the provider's errors
    /// (`PreconditionFailed` `alreadyExists`, ...).
    pub async fn create(
        &self,
        session: &RepositorySession,
        req: &PullRequestCreateRequest,
        o: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let title = js_trim(&req.title);
        if title.is_empty() || js_len(title) > MAX_TITLE_LENGTH {
            return Err(invalid("integration.pr.invalidTitle", "Enter a title."));
        }
        let branch = req
            .branch
            .strip_prefix("refs/heads/")
            .unwrap_or(&req.branch);
        if branch.is_empty() {
            return Err(invalid("integration.pr.invalidBranch", "Choose a branch."));
        }
        let base = self.context(session, req.remote.as_deref(), o).await?;
        let head_repo = self
            .head_repo(session, &base, branch, req.head_remote.as_deref(), o)
            .await?;
        let base_branch = if let Some(b) = &req.base {
            b.clone()
        } else {
            let repo = base.provider.repo(&base.repo, o).await?;
            repo.default_branch
                .ok_or_else(|| invalid("integration.pr.noBase", "Choose the base branch."))?
        };
        if head_repo.is_none() && base_branch == branch {
            return Err(invalid(
                "integration.pr.sameBranch",
                "The head and base branch are the same.",
            ));
        }
        let body = if let Some(b) = &req.body {
            b.clone()
        } else {
            let templates = base.provider.templates(&base.repo, o).await?;
            let t = match &req.template {
                None => templates.first(),
                Some(name) => {
                    let found = templates.iter().find(|x| same_text(&x.name, name));
                    if found.is_none() {
                        return Err(integration_error(
                            ErrorCode::NotFound,
                            "integration.pr.templateNotFound",
                            "The PR template {name} does not exist.",
                        )
                        .with_detail("name", name.as_str()));
                    }
                    found
                }
            };
            t.map(|t| t.body.clone()).unwrap_or_default()
        };
        let spec = HostedPrSpec {
            title: title.to_owned(),
            body,
            head: HostedPrHead {
                branch: branch.to_owned(),
                repo: head_repo,
            },
            base: base_branch,
            draft: req.draft.unwrap_or(false),
            reviewers: req.reviewers.clone().unwrap_or_default(),
            assignees: req.assignees.clone().unwrap_or_default(),
            labels: req.labels.clone().unwrap_or_default(),
        };
        base.provider
            .pull_requests()
            .create(&base.repo, &spec, o)
            .await
    }

    /// Merges a pull request (F-114). Not journaled: it changes the server, not the
    /// repository.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad number, `NotFound`, and the provider's errors
    /// (`PreconditionFailed` `headChanged`, `notMergeable`).
    pub async fn merge(
        &self,
        session: &RepositorySession,
        number: u64,
        spec: &HostedMergeSpec,
        o: &CallOptions,
    ) -> Result<HostedMergeResult> {
        check_number(number)?;
        let ctx = self.context(session, None, o).await?;
        ctx.provider
            .pull_requests()
            .merge(&ctx.repo, number, spec, o)
            .await
    }

    /// Submits a review with line comments and suggestions (F-116).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad number or a comment without a path or line, `NotFound`,
    /// and the provider's errors.
    pub async fn review(
        &self,
        session: &RepositorySession,
        number: u64,
        spec: &HostedReviewSpec,
        o: &CallOptions,
    ) -> Result<HostedReview> {
        check_number(number)?;
        if let Some(c) = spec
            .comments
            .iter()
            .find(|c| c.path.is_empty() || c.line == 0)
        {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.pr.invalidComment",
                "A review comment has no valid line.",
            )
            .with_detail("path", c.path.as_str()));
        }
        let ctx = self.context(session, None, o).await?;
        ctx.provider
            .pull_requests()
            .review(&ctx.repo, number, spec, o)
            .await
    }

    /// The unified diff of a pull request (F-115).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad number, `NotFound`, and the provider's errors.
    pub async fn diff(
        &self,
        session: &RepositorySession,
        number: u64,
        o: &CallOptions,
    ) -> Result<String> {
        check_number(number)?;
        let ctx = self.context(session, None, o).await?;
        ctx.provider
            .pull_requests()
            .diff(&ctx.repo, number, o)
            .await
    }

    /// Checks out a pull request (F-106): fetches its head (adding the fork's remote when no
    /// remote points at it, or fetching `checkout_ref` from the base remote when the fork is
    /// gone), then creates or reuses a local branch tracking the head and switches to it, or
    /// adds a new worktree on it.
    ///
    /// # Errors
    ///
    /// `NotFound` (`reason: headUnavailable`) when the head cannot be fetched,
    /// `PreconditionFailed` (`reason: branchExists`) when the local name is taken by an
    /// unrelated branch, `InvalidArgument` (bad number, head or branch name, worktree mode in
    /// a bare repository without a path), and the remote/branch/worktree commands' errors
    /// (`UnstagedChanges` for `Refuse`).
    pub async fn checkout(
        &self,
        session: &Arc<RepositorySession>,
        pr: impl Into<PullRequestTarget>,
        opts: &PullRequestCheckoutOptions,
        o: &RunOptions,
    ) -> Result<PullRequestCheckoutResult> {
        let co = &o.call;
        let base = self.context(session, opts.remote.as_deref(), co).await?;
        let pull = match pr.into() {
            PullRequestTarget::Number(n) => {
                check_number(n)?;
                base.provider.pull_requests().get(&base.repo, n, co).await?
            }
            PullRequestTarget::PullRequest(pr) => *pr,
        };
        // The head branch name comes from the server: never let it reach git unchecked.
        if !is_branch_name(&pull.head.ref_name) {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.pr.invalidHead",
                "The pull request has an invalid branch name.",
            )
            .with_detail("ref", pull.head.ref_name.as_str()));
        }
        // A caller-chosen name is checked before anything touches git (no remote to roll
        // back).
        if let Some(name) = &opts.branch_name
            && !is_branch_name(name)
        {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.pr.invalidBranch",
                "Invalid branch name.",
            )
            .with_detail("name", name.as_str()));
        }
        let mode = opts.mode.unwrap_or_default();
        let mut worktree_path = None;
        if mode == PullRequestCheckoutMode::Worktree {
            let path = opts.worktree_path.clone().or_else(|| {
                default_worktree_path(
                    session
                        .info
                        .worktree
                        .as_ref()
                        .map(gitaverse_domain::RepoPath::as_str),
                    pull.number,
                )
            });
            let Some(path) = path else {
                return Err(invalid(
                    "integration.pr.worktreePath",
                    "Choose a folder for the worktree.",
                ));
            };
            worktree_path = Some(path);
        }
        let mut journal: Vec<String> = Vec::new();
        let source = self
            .fetch_head(session, &base, &pull, &mut journal, o)
            .await?;
        let r = self
            .switch(
                session,
                &base,
                &pull,
                &source,
                opts,
                mode,
                worktree_path,
                &mut journal,
                o,
            )
            .await;
        match r {
            Ok((branch, reused, tracking, worktree_path)) => Ok(PullRequestCheckoutResult {
                pull_request: pull,
                branch,
                remote: source.remote,
                added_remote: source.added_remote,
                reused_branch: reused,
                tracking,
                start_point: source.start_point,
                worktree_path,
                journal_entry_ids: journal,
            }),
            Err(e) => {
                // The fork remote was added for this checkout only; removing it also drops
                // its remote-tracking refs. Never pass the caller's token: a cancelled
                // checkout must still clean up.
                if source.added_remote {
                    let _ = self
                        .deps
                        .remotes
                        .remove(session, &source.remote, &RunOptions::default())
                        .await;
                }
                Err(e)
            }
        }
    }

    /// The local branch, checkout or worktree add, and the upstream: `(branch, reused,
    /// tracking, worktree path)`.
    #[expect(clippy::too_many_arguments, reason = "the steps of one checkout")]
    async fn switch(
        &self,
        session: &Arc<RepositorySession>,
        base: &HostedRemote,
        pull: &HostedPullRequest,
        source: &HeadSource,
        opts: &PullRequestCheckoutOptions,
        mode: PullRequestCheckoutMode,
        worktree_path: Option<String>,
        journal: &mut Vec<String>,
        o: &RunOptions,
    ) -> Result<(String, bool, bool, Option<String>)> {
        let (name, reuse) = self
            .local_branch(
                session,
                base,
                pull,
                source.tracking_ref.as_deref(),
                opts.branch_name.as_deref(),
                &o.call,
            )
            .await?;
        let policy = opts.policy.unwrap_or_default();
        let mut worktree_path = worktree_path;
        if mode == PullRequestCheckoutMode::Branch {
            let r = if reuse {
                self.deps
                    .branches
                    .checkout(
                        session,
                        &name,
                        &CheckoutRequest {
                            policy,
                            ..CheckoutRequest::default()
                        },
                        o,
                    )
                    .await?
            } else {
                self.deps
                    .branches
                    .checkout(
                        session,
                        &source.start_point,
                        &CheckoutRequest {
                            policy,
                            create_branch: Some(name.clone()),
                            detach: false,
                        },
                        o,
                    )
                    .await?
            };
            journal.extend(r.journal_entry_id);
        } else {
            let path = worktree_path.clone().unwrap_or_default();
            let req = if reuse {
                WorktreeAddRequest {
                    path,
                    branch: Some(name.clone()),
                    ..WorktreeAddRequest::default()
                }
            } else {
                WorktreeAddRequest {
                    path,
                    new_branch: Some(name.clone()),
                    commitish: Some(source.start_point.clone()),
                    ..WorktreeAddRequest::default()
                }
            };
            let r = self.deps.worktrees.add(session, &req, o).await?;
            journal.extend(r.journal_entry_id);
            worktree_path = Some(r.value.path);
        }
        let mut tracking = reuse;
        if !reuse && source.tracking_ref.is_some() {
            let up = self
                .deps
                .branches
                .set_upstream(session, &name, Some(&source.start_point), o)
                .await;
            if let Ok(up) = up {
                tracking = true;
                journal.extend(up.journal_entry_id);
            }
        }
        Ok((name, reuse, tracking, worktree_path))
    }

    /// The fork a head branch lives in, or `None` for the base repository itself.
    async fn head_repo(
        &self,
        session: &RepositorySession,
        base: &HostedRemote,
        branch: &str,
        head_remote: Option<&str>,
        o: &CallOptions,
    ) -> Result<Option<HostedRepoId>> {
        let remote_name = if let Some(r) = head_remote {
            r.to_owned()
        } else {
            let full = format!("refs/heads/{branch}");
            let refs = list_refs(session, &full, o).await?;
            let upstream = refs
                .into_iter()
                .find(|r| r.name.as_str() == full)
                .and_then(|r| r.upstream_remote);
            let Some(upstream) = upstream else {
                return Ok(None);
            };
            upstream
        };
        let all = self.deps.matcher.match_all(session, o).await?;
        let Some(hit) = all.into_iter().find(|r| r.remote == remote_name) else {
            return match head_remote {
                None => Ok(None),
                Some(remote) => Err(integration_error(
                    ErrorCode::NotFound,
                    "integration.pr.headRemote",
                    "The remote {remote} is not on a connected hosting service.",
                )
                .with_detail("remote", remote)),
            };
        };
        Ok((!same_repo(&hit.repo, &base.repo)).then_some(hit.repo))
    }

    async fn fetch_head(
        &self,
        session: &Arc<RepositorySession>,
        base: &HostedRemote,
        pr: &HostedPullRequest,
        journal: &mut Vec<String>,
        o: &RunOptions,
    ) -> Result<HeadSource> {
        let co = &o.call;
        let head = &pr.head;
        let mut remote: Option<String> = None;
        let mut added_remote = false;
        if let Some(head_repo) = &head.repo {
            if same_repo(head_repo, &base.repo) {
                remote = Some(base.remote.clone());
            } else {
                let all = self.deps.matcher.match_all(session, co).await?;
                remote = all
                    .into_iter()
                    .find(|r| same_repo(&r.repo, head_repo))
                    .map(|r| r.remote);
                if remote.is_none()
                    && let Some(clone_url) = &head.clone_url
                {
                    // Every configured remote (hosted or not) and every remote-tracking
                    // namespace left behind by a removed remote is taken.
                    let configured = self.deps.remotes.list(session, co).await?;
                    let listed = list_refs(session, "refs/remotes/", co).await?;
                    let mut taken: HashSet<String> =
                        configured.into_iter().map(|r| r.name).collect();
                    for r in listed {
                        let rest = r.name.as_str().strip_prefix("refs/remotes/").unwrap_or("");
                        taken.insert(rest.split('/').next().unwrap_or("").to_owned());
                    }
                    let name = fork_remote_name(&head_repo.owner, &taken);
                    let added = self
                        .deps
                        .remotes
                        .add(
                            session,
                            &RemoteAddRequest {
                                name: name.clone(),
                                url: clone_url.clone(),
                                no_tags: None,
                            },
                            o,
                        )
                        .await?;
                    journal.extend(added.journal_entry_id);
                    remote = Some(name);
                    added_remote = true;
                }
            }
        }
        if let Some(remote) = remote {
            let fetched = self
                .deps
                .fetch
                .fetch(
                    session,
                    &FetchRequest {
                        remotes: Some(FetchRemotes::Names(vec![remote.clone()])),
                        ..FetchRequest::default()
                    },
                    &FetchCallOptions {
                        network: NetworkCallOptions {
                            run: o.clone(),
                            on_progress: None,
                        },
                        record: true,
                    },
                )
                .await;
            let fetched = match fetched {
                Ok(f) => f,
                Err(e) => {
                    if added_remote {
                        let _ = self
                            .deps
                            .remotes
                            .remove(session, &remote, &RunOptions::default())
                            .await;
                    }
                    return Err(e);
                }
            };
            journal.extend(fetched.journal_entry_id);
            let tracking = format!("refs/remotes/{remote}/{}", head.ref_name);
            let exists = list_refs(session, &tracking, co).await?;
            if exists.iter().any(|r| r.name.as_str() == tracking) {
                return Ok(HeadSource {
                    start_point: format!("{remote}/{}", head.ref_name),
                    remote,
                    tracking_ref: Some(tracking),
                    added_remote,
                });
            }
            if added_remote {
                // The fork exists but the branch is gone: drop the remote again, try the PR
                // ref.
                let _ = self
                    .deps
                    .remotes
                    .remove(session, &remote, &RunOptions::default())
                    .await;
                journal.clear();
            }
        }
        let (Some(checkout_ref), Some(fetcher)) = (&pr.checkout_ref, &self.deps.ref_fetcher) else {
            return Err(integration_error(
                ErrorCode::NotFound,
                "integration.pr.headUnavailable",
                "The branch of pull request #{number} is no longer available.",
            )
            .with_detail("reason", "headUnavailable")
            .with_detail("number", pr.number));
        };
        let target = format!("refs/remotes/{}/pr/{}", base.remote, pr.number);
        fetcher
            .fetch_ref(
                session,
                &base.remote,
                &format!("+{checkout_ref}:{target}"),
                co,
            )
            .await?;
        Ok(HeadSource {
            remote: base.remote.clone(),
            start_point: format!("{}/pr/{}", base.remote, pr.number),
            tracking_ref: None,
            added_remote: false,
        })
    }

    async fn local_branch(
        &self,
        session: &RepositorySession,
        base: &HostedRemote,
        pr: &HostedPullRequest,
        tracking_ref: Option<&str>,
        explicit: Option<&str>,
        o: &CallOptions,
    ) -> Result<(String, bool)> {
        let refs = list_refs(session, "refs/heads/", o).await?;
        let by_name: HashMap<&str, &Ref> = refs
            .iter()
            .map(|r| (r.name.as_str().strip_prefix("refs/heads/").unwrap_or(""), r))
            .collect();
        let candidates: Vec<String> = if let Some(name) = explicit {
            vec![name.to_owned()]
        } else {
            // `owner-branch`: `owner/branch` would be ambiguous with the fork remote's
            // `refs/remotes/owner/branch`. The owner comes from the server and may hold
            // characters git refuses (`~user` on Bitbucket DC), so it is sanitised like a
            // remote name; a name that is still invalid falls through to `pr/<n>`.
            let first = match &pr.head.repo {
                Some(repo) if !same_repo(repo, &base.repo) => format!(
                    "{}-{}",
                    fork_remote_name(&repo.owner, &HashSet::<String>::new()),
                    pr.head.ref_name
                ),
                _ => pr.head.ref_name.clone(),
            };
            [first, format!("pr/{}", pr.number)]
                .into_iter()
                .filter(|n| is_branch_name(n))
                .collect()
        };
        for name in &candidates {
            let Some(existing) = by_name.get(name.as_str()) else {
                return Ok((name.clone(), false));
            };
            if tracking_ref.is_some()
                && existing.upstream.as_ref().map(RefName::as_str) == tracking_ref
            {
                return Ok((name.clone(), true));
            }
        }
        Err(integration_error(
            ErrorCode::PreconditionFailed,
            "integration.pr.branchExists",
            "A different branch named {name} exists already; choose another name.",
        )
        .with_detail("reason", "branchExists")
        .with_detail("name", candidates.first().map_or("", String::as_str)))
    }
}
