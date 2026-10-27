//! `AccountService` (port of `integrations/accounts.ts`): hosting accounts, several per provider
//! and host (F-111). Account records (no secrets) live in the document store; tokens live in the
//! `CredentialStorePort` under `https://<login>@<host>/`, with OAuth refresh tokens and expiry in
//! the credential's `oauth_refresh_token` / `password_expiry_utc` attributes.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, EventBus, Result, Secret, SingleFlight,
};
use gitaverse_ports::{ClockPort, CredentialStorePort, DocumentStorePort, GitCredential};
use serde::{Deserialize, Serialize};

use crate::documents::{StoredDocument, load_document, update_document};
use crate::registry::{
    AccountAuth, AccountTokenSource, HostingAccount, ProviderRegistry, match_account,
};
use crate::support::{
    emit_logged, encode_uri_component, has_control_char, integration_error, is_js_space, js_len,
    js_trim, millis, normalize_host, same_text,
};

/// Name of the accounts document.
pub const ACCOUNTS_DOCUMENT_NAME: &str = "integrations/accounts";

/// Version of the accounts document (TS `version: 1`, a literal).
pub const ACCOUNTS_DOCUMENT_VERSION: u64 = 1;

/// The stored document: `{ version: 1, accounts: [...] }` (TS zod object, unknown top-level
/// keys stripped; each account `.strict()`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AccountsDoc {
    version: u64,
    accounts: Vec<HostingAccount>,
}

/// TS `z.string().url()` (the WHATWG URL parser accepts it): a scheme, `:`, and something
/// after it; a `scheme://` form needs a host.
fn looks_like_url(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    let scheme = &s[..colon];
    let mut b = scheme.bytes();
    if !b.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
    {
        return false;
    }
    let rest = &s[colon + 1..];
    if s.contains(char::is_whitespace) {
        return false;
    }
    match rest.strip_prefix("//") {
        Some(authority) => !authority
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .is_empty(),
        None => !rest.is_empty(),
    }
}

impl StoredDocument for AccountsDoc {
    fn empty() -> Self {
        Self {
            version: ACCOUNTS_DOCUMENT_VERSION,
            accounts: Vec::new(),
        }
    }

    fn validate(&self) -> Vec<String> {
        let mut issues = Vec::new();
        if self.version != ACCOUNTS_DOCUMENT_VERSION {
            issues.push(format!("version: expected {ACCOUNTS_DOCUMENT_VERSION}"));
        }
        for (i, a) in self.accounts.iter().enumerate() {
            for (field, value) in [
                ("id", &a.id),
                ("providerId", &a.provider_id),
                ("host", &a.host),
                ("login", &a.login),
            ] {
                if value.is_empty() {
                    issues.push(format!("accounts.{i}.{field}: must not be empty"));
                }
            }
            if a.base_url.as_deref().is_some_and(|u| !looks_like_url(u)) {
                issues.push(format!("accounts.{i}.baseUrl: invalid url"));
            }
        }
        issues
    }
}

/// Tokens an OAuth flow (or a refresh) produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthTokenSet {
    /// The access token.
    pub access_token: Secret,
    /// The refresh token.
    pub refresh_token: Option<Secret>,
    /// Milliseconds since the epoch; `None`: does not expire.
    pub expires_at: Option<u64>,
    /// Granted scopes.
    pub scopes: Vec<String>,
}

/// Refreshes an expired OAuth token (TS `TokenRefresher`, `OAuthService.refresh`).
pub trait TokenRefresher: Send + Sync {
    /// New tokens for `account` from `refresh_token`.
    ///
    /// # Errors
    ///
    /// `AuthFailed` when the refresh token is refused, and the transport's errors.
    fn refresh<'a>(
        &'a self,
        account: &'a HostingAccount,
        refresh_token: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OAuthTokenSet>>;
}

