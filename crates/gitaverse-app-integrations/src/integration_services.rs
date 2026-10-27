//! `create_integration_services` (port of `integrations/integration-services.ts`): the registry,
//! accounts, OAuth, remote matching, pull requests, issues, branch-from-issue, trackers and
//! decorations wired together for the host and the `api-hosting` method group (M-40).

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_app_remote::RemoteFetcher;
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::RepoId;
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{
    ClockPort, CredentialStorePort, DocumentStorePort, HttpClientPort, LoopbackListenerPort,
    ProviderFactory, SecureRandomPort,
};

use crate::accounts::{AccountService, AccountServiceDeps};
use crate::branch_from_issue::{BranchFromIssue, BranchFromIssueDeps};
use crate::circuit_breaker::CircuitBreakerOptions;
use crate::decorations::{PrDecorationLoader, PrDecorationLoaderDeps, PrDecorationProvider};
use crate::facades::{BranchCommands, RemoteCommands, WorktreeCommands};
use crate::issues::{IssueService, IssueServiceDeps};
use crate::oauth::{OAuthClientSource, OAuthService, OAuthServiceDeps};
use crate::pull_requests::{PullRequestRefFetcher, PullRequestService, PullRequestServiceDeps};
use crate::registry::{AccountTokenSource, HostingAccount, ProviderRegistry, ProviderRegistryDeps};
use crate::remote_matcher::{RemoteMatcher, RemoteMatcherDeps};
use crate::trackers::DefaultTrackerService;

/// Dependencies of [`create_integration_services`] (TS `logger` is dropped: the services log
/// through `tracing`).
#[derive(Clone)]
pub struct IntegrationServicesDeps {
    /// Passed to the providers and the OAuth endpoints.
    pub http: Arc<dyn HttpClientPort>,
    /// Breakers, token expiry, OAuth deadlines.
    pub clock: Arc<dyn ClockPort>,
    /// The accounts and trackers documents.
    pub store: Arc<dyn DocumentStorePort>,
    /// Token storage (the host's secure store, refusing plaintext backends).
    pub tokens: Arc<dyn CredentialStorePort>,
    /// PKCE, `state` and flow ids.
    pub random: Arc<dyn SecureRandomPort>,
    /// OAuth applications per provider and host; `None`: token (PAT) sign-in only.
    pub oauth_clients: Option<OAuthClientSource>,
    /// The OAuth redirect listener.
    pub loopback: Option<Arc<dyn LoopbackListenerPort>>,
    /// Remote facade of the remote module (`create_remote_services(..).remotes`).
    pub remotes: Arc<dyn RemoteCommands>,
    /// Fetch facade of the remote module (`create_remote_services(..).fetch`).
    pub fetch: Arc<dyn RemoteFetcher>,
    /// Branch facade of the local module (`create_local_services(..).branch`).
    pub branches: Arc<dyn BranchCommands>,
    /// Worktree facade of the local module (`create_local_services(..).worktree`).
    pub worktrees: Arc<dyn WorktreeCommands>,
    /// Fetches PR refs of deleted forks.
    pub ref_fetcher: Option<Arc<dyn PullRequestRefFetcher>>,
    /// Factories registered at start (more can be registered on `registry` later).
    pub providers: Vec<Arc<dyn ProviderFactory>>,
    /// Options of every breaker.
    pub breaker: Option<CircuitBreakerOptions>,
    /// How long a browser sign-in may take.
    pub oauth_timeout: Option<Duration>,
}

impl fmt::Debug for IntegrationServicesDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntegrationServicesDeps")
            .field("providers", &self.providers.len())
            .field("oauth_timeout", &self.oauth_timeout)
            .finish_non_exhaustive()
    }
}

/// Every integration service.
pub struct IntegrationServices {
    /// Provider plug-ins and connections.
    pub registry: ProviderRegistry,
    /// Accounts and tokens.
    pub accounts: AccountService,
    /// OAuth sign-in.
    pub oauth: OAuthService,
    /// Remote → provider matching.
    pub matcher: Arc<RemoteMatcher>,
    /// Pull requests.
    pub pull_requests: Arc<PullRequestService>,
    /// Issues.
    pub issues: Arc<IssueService>,
    /// Branches from issues.
    pub branch_from_issue: Arc<BranchFromIssue>,
    /// Tracker settings and branch links.
    pub trackers: Arc<DefaultTrackerService>,
    /// Builds decoration snapshots.
    pub decoration_loader: Arc<PrDecorationLoader>,
    decorations: Mutex<HashMap<RepoId, Arc<PrDecorationProvider>>>,
    disposed: AtomicBool,
}

