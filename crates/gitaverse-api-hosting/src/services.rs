//! The parts of the integration services the group uses (TS `HostingApiServices`, a `Pick` of
//! `IntegrationServices` so tests can supply small fakes). Each TS member is a trait object
//! here, implemented by the real service; [`HostingApiServices::from_integration`] wires all of
//! them over one `IntegrationServices`, and a test replaces one field with a fake.

use std::fmt;
use std::sync::Arc;

use gitaverse_application::{
    AccountEvent, AccountPatch, AccountService, BranchFromIssue, BranchFromIssueRequest,
    BranchFromIssueResult, ConnectAccountRequest, DefaultTrackerService, HostedRemote,
    HostingAccount, IntegrationServices, IssueCreateRequest, IssueListQuery, IssueService,
    IssueTracker, IssueTrackerConfig, OAuthEvent, OAuthFlow, OAuthFlowInfo, OAuthService,
    OAuthStartRequest, PrDecorationSnapshot, ProviderRegistry, ProviderRegistryEvent,
    PullRequestCheckoutOptions, PullRequestCheckoutResult, PullRequestCreateRequest,
    PullRequestListQuery, PullRequestService, RemoteMatcher, RepositoryRegistry, RepositorySession,
    RunOptions, TrackerScope, TrackerSetting,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{BoxFuture, CallOptions, EventBus, Result};
use gitaverse_ports::{
    HostedIssue, HostedIssuePatch, HostedMergeResult, HostedMergeSpec, HostedPage,
    HostedPrTemplate, HostedPullRequest, HostedReview, HostedReviewSpec, HostingProviderPort,
    ProviderFactory,
};

/// Provider plug-ins and connections (TS `Pick<ProviderRegistry, 'factories' | 'forAccount' |
/// 'events'>`).
pub trait HostingRegistryApi: Send + Sync {
    /// Registered factories in registration order.
    fn factories(&self) -> Vec<Arc<dyn ProviderFactory>>;
    /// The connection of `account`; `None` when its provider is not registered.
    fn for_account(&self, account: &HostingAccount) -> Option<Arc<dyn HostingProviderPort>>;
    /// The registry's events (the `circuit.*` events are forwarded).
    fn events(&self) -> &EventBus<ProviderRegistryEvent>;
}

impl HostingRegistryApi for ProviderRegistry {
    fn factories(&self) -> Vec<Arc<dyn ProviderFactory>> {
        ProviderRegistry::factories(self)
    }

    fn for_account(&self, account: &HostingAccount) -> Option<Arc<dyn HostingProviderPort>> {
        ProviderRegistry::for_account(self, account)
    }

    fn events(&self) -> &EventBus<ProviderRegistryEvent> {
        &self.events
    }
}

/// Accounts (TS `Pick<AccountService, 'list' | 'get' | 'connect' | 'update' | 'setDefault' |
/// 'disconnect' | 'events'>`).
pub trait HostingAccountsApi: Send + Sync {
    /// Every account, oldest first.
    ///
    /// # Errors
    ///
    /// See `AccountService::list`.
    fn list<'a>(&'a self, o: &'a CallOptions) -> BoxFuture<'a, Result<Vec<HostingAccount>>>;
    /// One account.
    ///
    /// # Errors
    ///
    /// `NotFound`, see `AccountService::get`.
    fn get<'a>(&'a self, id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<HostingAccount>>;
    /// Verifies and stores a token.
    ///
    /// # Errors
    ///
    /// See `AccountService::connect`.
    fn connect<'a>(
        &'a self,
        req: &'a ConnectAccountRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>>;
    /// Changes owner preferences or the display name.
    ///
    /// # Errors
    ///
    /// See `AccountService::update`.
    fn update<'a>(
        &'a self,
        id: &'a str,
        patch: &'a AccountPatch,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>>;
    /// Makes `id` its host's default.
    ///
    /// # Errors
    ///
    /// See `AccountService::set_default`.
    fn set_default<'a>(
        &'a self,
        id: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>>;
    /// Erases the token and removes the account.
    ///
    /// # Errors
    ///
    /// See `AccountService::disconnect`.
    fn disconnect<'a>(&'a self, id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
    /// `account.connected`, `account.updated`, `account.disconnected`.
    fn events(&self) -> &EventBus<AccountEvent>;
}

impl HostingAccountsApi for AccountService {
    fn list<'a>(&'a self, o: &'a CallOptions) -> BoxFuture<'a, Result<Vec<HostingAccount>>> {
        Box::pin(AccountService::list(self, o))
    }

    fn get<'a>(&'a self, id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<HostingAccount>> {
        Box::pin(AccountService::get(self, id, o))
    }

    fn connect<'a>(
        &'a self,
        req: &'a ConnectAccountRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>> {
        Box::pin(AccountService::connect(self, req, o))
    }

    fn update<'a>(
        &'a self,
        id: &'a str,
        patch: &'a AccountPatch,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>> {
        Box::pin(AccountService::update(self, id, patch, o))
    }

    fn set_default<'a>(
        &'a self,
        id: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>> {
        Box::pin(AccountService::set_default(self, id, o))
    }

    fn disconnect<'a>(&'a self, id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(AccountService::disconnect(self, id, o))
    }

    fn events(&self) -> &EventBus<AccountEvent> {
        &self.events
    }
}

