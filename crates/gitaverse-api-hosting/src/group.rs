//! The hosting method group (port of `methods.ts`): providers, accounts, OAuth sign-in,
//! repositories, forks and SSH keys of an account, and for an open repository its hosted
//! remotes, pull requests (list, create, merge, review, diff, checkout), CI status,
//! decorations, the issue tracker setting and issues (including branch-from-issue). Events:
//! `oauth.started/completed/failed`, `account.connected/updated/disconnected` and
//! `circuit.opened/halfOpened/closed`.
//!
//! Handlers only resolve the repository session or the account, convert wire values to service
//! requests and map the results to DTOs. Everything that changes the repository (PR checkout,
//! branch from issue) runs through the services, i.e. the command pipeline; the operation id of
//! such a request is its correlation id, so `commands.cancel` can name it. Calls to the hosting
//! service are not journaled: they change the server, not the repository.
//!
//! Tokens: the wire carries a token only in `hosting.account.connect`; the handler wraps it in
//! a `Secret` (which registers it for redaction) before it reaches the service. No result or
//! event has a field that could hold one.
//!
//! OAuth flows outlive the request that starts them: the handler hands the flow to the group's
//! [`FlowDriver`], a group task the server runs on the host's spawner (groups never spawn,
//! rust-coding-standards.md §14.2). The flow's outcome is the service's `oauth.completed` or
//! `oauth.failed` event.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use gitaverse_api::{
    EventScope, EventSink, Issue, IssueCode, Method, MethodGroup, RequestContext, invalid_params,
};
use gitaverse_application::{
    AccountAuth, AccountEvent, AccountPatch, BranchFromIssueRequest, BranchNameOptions,
    CircuitEvent, ConnectAccountRequest, HostingAccount, IssueCreateRequest, IssueTrackerConfig,
    OAuthEvent, OAuthFlowKind, OAuthStartRequest, ProviderRegistryEvent,
    PullRequestCheckoutOptions, PullRequestCreateRequest, PullRequestListQuery, RepositorySession,
    RunOptions, TrackerScope,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, Message, Release,
    Result, Secret,
};
use gitaverse_ports::{
    HostedForkSpec, HostedIssuePatch, HostedIssueQuery, HostedMergeSpec, HostedPageQuery,
    HostedPrQuery, HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReviewComment,
    HostedReviewSpec, HostingProviderPort,
};

use crate::dto;
use crate::events::{
    AccountConnected, AccountDisconnected, AccountUpdated, CircuitClosed, CircuitHalfOpened,
    CircuitOpened, OauthCompleted, OauthFailed, OauthStarted,
};
use crate::methods::{
    HostingAccountConnect, HostingAccountDisconnect, HostingAccountList, HostingAccountSetDefault,
    HostingAccountUpdate, HostingAccountUser, HostingCiStatus, HostingDecorationsGet,
    HostingDecorationsRefresh, HostingForkCreate, HostingForkList, HostingIssueBranchName,
    HostingIssueCreate, HostingIssueCreateBranch, HostingIssueGet, HostingIssueList,
    HostingIssueUpdate, HostingOauthActive, HostingOauthCancel, HostingOauthStart,
    HostingProviderList, HostingPullCheckout, HostingPullCreate, HostingPullDiff,
    HostingPullForBranch, HostingPullGet, HostingPullList, HostingPullMerge, HostingPullReview,
    HostingPullTemplates, HostingRemoteList, HostingRepoCreate, HostingRepoGet, HostingRepoList,
    HostingSshKeyUpload, HostingTrackerClear, HostingTrackerGet, HostingTrackerSet,
};
use crate::schemas::{
    AccountConnectedPayload, AccountDisconnectedPayload, AccountResult, AccountUpdatedPayload,
    CircuitClosedPayload, CircuitHalfOpenedPayload, CircuitOpenedPayload, HostedPageDto,
    HostingAccountListResult, HostingAccountUserResult, HostingCiStatusResult,
    HostingIssueBranchNameResult, HostingIssueCreateBranchResult, HostingOauthActiveResult,
    HostingOauthCancelResult, HostingOauthStartResult, HostingProviderListResult,
    HostingPullCheckoutResult, HostingPullForBranchResult, HostingPullMergeResult,
    HostingPullReviewResult, HostingPullTemplatesResult, HostingRemoteListResult,
    HostingSshKeyUploadResult, HostingTrackerGetResult, IssueResult, OAuthFlowParam,
    OauthCompletedPayload, OauthFailedPayload, OauthStartedPayload, PrTemplateDto,
    PullRequestResult, RepoResult, TrackerConfigDto,
};
use crate::services::{HostingApiServices, HostingSessions};