impl<F> TokenRefresher for F
where
    F: Fn(&HostingAccount, &Secret, &CallOptions) -> BoxFuture<'static, Result<OAuthTokenSet>>
        + Send
        + Sync,
{
    fn refresh<'a>(
        &'a self,
        account: &'a HostingAccount,
        refresh_token: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OAuthTokenSet>> {
        self(account, refresh_token, opts)
    }
}

/// Input of [`AccountService::connect`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectAccountRequest {
    /// The provider's factory id.
    pub provider_id: String,
    /// Default: the provider's first default host (hosted service). Required for self-hosted
    /// providers.
    pub host: Option<String>,
    /// API/web base URL of a self-hosted instance (`https://ghe.example.com/api/v3`).
    pub base_url: Option<String>,
    /// The token to verify and store.
    pub token: Secret,
    /// How it was obtained (default `Pat`, or the previous account's).
    pub auth: Option<AccountAuth>,
    /// OAuth refresh token.
    pub refresh_token: Option<Secret>,
    /// Milliseconds since the epoch.
    pub expires_at: Option<u64>,
    /// Granted scopes (default: the previous account's, else none).
    pub scopes: Option<Vec<String>>,
    /// Owner preferences (default: the previous account's, else none).
    pub owners: Option<Vec<String>>,
    /// Make this the host's default account.
    pub make_default: Option<bool>,
}

impl ConnectAccountRequest {
    /// A request for `provider_id` with `token` and every option unset.
    pub fn new(provider_id: impl Into<String>, token: Secret) -> Self {
        Self {
            provider_id: provider_id.into(),
            host: None,
            base_url: None,
            token,
            auth: None,
            refresh_token: None,
            expires_at: None,
            scopes: None,
            owners: None,
            make_default: None,
        }
    }
}

/// Input of [`AccountService::update`]; `None` fields stay.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountPatch {
    /// New owner preferences.
    pub owners: Option<Vec<String>>,
    /// New display name.
    pub display_name: Option<String>,
}

/// Events of [`AccountService`]. Payloads never carry tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountEvent {
    /// `account.connected`.
    Connected {
        /// The account.
        account: HostingAccount,
    },
    /// `account.updated`.
    Updated {
        /// The account.
        account: HostingAccount,
    },
    /// `account.disconnected`.
    Disconnected {
        /// The account id.
        id: String,
        /// Its provider.
        provider_id: String,
        /// Its host.
        host: String,
    },
}

impl AccountEvent {
    /// The TS event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Connected { .. } => "account.connected",
            Self::Updated { .. } => "account.updated",
            Self::Disconnected { .. } => "account.disconnected",
        }
    }
}

/// Dependencies of [`AccountService`] (TS `logger` is dropped: the service logs through
/// `tracing`).
#[derive(Clone)]
pub struct AccountServiceDeps {
    /// Holds the accounts document.
    pub store: Arc<dyn DocumentStorePort>,
    /// Token storage (the host's secure store or the git credential helpers).
    pub tokens: Arc<dyn CredentialStorePort>,
    /// Verifies tokens and owns the connections.
    pub registry: ProviderRegistry,
    /// `addedAt` and token expiry.
    pub clock: Arc<dyn ClockPort>,
    /// Refreshes expired OAuth tokens.
    pub refresher: Option<Arc<dyn TokenRefresher>>,
    /// Refresh this long before expiry (default 60 s).
    pub refresh_skew: Option<Duration>,
}

impl fmt::Debug for AccountServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountServiceDeps")
            .field("refresher", &self.refresher.is_some())
            .field("refresh_skew", &self.refresh_skew)
            .finish_non_exhaustive()
    }
}

/// `providerId:host:login`, lower case.
pub fn account_id(provider_id: &str, host: &str, login: &str) -> String {
    format!("{provider_id}:{}:{login}", normalize_host(host)).to_lowercase()
}