/// OAuth sign-in (TS `Pick<OAuthService, 'start' | 'cancel' | 'active' | 'events'>`).
pub trait HostingOAuthApi: Send + Sync {
    /// Starts a flow; the returned flow's future is driven by the group.
    ///
    /// # Errors
    ///
    /// See `OAuthService::start`.
    fn start<'a>(
        &'a self,
        req: &'a OAuthStartRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OAuthFlow>>;
    /// Cancels a running flow; false when unknown or finished.
    fn cancel(&self, flow_id: &str) -> bool;
    /// The running flows, oldest first.
    fn active(&self) -> Vec<OAuthFlowInfo>;
    /// `oauth.started`, `oauth.completed`, `oauth.failed`.
    fn events(&self) -> &EventBus<OAuthEvent>;
}

impl HostingOAuthApi for OAuthService {
    fn start<'a>(
        &'a self,
        req: &'a OAuthStartRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OAuthFlow>> {
        Box::pin(OAuthService::start(self, req, o))
    }

    fn cancel(&self, flow_id: &str) -> bool {
        OAuthService::cancel(self, flow_id)
    }

    fn active(&self) -> Vec<OAuthFlowInfo> {
        OAuthService::active(self)
    }

    fn events(&self) -> &EventBus<OAuthEvent> {
        &self.events
    }
}

/// Remote → provider matching (TS `Pick<RemoteMatcher, 'match' | 'primary'>`).
pub trait HostingMatcherApi: Send + Sync {
    /// Every hosted remote of `session`.
    ///
    /// # Errors
    ///
    /// See `RemoteMatcher::match_all`.
    fn match_all<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedRemote>>>;
    /// The repository's home on the provider (`preferred` wins when it is hosted).
    ///
    /// # Errors
    ///
    /// `NotFound` (`reason: noHostedRemote`), see `RemoteMatcher::primary`.
    fn primary<'a>(
        &'a self,
        session: &'a RepositorySession,
        preferred: Option<&'a str>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRemote>>;
}

impl HostingMatcherApi for RemoteMatcher {
    fn match_all<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedRemote>>> {
        Box::pin(RemoteMatcher::match_all(self, session, o))
    }

    fn primary<'a>(
        &'a self,
        session: &'a RepositorySession,
        preferred: Option<&'a str>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRemote>> {
        Box::pin(RemoteMatcher::primary(self, session, preferred, o))
    }
}

/// Pull requests (TS `Pick<PullRequestService, 'list' | 'get' | 'forBranch' | 'templates' |
/// 'create' | 'merge' | 'review' | 'diff' | 'checkout'>`).
pub trait HostingPullRequestsApi: Send + Sync {
    /// A page of pull requests.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::list`.
    fn list<'a>(
        &'a self,
        session: &'a RepositorySession,
        query: &'a PullRequestListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>>;
    /// One pull request.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::get`.
    fn get<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        remote: Option<&'a str>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>>;
    /// The open pull request of a head branch.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::for_branch`.
    fn for_branch<'a>(
        &'a self,
        session: &'a RepositorySession,
        branch: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<HostedPullRequest>>>;
    /// Pull request templates.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::templates`.
    fn templates<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>>;
    /// Opens a pull request.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::create`.
    fn create<'a>(
        &'a self,
        session: &'a RepositorySession,
        req: &'a PullRequestCreateRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>>;
    /// Merges on the server.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::merge`.
    fn merge<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        spec: &'a HostedMergeSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>>;
    /// Submits a review.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::review`.
    fn review<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        spec: &'a HostedReviewSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>>;
    /// The unified diff.
    ///
    /// # Errors
    ///
    /// See `PullRequestService::diff`.
    fn diff<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>>;
    /// Checks out a pull request (journaled).
    ///
    /// # Errors
    ///
    /// See `PullRequestService::checkout`.
    fn checkout<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        number: u64,
        opts: &'a PullRequestCheckoutOptions,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<PullRequestCheckoutResult>>;
}