/// Names of the group's methods, in TS order (TS `hostingMethodNames`).
pub const HOSTING_METHOD_NAMES: &[&str] = &[
    "hosting.provider.list",
    "hosting.account.list",
    "hosting.account.connect",
    "hosting.account.update",
    "hosting.account.setDefault",
    "hosting.account.disconnect",
    "hosting.account.user",
    "hosting.oauth.start",
    "hosting.oauth.cancel",
    "hosting.oauth.active",
    "hosting.repo.list",
    "hosting.repo.get",
    "hosting.repo.create",
    "hosting.fork.list",
    "hosting.fork.create",
    "hosting.sshKey.upload",
    "hosting.remote.list",
    "hosting.pull.list",
    "hosting.pull.get",
    "hosting.pull.forBranch",
    "hosting.pull.templates",
    "hosting.pull.create",
    "hosting.pull.merge",
    "hosting.pull.review",
    "hosting.pull.diff",
    "hosting.pull.checkout",
    "hosting.ci.status",
    "hosting.decorations.refresh",
    "hosting.decorations.get",
    "hosting.tracker.get",
    "hosting.tracker.set",
    "hosting.tracker.clear",
    "hosting.issue.list",
    "hosting.issue.get",
    "hosting.issue.create",
    "hosting.issue.update",
    "hosting.issue.branchName",
    "hosting.issue.createBranch",
];

/// Names of the group's events, in TS order (TS `hostingEventNames`).
pub const HOSTING_EVENT_NAMES: &[&str] = &[
    "oauth.started",
    "oauth.completed",
    "oauth.failed",
    "account.connected",
    "account.updated",
    "account.disconnected",
    "circuit.opened",
    "circuit.halfOpened",
    "circuit.closed",
];

/// Collaborators of [`hosting_methods`] (TS `HostingDeps`).
#[derive(Clone)]
pub struct HostingDeps {
    /// The host's integration services ([`HostingApiServices::from_integration`]).
    pub services: HostingApiServices,
    /// Where repository ids resolve to sessions (the host's `RepositoryRegistry`).
    pub sessions: Arc<dyn HostingSessions>,
}

impl std::fmt::Debug for HostingDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostingDeps").finish_non_exhaustive()
    }
}

// --- errors -----------------------------------------------------------------------------------

/// `NotFound` for a repository id that is not open (the key the other groups use).
fn repo_not_open(repo_id: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("error.api.repoNotOpen", "Repository {repoId} is not open.")
            .with_param("repoId", repo_id.to_owned()),
    )
}

/// `NotFound` for an account whose provider is no longer registered.
fn provider_unavailable(provider_id: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new(
            "error.hosting.providerUnavailable",
            "Hosting provider {id} is not available.",
        )
        .with_param("id", provider_id.to_owned()),
    )
}

/// `PreconditionFailed` (`reason: noTracker`) when the repository has no issue tracker.
fn no_tracker() -> AppError {
    AppError::new(
        ErrorCode::PreconditionFailed,
        Message::new(
            "error.hosting.noTracker",
            "This repository has no issue tracker.",
        ),
    )
    .with_detail("reason", "noTracker")
}

// --- OAuth flows ------------------------------------------------------------------------------

#[derive(Default)]
struct DriverState {
    pending: Vec<BoxFuture<'static, ()>>,
    waker: Option<Waker>,
    closed: bool,
}

/// Drives the OAuth flows the group started until they settle: a group task on the host's
/// spawner (TS: the flow's promise runs on its own). Dropping an unfinished flow abandons it
/// (its listener closes, no event is emitted), which happens when the server stops.
#[derive(Default)]
struct FlowDriver {
    state: Mutex<DriverState>,
}