/// The credential-store URL of an account's token.
pub fn token_url(host: &str, login: &str) -> String {
    format!("https://{}@{host}/", encode_uri_component(login))
}

fn clean_owners(owners: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for raw in owners {
        let o = js_trim(raw).trim_matches('/');
        if o.is_empty() {
            continue;
        }
        if o.contains(is_js_space) || has_control_char(o) || js_len(o) > 255 {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.account.invalidOwner",
                "Invalid owner {owner}.",
            )
            .with_detail("owner", raw.as_str()));
        }
        if !out.iter().any(|x| same_text(x, o)) {
            out.push(o.to_owned());
        }
    }
    Ok(out)
}

/// `^(https?)://([^/?#@\s]+)(/[^?#\s]*)?$` (case-insensitive), at most 2048 characters.
fn valid_base_url(url: &str) -> bool {
    if js_len(url) > 2048 {
        return false;
    }
    let lower = url
        .get(..8)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let rest = if lower.starts_with("https://") {
        &url[8..]
    } else if lower.starts_with("http://") {
        &url[7..]
    } else {
        return false;
    };
    let host_end = rest.find('/').unwrap_or(rest.len());
    let (host, path) = rest.split_at(host_end);
    !host.is_empty()
        && !host.contains(['?', '#', '@'])
        && !host.contains(is_js_space)
        && !path.contains(['?', '#'])
        && !path.contains(is_js_space)
}

/// `^[\p{L}\p{N}._-]+(?::\d{1,5})?$` or `^\[[0-9a-f:.]+\](?::\d+)?$`.
fn valid_account_host(host: &str) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    let port_ok = |rest: &str, max: usize| {
        rest.is_empty()
            || rest.strip_prefix(':').is_some_and(|d| {
                !d.is_empty() && d.len() <= max && d.bytes().all(|b| b.is_ascii_digit())
            })
    };
    if let Some(inner) = host.strip_prefix('[') {
        let Some(close) = inner.find(']') else {
            return false;
        };
        let addr = &inner[..close];
        return !addr.is_empty()
            && addr
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            && port_ok(&inner[close + 1..], usize::MAX);
    }
    let end = host
        .find(|c: char| {
            !(matches!(
                c.general_category_group(),
                GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
            ) || matches!(c, '.' | '_' | '-'))
        })
        .unwrap_or(host.len());
    end > 0 && port_ok(&host[end..], 5)
}

fn not_found(id: &str) -> AppError {
    integration_error(
        ErrorCode::NotFound,
        "integration.account.notFound",
        "The account no longer exists.",
    )
    .with_detail("id", id)
}

fn expired(account: &HostingAccount) -> AppError {
    integration_error(
        ErrorCode::AuthFailed,
        "integration.account.tokenExpired",
        "The sign-in of {login} on {host} expired; reconnect the account.",
    )
    .with_detail("reason", "tokenExpired")
    .with_detail("login", account.login.as_str())
    .with_detail("host", account.host.as_str())
    .with_detail("accountId", account.id.as_str())
}

fn unknown_provider(id: Option<&str>) -> AppError {
    let e = integration_error(
        ErrorCode::NotFound,
        "integration.provider.unknown",
        "Unknown hosting provider {id}.",
    );
    match id {
        Some(id) => e.with_detail("id", id),
        None => e,
    }
}

fn credential(host: &str, login: &str) -> GitCredential {
    GitCredential {
        protocol: "https".to_owned(),
        host: host.to_owned(),
        username: Some(login.to_owned()),
        ..GitCredential::default()
    }
}

struct AccountInner {
    deps: AccountServiceDeps,
    events: EventBus<AccountEvent>,
    refresher: Mutex<Option<Arc<dyn TokenRefresher>>>,
    refreshing: SingleFlight<String, Option<Secret>>,
}

