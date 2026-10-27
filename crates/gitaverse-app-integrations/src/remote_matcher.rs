//! `RemoteMatcher` (port of `integrations/remote-matcher.ts`): which of a repository's git
//! remotes are hosted on a known provider, with the account and connection to use for each
//! (F-111), and which remote points at a given hosted repository (PR checkout, fork
//! detection).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_remote::RemoteService;
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{HostedRepoId, HostingProviderPort, Remote};

use crate::accounts::AccountLister;
use crate::registry::{HostingAccount, ProviderRegistry};
use crate::remote_url::same_repo;
use crate::support::integration_error;

/// A git remote resolved to a hosted repository.
#[derive(Clone)]
pub struct HostedRemote {
    /// The git remote's name.
    pub remote: String,
    /// Its fetch URL (redacted).
    pub url: String,
    /// The provider's factory id.
    pub provider_id: String,
    /// The hosted repository.
    pub repo: HostedRepoId,
    /// `None`: anonymous access.
    pub account: Option<HostingAccount>,
    /// The connection.
    pub provider: Arc<dyn HostingProviderPort>,
}

impl fmt::Debug for HostedRemote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostedRemote")
            .field("remote", &self.remote)
            .field("url", &self.url)
            .field("provider_id", &self.provider_id)
            .field("repo", &self.repo)
            .field("account", &self.account.as_ref().map(|a| &a.id))
            .finish_non_exhaustive()
    }
}

/// Lists a repository's git remotes (TS `{ list(session, o) }`, `RemoteService.list`).
pub trait RemoteLister: Send + Sync {
    /// Remotes in configuration order.
    ///
    /// # Errors
    ///
    /// The engine's errors.
    fn list<'a>(
        &'a self,
        session: &'a RepositorySession,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>>;
}

impl RemoteLister for RemoteService {
    fn list<'a>(
        &'a self,
        session: &'a RepositorySession,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        Box::pin(RemoteService::list(self, session, opts))
    }
}

/// Dependencies of [`RemoteMatcher`].
#[derive(Clone)]
pub struct RemoteMatcherDeps {
    /// Resolves URLs to providers and accounts.
    pub registry: ProviderRegistry,
    /// The connected accounts.
    pub accounts: Arc<dyn AccountLister>,
    /// The repository's remotes.
    pub remotes: Arc<dyn RemoteLister>,
}

impl fmt::Debug for RemoteMatcherDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteMatcherDeps").finish_non_exhaustive()
    }
}

/// Remote names tried first for the repository's "home" on the provider.
const PRIMARY_ORDER: [&str; 2] = ["upstream", "origin"];

fn by_primary_order(hits: &[HostedRemote]) -> Option<&HostedRemote> {
    PRIMARY_ORDER
        .iter()
        .find_map(|n| hits.iter().find(|r| r.remote == *n))
}

/// Matches git remotes to hosting providers and accounts.
#[derive(Debug, Clone)]
pub struct RemoteMatcher {
    deps: RemoteMatcherDeps,
}

impl RemoteMatcher {
    /// The matcher over `deps`.
    pub fn new(deps: RemoteMatcherDeps) -> Self {
        Self { deps }
    }

    /// Resolves one URL against `accounts` (no I/O).
    pub fn match_url(
        &self,
        remote: &str,
        url: &str,
        accounts: &[HostingAccount],
    ) -> Option<HostedRemote> {
        let r = self.deps.registry.resolve(url, accounts)?;
        Some(HostedRemote {
            remote: remote.to_owned(),
            url: url.to_owned(),
            provider_id: r.factory.id().to_owned(),
            repo: r.repo,
            account: r.account,
            provider: r.provider,
        })
    }

    /// Every remote of the repository that is hosted on a known provider, in config order
    /// (TS `match`).
    ///
    /// # Errors
    ///
    /// The errors of listing remotes and accounts.
    pub async fn match_all(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<Vec<HostedRemote>> {
        let remotes = self.deps.remotes.list(session, o).await?;
        let accounts = self.deps.accounts.list(o).await?;
        Ok(remotes
            .iter()
            .filter_map(|r| {
                let url = r.fetch_url.as_ref().or_else(|| r.push_urls.first())?;
                self.match_url(&r.name, url, &accounts)
            })
            .collect())
    }

    /// The repository's home on the provider: `upstream` (a fork's parent), else `origin`,
    /// else the first hosted remote; `preferred` (a remote name) wins when it is hosted.
    ///
    /// # Errors
    ///
    /// `NotFound` (`reason: noHostedRemote`) when no remote is hosted, and the errors of
    /// [`match_all`](Self::match_all).
    pub async fn primary(
        &self,
        session: &RepositorySession,
        preferred: Option<&str>,
        o: &CallOptions,
    ) -> Result<HostedRemote> {
        let all = self.match_all(session, o).await?;
        let pick = preferred
            .and_then(|p| all.iter().find(|r| r.remote == p))
            .or_else(|| by_primary_order(&all))
            .or_else(|| all.first());
        pick.cloned().ok_or_else(|| {
            integration_error(
                ErrorCode::NotFound,
                "integration.remote.notHosted",
                "No remote of this repository is on a connected hosting service.",
            )
            .with_detail("reason", "noHostedRemote")
        })
    }

    /// The remote that points at `repo`, if any (preferring `origin`/`upstream` on ties).
    ///
    /// # Errors
    ///
    /// The errors of [`match_all`](Self::match_all).
    pub async fn remote_for(
        &self,
        session: &RepositorySession,
        repo: &HostedRepoId,
        o: &CallOptions,
    ) -> Result<Option<HostedRemote>> {
        let all = self.match_all(session, o).await?;
        let hits: Vec<HostedRemote> = all
            .into_iter()
            .filter(|r| same_repo(&r.repo, repo))
            .collect();
        Ok(by_primary_order(&hits).or_else(|| hits.first()).cloned())
    }
}