impl FlowDriver {
    fn state(&self) -> MutexGuard<'_, DriverState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands a flow to the driver (dropped at once when the driver has stopped).
    fn push(&self, flow: BoxFuture<'static, ()>) {
        let waker = {
            let mut s = self.state();
            if s.closed {
                return;
            }
            s.pending.push(flow);
            s.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    /// Runs the flows until `cancel` (server shutdown).
    async fn run(&self, cancel: CancellationToken) {
        let mut running: Vec<BoxFuture<'static, ()>> = Vec::new();
        let drive = std::future::poll_fn(|cx: &mut Context<'_>| {
            {
                let mut s = self.state();
                running.append(&mut s.pending);
                s.waker = Some(cx.waker().clone());
            }
            running.retain_mut(|flow| flow.as_mut().poll(cx).is_pending());
            Poll::<()>::Pending
        });
        futures_lite::future::or(drive, async {
            cancel.cancelled().await;
        })
        .await;
        let abandoned = {
            let mut s = self.state();
            s.closed = true;
            s.waker = None;
            std::mem::take(&mut s.pending)
        };
        drop(abandoned);
        drop(running);
    }
}

// --- the shared state of the handlers ---------------------------------------------------------

struct State {
    services: HostingApiServices,
    sessions: Arc<dyn HostingSessions>,
    flows: Arc<FlowDriver>,
}

/// An account and its connection.
struct Connection {
    account: HostingAccount,
    provider: Arc<dyn HostingProviderPort>,
}

impl Connection {
    /// The hosted repository `owner/name` on the account's host.
    fn repo(&self, owner: &str, name: &str) -> HostedRepoId {
        HostedRepoId {
            host: self.account.host.clone(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        }
    }
}

/// The issue tracker of a session with its provider and the account's login.
struct TrackerOf {
    provider_id: String,
    repo: HostedRepoId,
    login: Option<String>,
}

impl State {
    /// The open session of `repo_id` (same error code and message key as the read, local and
    /// remote groups).
    fn session_of(&self, repo_id: &str) -> Result<Arc<RepositorySession>> {
        let id = RepoId::parse(repo_id)?;
        self.sessions.get(&id).ok_or_else(|| repo_not_open(repo_id))
    }

    /// The account and its connection.
    async fn connection_of(&self, account_id: &str, o: &CallOptions) -> Result<Connection> {
        let account = self.services.accounts.get(account_id, o).await?;
        let provider = self
            .services
            .registry
            .for_account(&account)
            .ok_or_else(|| provider_unavailable(&account.provider_id))?;
        Ok(Connection { account, provider })
    }