impl HostingPullRequestsApi for PullRequestService {
    fn list<'a>(
        &'a self,
        session: &'a RepositorySession,
        query: &'a PullRequestListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(PullRequestService::list(self, session, query, o))
    }

    fn get<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        remote: Option<&'a str>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(PullRequestService::get(self, session, number, remote, o))
    }

    fn for_branch<'a>(
        &'a self,
        session: &'a RepositorySession,
        branch: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<HostedPullRequest>>> {
        Box::pin(PullRequestService::for_branch(self, session, branch, o))
    }

    fn templates<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(PullRequestService::templates(self, session, o))
    }

    fn create<'a>(
        &'a self,
        session: &'a RepositorySession,
        req: &'a PullRequestCreateRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(PullRequestService::create(self, session, req, o))
    }

    fn merge<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        spec: &'a HostedMergeSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(PullRequestService::merge(self, session, number, spec, o))
    }

    fn review<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        spec: &'a HostedReviewSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(PullRequestService::review(self, session, number, spec, o))
    }

    fn diff<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(PullRequestService::diff(self, session, number, o))
    }

    fn checkout<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        number: u64,
        opts: &'a PullRequestCheckoutOptions,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<PullRequestCheckoutResult>> {
        Box::pin(PullRequestService::checkout(self, session, number, opts, o))
    }
}

/// Issues (TS `Pick<IssueService, 'tracker' | 'list' | 'get' | 'create' | 'update'>`).
pub trait HostingIssuesApi: Send + Sync {
    /// The repository's tracker; `None`: none configured.
    ///
    /// # Errors
    ///
    /// See `IssueService::tracker`.
    fn tracker<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<IssueTracker>>>;
    /// A page of issues.
    ///
    /// # Errors
    ///
    /// See `IssueService::list`.
    fn list<'a>(
        &'a self,
        session: &'a RepositorySession,
        query: &'a IssueListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>>;
    /// One issue.
    ///
    /// # Errors
    ///
    /// See `IssueService::get`.
    fn get<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>>;
    /// Opens an issue.
    ///
    /// # Errors
    ///
    /// See `IssueService::create`.
    fn create<'a>(
        &'a self,
        session: &'a RepositorySession,
        req: &'a IssueCreateRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>>;
    /// Edits an issue.
    ///
    /// # Errors
    ///
    /// See `IssueService::update`.
    fn update<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        patch: &'a HostedIssuePatch,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>>;
}

impl HostingIssuesApi for IssueService {
    fn tracker<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<IssueTracker>>> {
        Box::pin(IssueService::tracker(self, session, o))
    }

    fn list<'a>(
        &'a self,
        session: &'a RepositorySession,
        query: &'a IssueListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(IssueService::list(self, session, query, o))
    }

    fn get<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(IssueService::get(self, session, number, o))
    }

    fn create<'a>(
        &'a self,
        session: &'a RepositorySession,
        req: &'a IssueCreateRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(IssueService::create(self, session, req, o))
    }

    fn update<'a>(
        &'a self,
        session: &'a RepositorySession,
        number: u64,
        patch: &'a HostedIssuePatch,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(IssueService::update(self, session, number, patch, o))
    }
}

/// Branches from issues (TS `Pick<BranchFromIssue, 'name' | 'create'>`).
pub trait HostingBranchFromIssueApi: Send + Sync {
    /// The name the template gives.
    ///
    /// # Errors
    ///
    /// See `BranchFromIssue::name`.
    fn name(&self, req: &BranchFromIssueRequest) -> Result<String>;
    /// Creates (and links) the branch (journaled).
    ///
    /// # Errors
    ///
    /// See `BranchFromIssue::create`.
    fn create<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a BranchFromIssueRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<BranchFromIssueResult>>;
}

impl HostingBranchFromIssueApi for BranchFromIssue {
    fn name(&self, req: &BranchFromIssueRequest) -> Result<String> {
        BranchFromIssue::name(self, req)
    }

    fn create<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a BranchFromIssueRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<BranchFromIssueResult>> {
        Box::pin(BranchFromIssue::create(self, session, req, o))
    }
}