/// Hosting accounts and their tokens (F-111). Clones share the service.
#[derive(Clone)]
pub struct AccountService {
    /// `account.connected`, `account.updated`, `account.disconnected`.
    pub events: EventBus<AccountEvent>,
    inner: Arc<AccountInner>,
}

impl fmt::Debug for AccountService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountService").finish_non_exhaustive()
    }
}

impl AccountService {
    /// The service over `deps`.
    pub fn new(deps: AccountServiceDeps) -> Self {
        let events = EventBus::new();
        let refresher = deps.refresher.clone();
        Self {
            events: events.clone(),
            inner: Arc::new(AccountInner {
                deps,
                events,
                refresher: Mutex::new(refresher),
                refreshing: SingleFlight::new(),
            }),
        }
    }

    /// Sets the OAuth refresher (wiring: the OAuth service needs this service first).
    pub fn use_refresher(&self, refresher: Arc<dyn TokenRefresher>) {
        *self
            .inner
            .refresher
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(refresher);
    }

    /// A token source that does not keep this service alive (for the registry, which this
    /// service owns).
    pub(crate) fn weak_token_source(&self) -> Arc<dyn AccountTokenSource> {
        Arc::new(WeakAccounts(Arc::downgrade(&self.inner)))
    }

    /// Every account, oldest first.
    ///
    /// # Errors
    ///
    /// `ParseError` when the stored data is invalid, and the store's errors.
    pub async fn list(&self, o: &CallOptions) -> Result<Vec<HostingAccount>> {
        let loaded =
            load_document::<AccountsDoc>(&*self.inner.deps.store, ACCOUNTS_DOCUMENT_NAME, o)
                .await?;
        let mut accounts = loaded.value.accounts;
        accounts.sort_by_key(|a| a.added_at);
        Ok(accounts)
    }

    /// One account.
    ///
    /// # Errors
    ///
    /// `NotFound`, and the errors of [`list`](Self::list).
    pub async fn get(&self, id: &str, o: &CallOptions) -> Result<HostingAccount> {
        self.list(o)
            .await?
            .into_iter()
            .find(|a| a.id == id)
            .ok_or_else(|| not_found(id))
    }

    /// The account for a repository on `host` owned by `owner` (F-111).
    ///
    /// # Errors
    ///
    /// The errors of [`list`](Self::list).
    pub async fn match_owner(
        &self,
        host: &str,
        owner: &str,
        provider_id: Option<&str>,
        o: &CallOptions,
    ) -> Result<Option<HostingAccount>> {
        let all = self.list(o).await?;
        Ok(match_account(&all, host, owner, provider_id).cloned())
    }