    /// The issue tracker of `session` (`PreconditionFailed` when it has none).
    async fn tracker_of(&self, session: &RepositorySession, o: &CallOptions) -> Result<TrackerOf> {
        let t = self
            .services
            .issues
            .tracker(session, o)
            .await?
            .ok_or_else(no_tracker)?;
        Ok(TrackerOf {
            provider_id: t.provider_id,
            repo: t.repo,
            login: t.account.map(|a| a.login),
        })
    }
}

/// The run options of a journaled request: the call options with the correlation id as
/// operation id.
fn run_options(ctx: &RequestContext) -> RunOptions {
    RunOptions {
        op_id: Some(ctx.correlation_id().to_owned()),
        call: ctx.options().clone(),
    }
}

fn page_query(cursor: Option<String>, per_page: Option<u32>) -> HostedPageQuery {
    HostedPageQuery { cursor, per_page }
}

fn tracker_config(c: TrackerConfigDto) -> IssueTrackerConfig {
    match c {
        TrackerConfigDto::Remote { remote } => IssueTrackerConfig::Remote { remote },
        TrackerConfigDto::Repository {
            provider_id,
            host,
            owner,
            name,
        } => IssueTrackerConfig::Repository {
            provider_id,
            host,
            owner,
            name,
        },
        TrackerConfigDto::None {} => IssueTrackerConfig::None,
    }
}

fn naming(
    template: Option<String>,
    max_length: Option<u32>,
    lowercase: Option<bool>,
    separator: Option<gitaverse_application::BranchSeparator>,
) -> BranchNameOptions {
    BranchNameOptions {
        template,
        max_length: max_length.map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
        lowercase,
        separator,
    }
}

/// Registers the handler of `$m` with the shared state `$s` and the request context.
macro_rules! method {
    ($builder:ident, $state:ident, $m:ty, |$s:ident, $ctx:ident, $p:pat_param| $body:block) => {
        $builder = {
            let shared = Arc::clone(&$state);
            $builder.method::<$m, _, _>(move |$ctx: RequestContext, $p| {
                let $s = Arc::clone(&shared);
                async move { $body }
            })
        };
    };
}

/// Builds the method group over the integration services (TS `hostingMethods`).
pub fn hosting_methods(deps: HostingDeps) -> MethodGroup {
    let state = Arc::new(State {
        services: deps.services,
        sessions: deps.sessions,
        flows: Arc::new(FlowDriver::default()),
    });
    let mut b = MethodGroup::builder("hosting");

    // --- providers and accounts -------------------------------------------------------------
    method!(b, state, HostingProviderList, |s, _ctx, _p| {
        let providers = s
            .services
            .registry
            .factories()
            .iter()
            .map(|f| {
                let oauth = f
                    .default_hosts()
                    .first()
                    .is_some_and(|h| f.oauth(h, None).is_some());
                dto::provider(f.id(), f.display_name(), f.default_hosts(), oauth)
            })
            .collect();
        Ok(HostingProviderListResult { providers })
    });
    method!(b, state, HostingAccountList, |s, ctx, _p| {
        let accounts = s.services.accounts.list(ctx.options()).await?;
        Ok(HostingAccountListResult {
            accounts: accounts.iter().map(dto::account).collect(),
        })
    });
    method!(b, state, HostingAccountConnect, |s, ctx, p| {
        // The wire carries the token as text; from here on it is a `Secret`, registered for
        // redaction before any provider call, so no error or log can echo it.
        let req = ConnectAccountRequest {
            provider_id: p.provider_id,
            host: p.host,
            base_url: p.base_url,
            token: Secret::new(p.token),
            auth: Some(AccountAuth::Pat),
            refresh_token: None,
            expires_at: None,
            scopes: p.scopes,
            owners: p.owners,
            make_default: p.make_default,
        };
        let account = s.services.accounts.connect(&req, ctx.options()).await?;
        Ok(AccountResult {
            account: dto::account(&account),
        })
    });
    method!(b, state, HostingAccountUpdate, |s, ctx, p| {
        let patch = AccountPatch {
            owners: p.owners,
            display_name: p.display_name,
        };
        let account = s
            .services
            .accounts
            .update(&p.account_id, &patch, ctx.options())
            .await?;
        Ok(AccountResult {
            account: dto::account(&account),
        })
    });
    method!(b, state, HostingAccountSetDefault, |s, ctx, p| {
        let account = s
            .services
            .accounts
            .set_default(&p.account_id, ctx.options())
            .await?;
        Ok(AccountResult {
            account: dto::account(&account),
        })
    });
    method!(b, state, HostingAccountDisconnect, |s, ctx, p| {
        s.services
            .accounts
            .disconnect(&p.account_id, ctx.options())
            .await
    });
    method!(b, state, HostingAccountUser, |s, ctx, p| {
        let c = s.connection_of(&p.account_id, ctx.options()).await?;
        let user = c.provider.current_user(ctx.options()).await?;
        Ok(HostingAccountUserResult {
            user: dto::user(&user),
        })
    });

    // --- OAuth -------------------------------------------------------------------------------
    method!(b, state, HostingOauthStart, |s, ctx, p| {
        let req = OAuthStartRequest {
            provider_id: p.provider_id,
            host: p.host,
            base_url: p.base_url,
            flow: match p.flow {
                None | Some(OAuthFlowParam::Auto) => None,
                Some(OAuthFlowParam::Pkce) => Some(OAuthFlowKind::Pkce),
                Some(OAuthFlowParam::Device) => Some(OAuthFlowKind::Device),
            },
            owners: p.owners,
            make_default: p.make_default,
        };
        let flow = s.services.oauth.start(&req, ctx.options()).await?;
        let info = dto::flow_info(flow.info());
        // The flow outlives this request; its outcome is the `oauth.completed` /
        // `oauth.failed` event, correlated by `flowId`.
        let run = flow.result();
        s.flows.push(Box::pin(async move {
            drop(run.await);
        }));
        Ok(HostingOauthStartResult { flow: info })
    });
    method!(b, state, HostingOauthCancel, |s, _ctx, p| {
        Ok(HostingOauthCancelResult {
            cancelled: s.services.oauth.cancel(&p.flow_id),
        })
    });
    method!(b, state, HostingOauthActive, |s, _ctx, _p| {
        Ok(HostingOauthActiveResult {
            flows: s
                .services
                .oauth
                .active()
                .iter()
                .map(dto::flow_info)
                .collect(),
        })
    });

    // --- repositories of an account ----------------------------------------------------------
    method!(b, state, HostingRepoList, |s, ctx, p| {
        let c = s.connection_of(&p.account_id, ctx.options()).await?;
        let q = HostedRepoQuery {
            page: page_query(p.cursor, p.per_page),
            affiliation: p.affiliation,
            owner: p.owner,
            search: p.search,
        };
        let page = c.provider.repos(&q, ctx.options()).await?;
        Ok(HostedPageDto {
            items: page.items.iter().map(dto::repo).collect(),
            next_cursor: page.next_cursor,
        })
    });
    method!(b, state, HostingRepoGet, |s, ctx, p| {
        let c = s.connection_of(&p.account_id, ctx.options()).await?;
        let repo = c
            .provider
            .repo(&c.repo(&p.owner, &p.name), ctx.options())
            .await?;
        Ok(RepoResult {
            repo: dto::repo(&repo),
        })
    });
    method!(b, state, HostingRepoCreate, |s, ctx, p| {
        let c = s.connection_of(&p.account_id, ctx.options()).await?;
        let spec = HostedRepoSpec {
            name: p.name,
            owner: p.owner,
            description: p.description,
            private: p.private,
            initialize: p.initialize.unwrap_or(false),
        };
        let repo = c.provider.create_repo(&spec, ctx.options()).await?;
        Ok(RepoResult {
            repo: dto::repo(&repo),
        })
    });
    method!(b, state, HostingForkList, |s, ctx, p| {
        let c = s.connection_of(&p.account_id, ctx.options()).await?;
        let page = c
            .provider
            .forks()
            .list(
                &c.repo(&p.owner, &p.name),
                &page_query(p.cursor, p.per_page),
                ctx.options(),
            )
            .await?;
        Ok(HostedPageDto {
            items: page.items.iter().map(dto::repo).collect(),
            next_cursor: page.next_cursor,
        })
    });
    method!(b, state, HostingForkCreate, |s, ctx, p| {
        let c = s.connection_of(&p.account_id, ctx.options()).await?;
        let spec = HostedForkSpec {
            owner: p.fork_owner,
            name: p.fork_name,
        };
        let repo = c
            .provider
            .forks()
            .create(&c.repo(&p.owner, &p.name), &spec, ctx.options())
            .await?;
        Ok(RepoResult {
            repo: dto::repo(&repo),
        })
    });
    method!(b, state, HostingSshKeyUpload, |s, ctx, p| {
        let c = s.connection_of(&p.account_id, ctx.options()).await?;
        let key = c
            .provider
            .upload_ssh_key(&p.title, &p.public_key, ctx.options())
            .await?;
        Ok(HostingSshKeyUploadResult {
            id: key.id,
            title: key.title,
        })
    });

    // --- hosted remotes ----------------------------------------------------------------------
    method!(b, state, HostingRemoteList, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let remotes = s
            .services
            .matcher
            .match_all(&session, ctx.options())
            .await?;
        Ok(HostingRemoteListResult {
            remotes: remotes.iter().map(dto::hosted_remote).collect(),
        })
    });