/// Issue tracker settings (TS `Pick<DefaultTrackerService, 'get' | 'set' | 'clear'>`).
pub trait HostingTrackersApi: Send + Sync {
    /// The tracker of `repo_id` and where the setting came from.
    ///
    /// # Errors
    ///
    /// See `DefaultTrackerService::get`.
    fn get<'a>(
        &'a self,
        repo_id: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TrackerSetting>>;
    /// Sets the tracker of one or every repository.
    ///
    /// # Errors
    ///
    /// See `DefaultTrackerService::set`.
    fn set<'a>(
        &'a self,
        scope: &'a TrackerScope,
        config: &'a IssueTrackerConfig,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;
    /// Removes a repository's own setting.
    ///
    /// # Errors
    ///
    /// See `DefaultTrackerService::clear`.
    fn clear<'a>(&'a self, repo_id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
}

impl HostingTrackersApi for DefaultTrackerService {
    fn get<'a>(
        &'a self,
        repo_id: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TrackerSetting>> {
        Box::pin(DefaultTrackerService::get(self, repo_id, o))
    }

    fn set<'a>(
        &'a self,
        scope: &'a TrackerScope,
        config: &'a IssueTrackerConfig,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(DefaultTrackerService::set(self, scope, config, o))
    }

    fn clear<'a>(&'a self, repo_id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(DefaultTrackerService::clear(self, repo_id, o))
    }
}

/// Decorations (TS `decorationsFor` and `refreshDecorations` of `IntegrationServices`).
pub trait HostingDecorationsApi: Send + Sync {
    /// The current snapshot of a repository (TS `decorationsFor(s).snapshot`).
    fn snapshot(&self, repo: &RepoId) -> Arc<PrDecorationSnapshot>;
    /// Reloads a repository's decorations; errors keep the previous snapshot.
    fn refresh<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, ()>;
}

impl HostingDecorationsApi for IntegrationServices {
    fn snapshot(&self, repo: &RepoId) -> Arc<PrDecorationSnapshot> {
        self.decorations_for(repo).snapshot()
    }

    fn refresh<'a>(
        &'a self,
        session: &'a RepositorySession,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, ()> {
        Box::pin(self.refresh_decorations(session, o))
    }
}

/// Where repository ids resolve to sessions (TS `Pick<RepositoryRegistry, 'get'>`).
pub trait HostingSessions: Send + Sync {
    /// The open session with `id`.
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>>;
}

impl HostingSessions for RepositoryRegistry {
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        RepositoryRegistry::get(self, id)
    }
}

/// The integration services the group uses (TS `HostingApiServices`).
#[derive(Clone)]
pub struct HostingApiServices {
    /// Provider plug-ins and connections.
    pub registry: Arc<dyn HostingRegistryApi>,
    /// Accounts.
    pub accounts: Arc<dyn HostingAccountsApi>,
    /// OAuth sign-in.
    pub oauth: Arc<dyn HostingOAuthApi>,
    /// Remote → provider matching.
    pub matcher: Arc<dyn HostingMatcherApi>,
    /// Pull requests.
    pub pull_requests: Arc<dyn HostingPullRequestsApi>,
    /// Issues.
    pub issues: Arc<dyn HostingIssuesApi>,
    /// Branches from issues.
    pub branch_from_issue: Arc<dyn HostingBranchFromIssueApi>,
    /// Tracker settings.
    pub trackers: Arc<dyn HostingTrackersApi>,
    /// Decorations.
    pub decorations: Arc<dyn HostingDecorationsApi>,
}

impl fmt::Debug for HostingApiServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostingApiServices").finish_non_exhaustive()
    }
}

impl HostingApiServices {
    /// Every member over the host's `create_integration_services(..)` result. The services
    /// are shared (their clones share state and event buses).
    pub fn from_integration(services: &Arc<IntegrationServices>) -> Self {
        Self {
            registry: Arc::new(services.registry.clone()),
            accounts: Arc::new(services.accounts.clone()),
            oauth: Arc::new(services.oauth.clone()),
            matcher: Arc::clone(&services.matcher) as Arc<dyn HostingMatcherApi>,
            pull_requests: Arc::clone(&services.pull_requests) as Arc<dyn HostingPullRequestsApi>,
            issues: Arc::clone(&services.issues) as Arc<dyn HostingIssuesApi>,
            branch_from_issue: Arc::clone(&services.branch_from_issue)
                as Arc<dyn HostingBranchFromIssueApi>,
            trackers: Arc::clone(&services.trackers) as Arc<dyn HostingTrackersApi>,
            decorations: Arc::clone(services) as Arc<dyn HostingDecorationsApi>,
        }
    }
}