    /// Verifies `req.token` (`current_user`), stores it and records the account; connecting
    /// the same login again replaces its token and keeps its settings. Nothing is stored when
    /// verification fails; when recording fails after the token was stored, the token is
    /// erased again.
    ///
    /// # Errors
    ///
    /// `NotFound` (unknown provider), `InvalidArgument` (no host for a self-hosted provider,
    /// bad base URL or owners, empty token), `AuthFailed` (token refused), the credential
    /// store's and the provider's errors.
    pub async fn connect(
        &self,
        req: &ConnectAccountRequest,
        o: &CallOptions,
    ) -> Result<HostingAccount> {
        let deps = &self.inner.deps;
        let factory = deps
            .registry
            .factory(&req.provider_id)
            .ok_or_else(|| unknown_provider(Some(&req.provider_id)))?;
        let raw_host = req
            .host
            .clone()
            .or_else(|| factory.default_hosts().first().cloned());
        let Some(raw_host) = raw_host.filter(|h| !js_trim(h).is_empty()) else {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.account.hostRequired",
                "Enter the server address.",
            ));
        };
        let host = normalize_host(&raw_host);
        if !valid_account_host(&host) {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.account.invalidHost",
                "Invalid server address.",
            ));
        }
        if req.base_url.as_deref().is_some_and(|u| !valid_base_url(u)) {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.account.invalidBaseUrl",
                "Invalid server URL.",
            ));
        }
        if req.token.expose().is_empty() {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.account.emptyToken",
                "Enter a token.",
            ));
        }
        let owners = clean_owners(req.owners.as_deref().unwrap_or_default())?;
        let conn = deps
            .registry
            .with_token(
                &req.provider_id,
                &host,
                req.base_url.as_deref(),
                req.token.clone(),
            )
            .ok_or_else(|| unknown_provider(None))?;
        let user = conn.current_user(o).await?;
        let login = user.login.clone();
        let cred = GitCredential {
            password: Some(req.token.clone()),
            password_expiry_utc: req
                .expires_at
                .map(|ms| i64::try_from(ms / 1000).unwrap_or(i64::MAX)),
            oauth_refresh_token: req.refresh_token.clone(),
            ..credential(&host, &login)
        };
        deps.tokens.approve(&cred, o).await?;
        let id = account_id(&req.provider_id, &host, &login);
        let now = millis(deps.clock.now());
        let written = self
            .update_doc(
                |mut doc| {
                    let prev = doc.accounts.iter().find(|a| a.id == id).cloned();
                    let host_has_default = doc
                        .accounts
                        .iter()
                        .any(|a| a.id != id && a.host == host && a.is_default);
                    let is_default = req.make_default == Some(true)
                        || prev.as_ref().map_or(!host_has_default, |p| p.is_default);
                    let account = HostingAccount {
                        id: id.clone(),
                        provider_id: req.provider_id.clone(),
                        host: host.clone(),
                        base_url: req
                            .base_url
                            .clone()
                            .or_else(|| prev.as_ref().and_then(|p| p.base_url.clone())),
                        login: login.clone(),
                        display_name: user.name.clone(),
                        avatar_url: user.avatar_url.clone(),
                        auth: req
                            .auth
                            .or_else(|| prev.as_ref().map(|p| p.auth))
                            .unwrap_or(AccountAuth::Pat),
                        scopes: req
                            .scopes
                            .clone()
                            .or_else(|| prev.as_ref().map(|p| p.scopes.clone()))
                            .unwrap_or_default(),
                        owners: if req.owners.is_some() {
                            owners.clone()
                        } else {
                            prev.as_ref().map(|p| p.owners.clone()).unwrap_or_default()
                        },
                        is_default,
                        added_at: prev.as_ref().map_or(now, |p| p.added_at),
                    };
                    doc.accounts.retain(|a| a.id != id);
                    for a in &mut doc.accounts {
                        if is_default && a.host == host && a.is_default {
                            a.is_default = false;
                        }
                    }
                    doc.accounts.push(account.clone());
                    Ok((doc, account))
                },
                o,
            )
            .await;
        let account = match written {
            Ok(account) => account,
            Err(e) => {
                let undo = deps
                    .tokens
                    .reject(&credential(&host, &login), &CallOptions::default())
                    .await;
                if let Err(u) = undo {
                    tracing::warn!(code = %u.code(), "token rollback failed");
                }
                return Err(e);
            }
        };
        deps.registry.forget(&id);
        self.emit(&AccountEvent::Connected {
            account: account.clone(),
        });
        Ok(account)
    }

    /// Changes owner preferences or the display name.
    ///
    /// # Errors
    ///
    /// `NotFound`, `InvalidArgument` (owners), and the store's errors.
    pub async fn update(
        &self,
        id: &str,
        patch: &AccountPatch,
        o: &CallOptions,
    ) -> Result<HostingAccount> {
        let owners = patch.owners.as_deref().map(clean_owners).transpose()?;
        let account = self
            .update_doc(
                |mut doc| {
                    let slot = doc
                        .accounts
                        .iter_mut()
                        .find(|a| a.id == id)
                        .ok_or_else(|| not_found(id))?;
                    if let Some(owners) = &owners {
                        slot.owners.clone_from(owners);
                    }
                    if let Some(name) = &patch.display_name {
                        slot.display_name = Some(name.clone());
                    }
                    let account = slot.clone();
                    Ok((doc, account))
                },
                o,
            )
            .await?;
        self.emit(&AccountEvent::Updated {
            account: account.clone(),
        });
        Ok(account)
    }

    /// Makes `id` the default account of its host.
    ///
    /// # Errors
    ///
    /// `NotFound`, and the store's errors.
    pub async fn set_default(&self, id: &str, o: &CallOptions) -> Result<HostingAccount> {
        let account = self
            .update_doc(
                |mut doc| {
                    let target = doc
                        .accounts
                        .iter()
                        .find(|a| a.id == id)
                        .cloned()
                        .ok_or_else(|| not_found(id))?;
                    for a in &mut doc.accounts {
                        if a.host == target.host {
                            a.is_default = a.id == id;
                        }
                    }
                    Ok((
                        doc,
                        HostingAccount {
                            is_default: true,
                            ..target
                        },
                    ))
                },
                o,
            )
            .await?;
        self.emit(&AccountEvent::Updated {
            account: account.clone(),
        });
        Ok(account)
    }

    /// Erases the token and removes the account; the next account on the host becomes its
    /// default. The record stays when the token cannot be erased (retry later).
    ///
    /// # Errors
    ///
    /// `NotFound`, the credential store's and the store's errors.
    pub async fn disconnect(&self, id: &str, o: &CallOptions) -> Result<()> {
        let a = self.get(id, o).await?;
        let deps = &self.inner.deps;
        deps.tokens
            .reject(&credential(&a.host, &a.login), o)
            .await?;
        self.update_doc(
            |mut doc| {
                let gone = doc.accounts.iter().position(|x| x.id == id);
                if let Some(pos) = gone {
                    let gone = doc.accounts.remove(pos);
                    if gone.is_default
                        && let Some(heir) = doc.accounts.iter_mut().find(|x| x.host == gone.host)
                    {
                        heir.is_default = true;
                    }
                }
                Ok((doc, ()))
            },
            o,
        )
        .await?;
        deps.registry.forget(id);
        self.emit(&AccountEvent::Disconnected {
            id: id.to_owned(),
            provider_id: a.provider_id,
            host: a.host,
        });
        Ok(())
    }

    /// The access token of `account`, refreshed first when it expires within the skew and a
    /// refresh token and refresher exist. Concurrent calls for one account share one lookup
    /// (and one refresh), which is cancelled only when every caller has cancelled.
    ///
    /// # Errors
    ///
    /// `AuthFailed` (`reason: tokenMissing | tokenExpired`), the credential store's errors, or
    /// the refresher's.
    pub async fn token(&self, account: &HostingAccount, o: &CallOptions) -> Result<Option<Secret>> {
        let inner = Arc::clone(&self.inner);
        let account = account.clone();
        self.inner
            .refreshing
            .run(account.id.clone(), o, move |cancel| async move {
                token_of(&inner, &account, &CallOptions::with_cancel(cancel)).await
            })
            .await
    }

    async fn update_doc<R>(
        &self,
        mutate: impl FnMut(AccountsDoc) -> Result<(AccountsDoc, R)>,
        o: &CallOptions,
    ) -> Result<R> {
        update_document(&*self.inner.deps.store, ACCOUNTS_DOCUMENT_NAME, mutate, o).await
    }

    fn emit(&self, event: &AccountEvent) {
        emit_logged(&self.inner.events, event, "account listener failed");
    }
}