    // --- pull requests -----------------------------------------------------------------------
    method!(b, state, HostingPullList, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let query = PullRequestListQuery {
            query: HostedPrQuery {
                page: page_query(p.cursor, p.per_page),
                state: p.state,
                author: p.author,
                assignee: p.assignee,
                reviewer: p.reviewer,
                head: p.head,
                base: p.base,
                search: p.search,
            },
            filter: p.filter,
            remote: p.remote,
        };
        let page = s
            .services
            .pull_requests
            .list(&session, &query, ctx.options())
            .await?;
        Ok(HostedPageDto {
            items: page.items.iter().map(dto::pull_request).collect(),
            next_cursor: page.next_cursor,
        })
    });
    method!(b, state, HostingPullGet, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let pr = s
            .services
            .pull_requests
            .get(&session, p.number, p.remote.as_deref(), ctx.options())
            .await?;
        Ok(PullRequestResult {
            pull_request: dto::pull_request(&pr),
        })
    });
    method!(b, state, HostingPullForBranch, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let pr = s
            .services
            .pull_requests
            .for_branch(&session, &p.branch, ctx.options())
            .await?;
        Ok(HostingPullForBranchResult {
            pull_request: pr.as_ref().map(dto::pull_request),
        })
    });
    method!(b, state, HostingPullTemplates, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let templates = s
            .services
            .pull_requests
            .templates(&session, ctx.options())
            .await?;
        Ok(HostingPullTemplatesResult {
            templates: templates
                .into_iter()
                .map(|t| PrTemplateDto {
                    name: t.name,
                    body: t.body,
                })
                .collect(),
        })
    });
    method!(b, state, HostingPullCreate, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let req = PullRequestCreateRequest {
            title: p.title,
            body: p.body,
            template: p.template,
            branch: p.branch,
            head_remote: p.head_remote,
            base: p.base,
            draft: p.draft,
            reviewers: p.reviewers,
            assignees: p.assignees,
            labels: p.labels,
            remote: p.remote,
        };
        let pr = s
            .services
            .pull_requests
            .create(&session, &req, ctx.options())
            .await?;
        Ok(PullRequestResult {
            pull_request: dto::pull_request(&pr),
        })
    });
    method!(b, state, HostingPullMerge, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let spec = HostedMergeSpec {
            method: p.method,
            expected_head_sha: p.expected_head_sha.map(|sha| sha.to_ascii_lowercase()),
            title: p.title,
            message: p.message,
            delete_branch: p.delete_branch,
        };
        let r = s
            .services
            .pull_requests
            .merge(&session, p.number, &spec, ctx.options())
            .await?;
        Ok(HostingPullMergeResult {
            merged: r.merged,
            sha: r.sha,
        })
    });
    method!(b, state, HostingPullReview, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let mut comments = Vec::with_capacity(p.comments.len());
        for (i, c) in p.comments.into_iter().enumerate() {
            // The provider port counts lines in `u32`; a larger (still safe) line cannot exist.
            let Ok(line) = u32::try_from(c.line) else {
                return Err(invalid_params(
                    HostingPullReview::NAME,
                    &[Issue {
                        path: format!("comments[{i}].line"),
                        code: IssueCode::TooBig,
                        message: format!("Number must be less than or equal to {}", u32::MAX),
                    }],
                ));
            };
            comments.push(HostedReviewComment {
                path: c.path,
                line,
                side: c.side,
                body: c.body,
                suggestion: c.suggestion,
            });
        }
        let spec = HostedReviewSpec {
            event: p.event,
            body: p.body,
            comments,
        };
        let r = s
            .services
            .pull_requests
            .review(&session, p.number, &spec, ctx.options())
            .await?;
        Ok(HostingPullReviewResult {
            id: r.id,
            state: r.state,
            web_url: r.web_url,
        })
    });
    method!(b, state, HostingPullDiff, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let text = s
            .services
            .pull_requests
            .diff(&session, p.number, ctx.options())
            .await?;
        Ok(dto::diff(&text))
    });
    method!(b, state, HostingPullCheckout, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let opts = PullRequestCheckoutOptions {
            mode: p.mode,
            worktree_path: p.worktree_path,
            branch_name: p.branch_name,
            policy: p.policy,
            remote: p.remote,
        };
        let r = s
            .services
            .pull_requests
            .checkout(&session, p.number, &opts, &run_options(&ctx))
            .await?;
        Ok(HostingPullCheckoutResult {
            op_id: ctx.correlation_id().to_owned(),
            journal_entry_ids: r.journal_entry_ids.clone(),
            checkout: dto::checkout(&r),
        })
    });

    // --- CI and decorations ------------------------------------------------------------------
    method!(b, state, HostingCiStatus, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let host = s
            .services
            .matcher
            .primary(&session, p.remote.as_deref(), ctx.options())
            .await?;
        let status = host
            .provider
            .ci_status(&host.repo, &p.ref_name, ctx.options())
            .await?;
        Ok(HostingCiStatusResult {
            status: dto::ci_status(&status),
        })
    });
    method!(b, state, HostingDecorationsRefresh, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        // Errors keep the previous snapshot (the service logs them): the answer is the snapshot.
        s.services
            .decorations
            .refresh(&session, ctx.options())
            .await;
        Ok(dto::decorations(
            &s.services.decorations.snapshot(&session.id),
        ))
    });
    method!(b, state, HostingDecorationsGet, |s, _ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        Ok(dto::decorations(
            &s.services.decorations.snapshot(&session.id),
        ))
    });

    // --- tracker and issues ------------------------------------------------------------------
    method!(b, state, HostingTrackerGet, |s, ctx, p| {
        let t = s.services.trackers.get(&p.repo_id, ctx.options()).await?;
        Ok(HostingTrackerGetResult {
            config: dto::tracker_config(&t.config),
            source: t.source,
        })
    });
    method!(b, state, HostingTrackerSet, |s, ctx, p| {
        let scope = p.repo_id.map_or(TrackerScope::All, TrackerScope::Repo);
        s.services
            .trackers
            .set(&scope, &tracker_config(p.config), ctx.options())
            .await
    });
    method!(b, state, HostingTrackerClear, |s, ctx, p| {
        s.services.trackers.clear(&p.repo_id, ctx.options()).await
    });
    method!(b, state, HostingIssueList, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let query = HostedIssueQuery {
            page: page_query(p.cursor, p.per_page),
            state: p.state,
            assignee: p.assignee,
            author: p.author,
            labels: p.labels.unwrap_or_default(),
            search: p.search,
        };
        let page = s
            .services
            .issues
            .list(&session, &query, ctx.options())
            .await?;
        Ok(HostedPageDto {
            items: page.items.iter().map(dto::issue).collect(),
            next_cursor: page.next_cursor,
        })
    });
    method!(b, state, HostingIssueGet, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let issue = s
            .services
            .issues
            .get(&session, p.number, ctx.options())
            .await?;
        Ok(IssueResult {
            issue: dto::issue(&issue),
        })
    });
    method!(b, state, HostingIssueCreate, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let req = IssueCreateRequest {
            title: p.title,
            body: p.body,
            labels: p.labels,
            assignees: p.assignees,
        };
        let issue = s
            .services
            .issues
            .create(&session, &req, ctx.options())
            .await?;
        Ok(IssueResult {
            issue: dto::issue(&issue),
        })
    });
    method!(b, state, HostingIssueUpdate, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let patch = HostedIssuePatch {
            title: p.title,
            body: p.body,
            state: p.state,
            labels: p.labels,
            assignees: p.assignees,
        };
        let issue = s
            .services
            .issues
            .update(&session, p.number, &patch, ctx.options())
            .await?;
        Ok(IssueResult {
            issue: dto::issue(&issue),
        })
    });
    method!(b, state, HostingIssueBranchName, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let issue = s
            .services
            .issues
            .get(&session, p.number, ctx.options())
            .await?;
        let t = s.tracker_of(&session, ctx.options()).await?;
        let mut req = BranchFromIssueRequest::new(issue, t.repo, t.provider_id);
        req.login = t.login;
        req.naming = naming(p.template, p.max_length, p.lowercase, p.separator);
        let name = s.services.branch_from_issue.name(&req)?;
        Ok(HostingIssueBranchNameResult { name })
    });
    method!(b, state, HostingIssueCreateBranch, |s, ctx, p| {
        let session = s.session_of(&p.repo_id)?;
        let issue = s
            .services
            .issues
            .get(&session, p.number, ctx.options())
            .await?;
        let t = s.tracker_of(&session, ctx.options()).await?;
        let mut req = BranchFromIssueRequest::new(issue.clone(), t.repo, t.provider_id);
        req.login = t.login;
        req.name = p.name;
        req.start_point = p.start_point;
        req.checkout = p.checkout;
        req.naming = naming(p.template, p.max_length, p.lowercase, p.separator);
        let r = s
            .services
            .branch_from_issue
            .create(&session, &req, &run_options(&ctx))
            .await?;
        let created = dto::branch_created(&r);
        Ok(HostingIssueCreateBranchResult {
            op_id: created.op_id,
            journal_entry_id: created.journal_entry_id,
            branch: r.branch,
            linked: r.linked,
            issue: dto::issue(&issue),
        })
    });

    // --- events and the flow driver ----------------------------------------------------------
    let b = b
        .event::<OauthStarted>()
        .event::<OauthCompleted>()
        .event::<OauthFailed>()
        .event::<AccountConnected>()
        .event::<AccountUpdated>()
        .event::<AccountDisconnected>()
        .event::<CircuitOpened>()
        .event::<CircuitHalfOpened>()
        .event::<CircuitClosed>();
    let services = state.services.clone();
    let flows = Arc::clone(&state.flows);
    b.on_start(move |sink| {
        bridge_events(
            services.accounts.events(),
            services.oauth.events(),
            services.registry.events(),
            &sink,
        )
    })
    .task(move |cancel| async move { flows.run(cancel).await })
    .build()
}

