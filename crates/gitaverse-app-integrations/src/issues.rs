//! `IssueService` (F-123; port of `integrations/issues.ts`): list, filter, read, create and edit
//! the issues of a repository's tracker (its default tracker, F-125).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    HostedIssue, HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedPage, HostedPrQuery,
    HostedRepoId, HostingProviderPort,
};

use crate::accounts::AccountLister;
use crate::registry::{HostingAccount, ProviderRegistry, match_account};
use crate::remote_matcher::RemoteMatcher;
use crate::support::{integration_error, js_len, js_trim};
use crate::trackers::{DefaultTrackerService, IssueTrackerConfig};

/// The resolved tracker of a repository.
#[derive(Clone)]
pub struct IssueTracker {
    /// The provider's factory id.
    pub provider_id: String,
    /// The hosted repository holding the issues.
    pub repo: HostedRepoId,
    /// The connection.
    pub provider: Arc<dyn HostingProviderPort>,
    /// `None`: anonymous access.
    pub account: Option<HostingAccount>,
}

impl fmt::Debug for IssueTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssueTracker")
            .field("provider_id", &self.provider_id)
            .field("repo", &self.repo)
            .field("account", &self.account.as_ref().map(|a| &a.id))
            .finish_non_exhaustive()
    }
}

/// Input of [`IssueService::list`]. `@me` in `assignee`/`author` means the account.
pub type IssueListQuery = HostedIssueQuery;

/// Input of [`IssueService::create`]; absent lists are empty.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssueCreateRequest {
    /// The title (trimmed).
    pub title: String,
    /// The description (default empty).
    pub body: Option<String>,
    /// Labels.
    pub labels: Option<Vec<String>>,
    /// Assignee logins.
    pub assignees: Option<Vec<String>>,
}

/// Dependencies of [`IssueService`].
#[derive(Clone)]
pub struct IssueServiceDeps {
    /// Connections for a tracker on another repository.
    pub registry: ProviderRegistry,
    /// The primary remote (the default tracker).
    pub matcher: Arc<RemoteMatcher>,
    /// The connected accounts.
    pub accounts: Arc<dyn AccountLister>,
    /// The tracker settings.
    pub trackers: Arc<DefaultTrackerService>,
}

impl fmt::Debug for IssueServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssueServiceDeps").finish_non_exhaustive()
    }
}

const MAX_TITLE_LENGTH: usize = 1024;

/// Issue and pull request numbers are positive safe integers (at most `2^53 - 1`).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

fn invalid_title() -> AppError {
    integration_error(
        ErrorCode::InvalidArgument,
        "integration.issue.invalidTitle",
        "Enter a title.",
    )
}

fn title_ok(title: &str) -> bool {
    let t = js_trim(title);
    !t.is_empty() && js_len(t) <= MAX_TITLE_LENGTH
}

/// Issues of a repository's tracker.
#[derive(Debug, Clone)]
pub struct IssueService {
    deps: IssueServiceDeps,
}

impl IssueService {
    /// The service over `deps`.
    pub fn new(deps: IssueServiceDeps) -> Self {
        Self { deps }
    }