async fn token_of(
    inner: &AccountInner,
    account: &HostingAccount,
    o: &CallOptions,
) -> Result<Option<Secret>> {
    let deps = &inner.deps;
    let filled = deps
        .tokens
        .fill(&token_url(&account.host, &account.login), o)
        .await?;
    let Some(cred) = filled else {
        return Err(missing(account));
    };
    let Some(password) = cred.password.clone().filter(|p| !p.expose().is_empty()) else {
        return Err(missing(account));
    };
    let Some(expiry) = cred.password_expiry_utc else {
        return Ok(Some(password));
    };
    let expiry_ms = u64::try_from(expiry).unwrap_or(0).saturating_mul(1000);
    let skew = deps.refresh_skew.map_or(60_000, millis);
    let now = millis(deps.clock.now());
    if now.saturating_add(skew) < expiry_ms {
        return Ok(Some(password));
    }
    let refresher = inner
        .refresher
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let (Some(refresh_token), Some(refresher)) = (cred.oauth_refresh_token.clone(), refresher)
    else {
        if now < expiry_ms {
            return Ok(Some(password));
        }
        return Err(expired(account));
    };
    let fresh = match refresher.refresh(account, &refresh_token, o).await {
        Ok(fresh) => fresh,
        Err(e) if e.code() == ErrorCode::AuthFailed => return Err(expired(account)),
        Err(e) => return Err(e),
    };
    let next = GitCredential {
        password: Some(fresh.access_token.clone()),
        password_expiry_utc: fresh
            .expires_at
            .map(|ms| i64::try_from(ms / 1000).unwrap_or(i64::MAX)),
        oauth_refresh_token: Some(fresh.refresh_token.clone().unwrap_or(refresh_token)),
        ..credential(&account.host, &account.login)
    };
    if let Err(e) = deps.tokens.approve(&next, o).await {
        // The new token works for this session even if it could not be persisted.
        tracing::warn!(code = %e.code(), "refreshed token not stored");
    }
    Ok(Some(fresh.access_token))
}