/// Forwards the account, OAuth and circuit-breaker events to `sink`, to every connection (they
/// concern the user's accounts, not one repository; TS `bridgeEvents`). Payloads are mapped
/// through the DTOs, so URLs are redacted. Dropping or releasing the guard stops forwarding.
pub fn bridge_events(
    accounts: &EventBus<AccountEvent>,
    oauth: &EventBus<OAuthEvent>,
    registry: &EventBus<ProviderRegistryEvent>,
    sink: &EventSink,
) -> Release {
    let a = sink.clone();
    let o = sink.clone();
    let r = sink.clone();
    let releases = vec![
        oauth.on(move |e| match e {
            OAuthEvent::Started { info } => o.emit::<OauthStarted>(
                OauthStartedPayload {
                    info: dto::flow_info(info),
                },
                EventScope::all(),
            ),
            OAuthEvent::Completed {
                flow_id,
                account_id,
            } => o.emit::<OauthCompleted>(
                OauthCompletedPayload {
                    flow_id: flow_id.clone(),
                    account_id: account_id.clone(),
                },
                EventScope::all(),
            ),
            OAuthEvent::Failed {
                flow_id,
                code,
                reason,
            } => o.emit::<OauthFailed>(
                OauthFailedPayload {
                    flow_id: flow_id.clone(),
                    code: code.to_string(),
                    reason: reason.clone(),
                },
                EventScope::all(),
            ),
        }),
        accounts.on(move |e| match e {
            AccountEvent::Connected { account } => a.emit::<AccountConnected>(
                AccountConnectedPayload {
                    account: dto::account(account),
                },
                EventScope::all(),
            ),
            AccountEvent::Updated { account } => a.emit::<AccountUpdated>(
                AccountUpdatedPayload {
                    account: dto::account(account),
                },
                EventScope::all(),
            ),
            AccountEvent::Disconnected {
                id,
                provider_id,
                host,
            } => a.emit::<AccountDisconnected>(
                AccountDisconnectedPayload {
                    id: id.clone(),
                    provider_id: provider_id.clone(),
                    host: host.clone(),
                },
                EventScope::all(),
            ),
        }),
        registry.on(move |e| match e {
            ProviderRegistryEvent::Circuit(CircuitEvent::Opened {
                name,
                retry_at,
                reason,
            }) => r.emit::<CircuitOpened>(
                CircuitOpenedPayload {
                    name: name.clone(),
                    retry_at: *retry_at,
                    reason: reason.clone(),
                },
                EventScope::all(),
            ),
            ProviderRegistryEvent::Circuit(CircuitEvent::HalfOpened { name }) => r
                .emit::<CircuitHalfOpened>(
                    CircuitHalfOpenedPayload { name: name.clone() },
                    EventScope::all(),
                ),
            ProviderRegistryEvent::Circuit(CircuitEvent::Closed { name }) => r
                .emit::<CircuitClosed>(
                    CircuitClosedPayload { name: name.clone() },
                    EventScope::all(),
                ),
            ProviderRegistryEvent::Registered { .. }
            | ProviderRegistryEvent::Unregistered { .. } => {}
        }),
    ];
    Release::new(move || drop(releases))
}