impl fmt::Debug for IntegrationServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntegrationServices")
            .field("registry", &self.registry)
            .field("disposed", &self.disposed.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl IntegrationServices {
    fn decorations(&self) -> MutexGuard<'_, HashMap<RepoId, Arc<PrDecorationProvider>>> {
        self.decorations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The decoration provider of a repository session (created on first use).
    pub fn decorations_for(&self, session: &RepoId) -> Arc<PrDecorationProvider> {
        Arc::clone(
            self.decorations()
                .entry(session.clone())
                .or_insert_with(|| Arc::new(PrDecorationProvider::new())),
        )
    }

    /// Reloads the decorations of `session` from the provider. Errors keep the old snapshot.
    pub async fn refresh_decorations(&self, session: &RepositorySession, o: &CallOptions) {
        match self.decoration_loader.load(session, o).await {
            Err(e) => tracing::debug!(code = %e.code(), "decorations not refreshed"),
            Ok(snapshot) => {
                if !self.disposed.load(Ordering::SeqCst) {
                    self.decorations_for(&session.id).update(snapshot);
                }
            }
        }
    }

    /// Drops a session's decoration provider (repository closed).
    pub fn forget_decorations(&self, session: &RepoId) {
        let gone = self.decorations().remove(session);
        if let Some(d) = gone {
            d.events.clear();
        }
    }

    /// Cancels OAuth flows, clears caches and listeners. Idempotent.
    pub fn dispose(&self) {
        if self.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.oauth.dispose();
        let decorations = std::mem::take(&mut *self.decorations());
        for d in decorations.values() {
            d.events.clear();
        }
        self.accounts.events.clear();
        self.oauth.events.clear();
        self.registry.dispose();
    }
}

/// The account service seen by the registry before it exists: the registry asks the account
/// service for tokens and the account service verifies new tokens through the registry, so
/// the slot breaks the construction cycle (TS `late`).
struct LateAccounts(Mutex<Option<Arc<dyn AccountTokenSource>>>);

impl AccountTokenSource for LateAccounts {
    fn token<'a>(
        &'a self,
        account: &'a HostingAccount,
        opts: &'a CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, Result<Option<gitaverse_kernel::Secret>>> {
        let source = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(async move {
            match source {
                Some(s) => s.token(account, opts).await,
                None => Ok(None),
            }
        })
    }
}

/// Builds the integration services.
///
/// # Errors
///
/// `PreconditionFailed` when two of `deps.providers` share an id.
pub fn create_integration_services(deps: &IntegrationServicesDeps) -> Result<IntegrationServices> {
    let late = Arc::new(LateAccounts(Mutex::new(None)));
    let registry = ProviderRegistry::new(ProviderRegistryDeps {
        http: Arc::clone(&deps.http),
        clock: Arc::clone(&deps.clock),
        token: Arc::clone(&late) as Arc<dyn AccountTokenSource>,
        breaker: deps.breaker.clone(),
    });
    for f in &deps.providers {
        registry.register(Arc::clone(f))?.detach();
    }
    let accounts = AccountService::new(AccountServiceDeps {
        store: Arc::clone(&deps.store),
        tokens: Arc::clone(&deps.tokens),
        registry: registry.clone(),
        clock: Arc::clone(&deps.clock),
        refresher: None,
        refresh_skew: None,
    });
    *late.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(accounts.weak_token_source());
    let oauth = OAuthService::new(OAuthServiceDeps {
        http: Arc::clone(&deps.http),
        clock: Arc::clone(&deps.clock),
        random: Arc::clone(&deps.random),
        registry: registry.clone(),
        accounts: Arc::new(accounts.clone()),
        clients: deps
            .oauth_clients
            .clone()
            .unwrap_or_else(|| Arc::new(|_: &str, _: &str| None)),
        loopback: deps.loopback.clone(),
        timeout: deps.oauth_timeout,
        redirect_path: None,
    });
    accounts.use_refresher(oauth.weak_refresher());
    let matcher = Arc::new(RemoteMatcher::new(RemoteMatcherDeps {
        registry: registry.clone(),
        accounts: Arc::new(accounts.clone()),
        remotes: Arc::clone(&deps.remotes) as Arc<dyn crate::remote_matcher::RemoteLister>,
    }));
    let trackers = Arc::new(DefaultTrackerService::new(Arc::clone(&deps.store)));
    let pull_requests = Arc::new(PullRequestService::new(PullRequestServiceDeps {
        matcher: Arc::clone(&matcher),
        remotes: Arc::clone(&deps.remotes),
        fetch: Arc::clone(&deps.fetch),
        branches: Arc::clone(&deps.branches),
        worktrees: Arc::clone(&deps.worktrees),
        ref_fetcher: deps.ref_fetcher.clone(),
    }));
    let issues = Arc::new(IssueService::new(IssueServiceDeps {
        registry: registry.clone(),
        matcher: Arc::clone(&matcher),
        accounts: Arc::new(accounts.clone()),
        trackers: Arc::clone(&trackers),
    }));
    let branch_from_issue = Arc::new(BranchFromIssue::new(BranchFromIssueDeps {
        branches: Arc::clone(&deps.branches),
        trackers: Arc::clone(&trackers),
    }));
    let decoration_loader = Arc::new(PrDecorationLoader::new(PrDecorationLoaderDeps {
        matcher: Arc::clone(&matcher),
        trackers: Some(Arc::clone(&trackers) as Arc<dyn crate::trackers::IssueLinkSource>),
        max_ci_lookups: None,
        merged_limit: None,
    }));
    Ok(IntegrationServices {
        registry,
        accounts,
        oauth,
        matcher,
        pull_requests,
        issues,
        branch_from_issue,
        trackers,
        decoration_loader,
        decorations: Mutex::new(HashMap::new()),
        disposed: AtomicBool::new(false),
    })
}
