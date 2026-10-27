//! `ProviderRegistry` (plug-in registry + factory; port of `integrations/registry.ts`): hosting
//! provider factories register here; the registry turns a remote URL plus the user's accounts
//! into a ready connection, cached per account and wrapped in a per-host circuit breaker.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, EventBus, Release, Result, Secret,
};
use gitaverse_ports::{
    ClockPort, HostedRepoId, HostingProviderPort, HttpClientPort, ProviderContext, ProviderFactory,
    TokenSource,
};
use serde::{Deserialize, Serialize};

use crate::circuit_breaker::{
    CircuitBreaker, CircuitBreakerOptions, CircuitEvent, with_circuit_breaker,
};
use crate::remote_url::{parse_remote_url, repo_id_with};
use crate::support::{emit_logged, host_name, integration_error, normalize_host, same_text};

/// How an account was connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountAuth {
    /// An OAuth sign-in (the token may expire and be refreshed).
    Oauth,
    /// A personal access token.
    Pat,
}

/// A connected hosting account. Never holds the token (that lives in the credential store).
/// Stored in the `integrations/accounts` document (TS zod `.strict()`, so unknown keys are
/// refused).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostingAccount {
    /// `providerId:host:login` (stable, lower case).
    pub id: String,
    /// The provider's factory id.
    pub provider_id: String,
    /// Lower-case host, default port removed.
    pub host: String,
    /// API/web base URL of a self-hosted instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The login on the provider.
    pub login: String,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Avatar image URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// How the account was connected.
    pub auth: AccountAuth,
    /// Granted scopes.
    pub scopes: Vec<String>,
    /// Owners (users, organisations, groups) this account is preferred for; empty: no
    /// preference (F-111).
    pub owners: Vec<String>,
    /// The account used for its host when no owner rule decides.
    pub is_default: bool,
    /// Milliseconds since the epoch.
    pub added_at: u64,
}

/// What [`ProviderRegistry::resolve`] found for a remote URL.
#[derive(Clone)]
pub struct ProviderResolution {
    /// The provider's factory.
    pub factory: Arc<dyn ProviderFactory>,
    /// `None`: no account matched; the connection is anonymous (public data only).
    pub account: Option<HostingAccount>,
    /// The repository the URL names.
    pub repo: HostedRepoId,
    /// The connection.
    pub provider: Arc<dyn HostingProviderPort>,
}

impl fmt::Debug for ProviderResolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderResolution")
            .field("factory", &self.factory.id())
            .field("account", &self.account.as_ref().map(|a| &a.id))
            .field("repo", &self.repo)
            .finish_non_exhaustive()
    }
}

/// The token of an account (TS `ProviderRegistryDeps.token`, `AccountService.token`).
pub trait AccountTokenSource: Send + Sync {
    /// The access token of `account`; `None` for anonymous access.
    ///
    /// # Errors
    ///
    /// `AuthFailed` when the token is missing or expired, the credential store's errors.
    fn token<'a>(
        &'a self,
        account: &'a HostingAccount,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Secret>>>;
}

/// Dependencies of [`ProviderRegistry`] (TS `logger` is dropped: the registry logs through
/// `tracing`).
#[derive(Clone)]
pub struct ProviderRegistryDeps {
    /// Passed to every connection.
    pub http: Arc<dyn HttpClientPort>,
    /// Passed to every connection and to the breakers.
    pub clock: Arc<dyn ClockPort>,
    /// The token of an account (`AccountService::token`).
    pub token: Arc<dyn AccountTokenSource>,
    /// Options of every breaker.
    pub breaker: Option<CircuitBreakerOptions>,
}

impl fmt::Debug for ProviderRegistryDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderRegistryDeps")
            .field("breaker", &self.breaker)
            .finish_non_exhaustive()
    }
}

/// Events of the registry (TS `ProviderRegistryEvents`, which extends `CircuitEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderRegistryEvent {
    /// `provider.registered`.
    Registered {
        /// The factory id.
        id: String,
    },
    /// `provider.unregistered`.
    Unregistered {
        /// The factory id.
        id: String,
    },
    /// The events of every breaker of the registry, forwarded (`circuit.*`).
    Circuit(CircuitEvent),
}

impl ProviderRegistryEvent {
    /// The TS event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Registered { .. } => "provider.registered",
            Self::Unregistered { .. } => "provider.unregistered",
            Self::Circuit(e) => e.name(),
        }
    }
}

fn owner_matches(owners: &[String], owner: &str) -> bool {
    let o = owner.to_lowercase();
    owners.iter().any(|x| {
        let want = x.to_lowercase();
        o == want
            || o.strip_prefix(want.as_str())
                .is_some_and(|r| r.starts_with('/'))
    })
}