#[cfg(test)]
mod tests {
    use std::future::Future;

    use super::*;

    struct OnDrop(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn the_flow_driver_runs_pushed_flows_and_drops_them_when_it_stops() {
        let driver = Arc::new(FlowDriver::default());
        let cancel = CancellationToken::new();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let d = Arc::clone(&done);
        let (resolver, gate) = gitaverse_kernel::deferred::<()>();
        driver.push(Box::pin(async move {
            gate.await;
            d.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
        let run = {
            let driver = Arc::clone(&driver);
            let cancel = cancel.clone();
            async move { driver.run(cancel).await }
        };
        let mut run = Box::pin(run);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(run.as_mut().poll(&mut cx).is_pending());
        resolver.resolve(());
        assert!(run.as_mut().poll(&mut cx).is_pending());
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
        cancel.cancel();
        assert!(run.as_mut().poll(&mut cx).is_ready());
        // After the driver stopped, flows are dropped at once.
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let guard = OnDrop(Arc::clone(&dropped));
        driver.push(Box::pin(async move {
            let _g = guard;
        }));
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn errors_keep_the_ts_keys() {
        assert_eq!(repo_not_open("r-1").message().key, "error.api.repoNotOpen");
        assert_eq!(
            provider_unavailable("fake").message().key,
            "error.hosting.providerUnavailable"
        );
        let e = no_tracker();
        assert_eq!(e.code(), ErrorCode::PreconditionFailed);
        assert_eq!(
            e.details().get("reason").and_then(|v| v.as_str()),
            Some("noTracker")
        );
    }
}