    /// The tracker of `session` (F-125), or `None` when it is set to `none`.
    ///
    /// # Errors
    ///
    /// `NotFound` (`reason: noHostedRemote | unknownProvider`), and the store's errors.
    pub async fn tracker(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<Option<IssueTracker>> {
        let t = self.deps.trackers.get(session.id.as_str(), o).await?;
        match t.config {
            IssueTrackerConfig::None => Ok(None),
            IssueTrackerConfig::Remote { remote } => {
                let p = self
                    .deps
                    .matcher
                    .primary(session, remote.as_deref(), o)
                    .await?;
                Ok(Some(IssueTracker {
                    provider_id: p.provider_id,
                    repo: p.repo,
                    provider: p.provider,
                    account: p.account,
                }))
            }
            IssueTrackerConfig::Repository {
                provider_id,
                host,
                owner,
                name,
            } => {
                let accounts = self.deps.accounts.list(o).await?;
                let account = match_account(&accounts, &host, &owner, Some(&provider_id)).cloned();
                let provider = match &account {
                    None => self.deps.registry.anonymous(&provider_id, &host, None),
                    Some(a) => self.deps.registry.for_account(a),
                };
                let Some(provider) = provider else {
                    return Err(integration_error(
                        ErrorCode::NotFound,
                        "integration.provider.unknown",
                        "Unknown hosting provider {id}.",
                    )
                    .with_detail("id", provider_id.as_str())
                    .with_detail("reason", "unknownProvider"));
                };
                Ok(Some(IssueTracker {
                    provider_id,
                    repo: HostedRepoId { host, owner, name },
                    provider,
                    account,
                }))
            }
        }
    }

    /// Lists issues (F-123); `@me` filters by the connected account.
    ///
    /// # Errors
    ///
    /// `AuthFailed` (`reason: anonymous`) for `@me` without an account,
    /// `PreconditionFailed` (`reason: noTracker`), and the tracker's and provider's errors.
    pub async fn list(
        &self,
        session: &RepositorySession,
        query: &IssueListQuery,
        o: &CallOptions,
    ) -> Result<HostedPage<HostedIssue>> {
        let t = self.required(session, o).await?;
        let me = t.account.as_ref().map(|a| a.login.as_str());
        let q = resolve_me(query, me)?;
        t.provider.issues().list(&t.repo, &q, o).await
    }

    /// One issue.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad number, `PreconditionFailed` (`reason: noTracker`), and
    /// the provider's errors.
    pub async fn get(
        &self,
        session: &RepositorySession,
        number: u64,
        o: &CallOptions,
    ) -> Result<HostedIssue> {
        check_number(number)?;
        let t = self.required(session, o).await?;
        t.provider.issues().get(&t.repo, number, o).await
    }

    /// Creates an issue.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an empty or overlong title, `PreconditionFailed`, and the
    /// provider's errors.
    pub async fn create(
        &self,
        session: &RepositorySession,
        req: &IssueCreateRequest,
        o: &CallOptions,
    ) -> Result<HostedIssue> {
        if !title_ok(&req.title) {
            return Err(invalid_title());
        }
        let t = self.required(session, o).await?;
        let spec = HostedIssueSpec {
            title: js_trim(&req.title).to_owned(),
            body: req.body.clone().unwrap_or_default(),
            labels: req.labels.clone().unwrap_or_default(),
            assignees: req.assignees.clone().unwrap_or_default(),
        };
        t.provider.issues().create(&t.repo, &spec, o).await
    }

    /// Edits an issue (title, body, state, labels, assignees).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad number or title, `PreconditionFailed`, and the provider's
    /// errors.
    pub async fn update(
        &self,
        session: &RepositorySession,
        number: u64,
        patch: &HostedIssuePatch,
        o: &CallOptions,
    ) -> Result<HostedIssue> {
        check_number(number)?;
        if patch.title.as_deref().is_some_and(|t| !title_ok(t)) {
            return Err(invalid_title());
        }
        let t = self.required(session, o).await?;
        t.provider.issues().update(&t.repo, number, patch, o).await
    }

    async fn required(&self, session: &RepositorySession, o: &CallOptions) -> Result<IssueTracker> {
        self.tracker(session, o).await?.ok_or_else(|| {
            integration_error(
                ErrorCode::PreconditionFailed,
                "integration.tracker.none",
                "This repository has no issue tracker.",
            )
            .with_detail("reason", "noTracker")
        })
    }
}

/// A query with personal filters (`assignee`, `author`) that may say `@me`.
pub(crate) trait PersonalQuery: Clone {
    /// The `assignee` and `author` filters.
    fn people(&mut self) -> (&mut Option<String>, &mut Option<String>);
}

impl PersonalQuery for HostedIssueQuery {
    fn people(&mut self) -> (&mut Option<String>, &mut Option<String>) {
        (&mut self.assignee, &mut self.author)
    }
}

impl PersonalQuery for HostedPrQuery {
    fn people(&mut self) -> (&mut Option<String>, &mut Option<String>) {
        (&mut self.assignee, &mut self.author)
    }
}

pub(crate) fn anonymous_filter() -> AppError {
    integration_error(
        ErrorCode::AuthFailed,
        "integration.account.required",
        "Connect an account to filter by your own items.",
    )
    .with_detail("reason", "anonymous")
}

/// Replaces `@me` by `login`.
///
/// # Errors
///
/// `AuthFailed` (`reason: anonymous`) when `@me` is used without a login.
pub(crate) fn resolve_me<Q: PersonalQuery>(query: &Q, login: Option<&str>) -> Result<Q> {
    let mut q = query.clone();
    let (assignee, author) = q.people();
    let uses = assignee.as_deref() == Some("@me") || author.as_deref() == Some("@me");
    if !uses {
        return Ok(q);
    }
    let Some(login) = login else {
        return Err(anonymous_filter());
    };
    for field in [assignee, author] {
        if field.as_deref() == Some("@me") {
            *field = Some(login.to_owned());
        }
    }
    Ok(q)
}

/// Issue and pull request numbers are positive safe integers.
///
/// # Errors
///
/// `InvalidArgument` for 0 or a number above `2^53 - 1`.
pub(crate) fn check_number(n: u64) -> Result<u64> {
    if n == 0 || n > MAX_SAFE_INTEGER {
        return Err(integration_error(
            ErrorCode::InvalidArgument,
            "integration.number.invalid",
            "Invalid number {n}.",
        )
        .with_detail("n", n));
    }
    Ok(n)
}

#[cfg(test)]
#[path = "issues_tests.rs"]
mod tests;