fn missing(account: &HostingAccount) -> AppError {
    integration_error(
        ErrorCode::AuthFailed,
        "integration.account.tokenMissing",
        "The token of {login} on {host} is missing; reconnect the account.",
    )
    .with_detail("reason", "tokenMissing")
    .with_detail("login", account.login.as_str())
    .with_detail("host", account.host.as_str())
    .with_detail("accountId", account.id.as_str())
}

impl AccountTokenSource for AccountService {
    fn token<'a>(
        &'a self,
        account: &'a HostingAccount,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(AccountService::token(self, account, opts))
    }
}

/// The account service seen from the registry it owns: a weak handle, so the two do not keep
/// each other alive. A dropped service has no tokens (anonymous).
struct WeakAccounts(std::sync::Weak<AccountInner>);

impl AccountTokenSource for WeakAccounts {
    fn token<'a>(
        &'a self,
        account: &'a HostingAccount,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async move {
            let Some(inner) = self.0.upgrade() else {
                return Ok(None);
            };
            let service = AccountService {
                events: inner.events.clone(),
                inner,
            };
            service.token(account, opts).await
        })
    }
}

/// Lists the connected accounts (TS `{ list(o) }` dependency of the matcher and the issue
/// service).
pub trait AccountLister: Send + Sync {
    /// Every account, oldest first.
    ///
    /// # Errors
    ///
    /// `ParseError` and the store's errors.
    fn list<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Vec<HostingAccount>>>;
}

impl AccountLister for AccountService {
    fn list<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Vec<HostingAccount>>> {
        Box::pin(AccountService::list(self, opts))
    }
}

/// Connects an account (TS `Pick<AccountService, 'connect'>`, the OAuth service's dependency).
pub trait AccountConnector: Send + Sync {
    /// See [`AccountService::connect`].
    ///
    /// # Errors
    ///
    /// See [`AccountService::connect`].
    fn connect<'a>(
        &'a self,
        req: &'a ConnectAccountRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>>;
}

impl AccountConnector for AccountService {
    fn connect<'a>(
        &'a self,
        req: &'a ConnectAccountRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostingAccount>> {
        Box::pin(AccountService::connect(self, req, opts))
    }
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