fn same_host(a: &str, b: &str) -> bool {
    let na = normalize_host(a);
    let nb = normalize_host(b);
    na == nb || host_name(&na) == host_name(&nb)
}

/// Owner rule, login is the owner, default, no preferences, earliest added (higher wins).
type AccountScore = (bool, bool, bool, bool, std::cmp::Reverse<u64>);

/// Picks the account for a repository on `host` owned by `owner` among `accounts` (F-111):
/// only accounts on the repository's host (and of `provider_id` when given) qualify; then, in
/// order, an account whose `owners` list the repository owner (or a parent group of it), one
/// whose login is the owner, the host's default account, an account without owner
/// preferences, and finally the earliest added. Ties keep the first in `accounts`.
pub fn match_account<'a>(
    accounts: &'a [HostingAccount],
    host: &str,
    owner: &str,
    provider_id: Option<&str>,
) -> Option<&'a HostingAccount> {
    let mut best: Option<(&HostingAccount, AccountScore)> = None;
    for a in accounts {
        if !same_host(&a.host, host) {
            continue;
        }
        if provider_id.is_some_and(|p| a.provider_id != p) {
            continue;
        }
        let score = (
            owner_matches(&a.owners, owner),
            same_text(&a.login, owner),
            a.is_default,
            a.owners.is_empty(),
            std::cmp::Reverse(a.added_at),
        );
        if best.as_ref().is_none_or(|(_, s)| score > *s) {
            best = Some((a, score));
        }
    }
    best.map(|(a, _)| a)
}

/// A token that never changes: anonymous (`None`) or the token being verified.
struct FixedToken(Option<Secret>);

impl TokenSource for FixedToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

/// The token of one account, asked per request.
struct AccountToken {
    source: Arc<dyn AccountTokenSource>,
    account: HostingAccount,
}

impl TokenSource for AccountToken {
    fn token<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        self.source.token(&self.account, opts)
    }
}

struct Connection {
    factory: String,
    port: Arc<dyn HostingProviderPort>,
}

#[derive(Default)]
struct RegistryState {
    /// Registration order.
    factories: Vec<Arc<dyn ProviderFactory>>,
    connections: HashMap<String, Connection>,
    breakers: HashMap<String, (Arc<CircuitBreaker>, Release)>,
}

struct RegistryInner {
    deps: ProviderRegistryDeps,
    events: EventBus<ProviderRegistryEvent>,
    state: Mutex<RegistryState>,
}

impl RegistryInner {
    fn lock(&self) -> MutexGuard<'_, RegistryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, event: &ProviderRegistryEvent) {
        emit_logged(&self.events, event, "hosting registry listener failed");
    }
}

/// Hosting provider plug-in registry. Clones share the registry.
#[derive(Clone)]
pub struct ProviderRegistry {
    /// `provider.registered`, `provider.unregistered` and the `circuit.*` events of every
    /// breaker.
    pub events: EventBus<ProviderRegistryEvent>,
    inner: Arc<RegistryInner>,
}

impl fmt::Debug for ProviderRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<String> = self
            .inner
            .lock()
            .factories
            .iter()
            .map(|f| f.id().to_owned())
            .collect();
        f.debug_struct("ProviderRegistry")
            .field("factories", &ids)
            .finish_non_exhaustive()
    }
}

fn same_factory(a: &Arc<dyn ProviderFactory>, b: &Arc<dyn ProviderFactory>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

impl ProviderRegistry {
    /// An empty registry.
    pub fn new(deps: ProviderRegistryDeps) -> Self {
        let events = EventBus::new();
        Self {
            events: events.clone(),
            inner: Arc::new(RegistryInner {
                deps,
                events,
                state: Mutex::new(RegistryState::default()),
            }),
        }
    }

    /// Registers a factory. Releasing (or dropping) the returned guard unregisters it and drops
    /// its cached connections; [`Release::detach`] keeps it registered for good.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`reason: alreadyRegistered`) when a factory with the same id is
    /// registered (a wiring defect; TS throws).
    pub fn register(&self, factory: Arc<dyn ProviderFactory>) -> Result<Release> {
        let id = factory.id().to_owned();
        {
            let mut s = self.inner.lock();
            if s.factories.iter().any(|f| f.id() == id) {
                return Err(duplicate(&id));
            }
            s.factories.push(Arc::clone(&factory));
        }
        self.inner
            .emit(&ProviderRegistryEvent::Registered { id: id.clone() });
        let weak: Weak<RegistryInner> = Arc::downgrade(&self.inner);
        Ok(Release::new(move || {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let dropped = {
                let mut s = inner.lock();
                let Some(pos) = s
                    .factories
                    .iter()
                    .position(|f| f.id() == id && same_factory(f, &factory))
                else {
                    return;
                };
                s.factories.remove(pos);
                let keys: Vec<String> = s
                    .connections
                    .iter()
                    .filter(|(_, c)| c.factory == id)
                    .map(|(k, _)| k.clone())
                    .collect();
                keys.iter()
                    .filter_map(|k| s.connections.remove(k))
                    .collect::<Vec<_>>()
            };
            drop(dropped);
            inner.emit(&ProviderRegistryEvent::Unregistered { id });
        }))
    }

    /// Registered factories in registration order.
    pub fn factories(&self) -> Vec<Arc<dyn ProviderFactory>> {
        self.inner.lock().factories.clone()
    }

    /// The factory with `id`.
    pub fn factory(&self, id: &str) -> Option<Arc<dyn ProviderFactory>> {
        self.inner
            .lock()
            .factories
            .iter()
            .find(|f| f.id() == id)
            .cloned()
    }

    /// Resolves a remote URL: the account (by host and owner) and its provider, or a provider
    /// that serves the host without configuration (anonymous).
    ///
    /// Returns `None` for local paths, unknown hosts and URLs that name no repository.
    pub fn resolve(
        &self,
        remote_url: &str,
        accounts: &[HostingAccount],
    ) -> Option<ProviderResolution> {
        let parsed = parse_remote_url(remote_url)?;
        let factories = self.factories();
        let registered = |id: &str| factories.iter().find(|f| f.id() == id).cloned();
        let known: Vec<HostingAccount> = accounts
            .iter()
            .filter(|a| registered(&a.provider_id).is_some())
            .cloned()
            .collect();
        // The owner decides between accounts, but parsing the owner needs the provider's
        // layout: try each provider that has an account on this host.
        let mut provider_ids: Vec<&str> = Vec::new();
        for a in known.iter().filter(|a| same_host(&a.host, &parsed.host)) {
            if !provider_ids.contains(&a.provider_id.as_str()) {
                provider_ids.push(&a.provider_id);
            }
        }
        let mut fallback: Option<ProviderResolution> = None;
        for id in provider_ids {
            let Some(factory) = registered(id) else {
                continue;
            };
            let Some(repo) = repo_id_with(Some(factory.as_ref()), &parsed) else {
                continue;
            };
            let Some(account) = match_account(&known, &repo.host, &repo.owner, Some(id)) else {
                continue;
            };
            let owner_rule =
                !account.owners.is_empty() && owner_matches(&account.owners, &repo.owner);
            let res = ProviderResolution {
                provider: self.connection(&factory, account),
                factory,
                account: Some(account.clone()),
                repo,
            };
            if owner_rule {
                return Some(res);
            }
            if fallback.is_none() {
                fallback = Some(res);
            }
        }
        if fallback.is_some() {
            return fallback;
        }
        for factory in factories {
            if !factory.matches(&parsed.host) {
                continue;
            }
            let Some(repo) = repo_id_with(Some(factory.as_ref()), &parsed) else {
                continue;
            };
            let provider = self.anonymous_of(&factory, &parsed.host, None);
            return Some(ProviderResolution {
                factory,
                account: None,
                repo,
                provider,
            });
        }
        None
    }

    /// The provider for a remote URL (see [`resolve`](Self::resolve); TS `for`).
    pub fn provider_for(
        &self,
        remote_url: &str,
        accounts: &[HostingAccount],
    ) -> Option<Arc<dyn HostingProviderPort>> {
        self.resolve(remote_url, accounts).map(|r| r.provider)
    }

    /// The cached connection of `account`; `None` when its provider is not registered.
    pub fn for_account(&self, account: &HostingAccount) -> Option<Arc<dyn HostingProviderPort>> {
        let factory = self.factory(&account.provider_id)?;
        Some(self.connection(&factory, account))
    }

    /// An anonymous connection to `host` (public data only).
    pub fn anonymous(
        &self,
        provider_id: &str,
        host: &str,
        base_url: Option<&str>,
    ) -> Option<Arc<dyn HostingProviderPort>> {
        let factory = self.factory(provider_id)?;
        Some(self.anonymous_of(&factory, host, base_url))
    }

    /// A one-off connection with an explicit token, for verifying a token before the account
    /// exists. Not cached; behind the host's circuit breaker like every connection.
    pub fn with_token(
        &self,
        provider_id: &str,
        host: &str,
        base_url: Option<&str>,
        token: Secret,
    ) -> Option<Arc<dyn HostingProviderPort>> {
        let factory = self.factory(provider_id)?;
        Some(self.build(
            &factory,
            &normalize_host(host),
            base_url,
            Arc::new(FixedToken(Some(token))),
        ))
    }

    /// Drops the cached connection of an account (after removal or a token change).
    pub fn forget(&self, account_id: &str) {
        let dropped = self
            .inner
            .lock()
            .connections
            .remove(&format!("account\n{account_id}"));
        drop(dropped);
    }

    /// The circuit breaker of `provider_id` on `host`.
    pub fn breaker(&self, provider_id: &str, host: &str) -> Arc<CircuitBreaker> {
        let host = normalize_host(host);
        let key = format!("{provider_id}\n{host}");
        let mut s = self.inner.lock();
        if let Some((b, _)) = s.breakers.get(&key) {
            return Arc::clone(b);
        }
        let breaker = Arc::new(CircuitBreaker::new(
            format!("{provider_id}:{host}"),
            Arc::clone(&self.inner.deps.clock),
            &self.inner.deps.breaker.clone().unwrap_or_default(),
        ));
        let weak = Arc::downgrade(&self.inner);
        let forward = breaker.events.on(move |e| {
            if let Some(inner) = weak.upgrade() {
                inner.emit(&ProviderRegistryEvent::Circuit(e.clone()));
            }
        });
        s.breakers.insert(key, (Arc::clone(&breaker), forward));
        breaker
    }

    /// Drops every cached connection and listener. Idempotent.
    pub fn dispose(&self) {
        let (connections, breakers) = {
            let mut s = self.inner.lock();
            (
                std::mem::take(&mut s.connections),
                std::mem::take(&mut s.breakers),
            )
        };
        drop(connections);
        for (b, forward) in breakers.into_values() {
            drop(forward);
            b.events.clear();
        }
        self.events.clear();
    }

    fn connection(
        &self,
        factory: &Arc<dyn ProviderFactory>,
        account: &HostingAccount,
    ) -> Arc<dyn HostingProviderPort> {
        let key = format!("account\n{}", account.id);
        if let Some(c) = self.inner.lock().connections.get(&key) {
            return Arc::clone(&c.port);
        }
        let token = Arc::new(AccountToken {
            source: Arc::clone(&self.inner.deps.token),
            account: account.clone(),
        });
        let port = self.build(factory, &account.host, account.base_url.as_deref(), token);
        self.cache(key, factory.id(), port)
    }

    fn anonymous_of(
        &self,
        factory: &Arc<dyn ProviderFactory>,
        host: &str,
        base_url: Option<&str>,
    ) -> Arc<dyn HostingProviderPort> {
        let h = normalize_host(host);
        let key = format!(
            "anon\n{}\n{h}\n{}",
            factory.id(),
            base_url.unwrap_or_default()
        );
        if let Some(c) = self.inner.lock().connections.get(&key) {
            return Arc::clone(&c.port);
        }
        let port = self.build(factory, &h, base_url, Arc::new(FixedToken(None)));
        self.cache(key, factory.id(), port)
    }

    /// Caches `port` under `key`, unless a concurrent caller cached one first (that one wins,
    /// so every caller gets the same connection).
    fn cache(
        &self,
        key: String,
        factory: &str,
        port: Arc<dyn HostingProviderPort>,
    ) -> Arc<dyn HostingProviderPort> {
        let mut s = self.inner.lock();
        let entry = s.connections.entry(key).or_insert_with(|| Connection {
            factory: factory.to_owned(),
            port,
        });
        Arc::clone(&entry.port)
    }

    fn build(
        &self,
        factory: &Arc<dyn ProviderFactory>,
        host: &str,
        base_url: Option<&str>,
        token: Arc<dyn TokenSource>,
    ) -> Arc<dyn HostingProviderPort> {
        let ctx = ProviderContext {
            http: Arc::clone(&self.inner.deps.http),
            clock: Arc::clone(&self.inner.deps.clock),
            host: host.to_owned(),
            base_url: base_url.map(str::to_owned),
            token,
        };
        // The factory is plug-in code: it runs outside the registry's lock.
        let port = factory.create(ctx);
        with_circuit_breaker(port, self.breaker(factory.id(), host))
    }
}

fn duplicate(id: &str) -> AppError {
    integration_error(
        ErrorCode::PreconditionFailed,
        "integration.provider.duplicate",
        "A hosting provider named {id} is already registered.",
    )
    .with_detail("id", id)
    .with_detail("reason", "alreadyRegistered")
}
