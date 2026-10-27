//! `OAuthService` (port of `integrations/oauth.ts`): connects hosting accounts with OAuth 2 in
//! the system browser (Strategy per flow): the authorization-code flow with PKCE over a
//! loopback redirect (RFC 7636, RFC 8252 §7.3) and the device authorization flow (RFC 8628).
//! Tokens go straight into `AccountService::connect`; they never appear in events, errors or
//! logs.
//!
//! A started flow never spawns (rust-coding-standards.md §13.2): [`OAuthFlow::result`] is the
//! flow itself, a `Send + 'static` future the host awaits (or spawns). While nobody polls it,
//! the flow does not progress; its deadline and cancellation still apply when it is polled.

use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures_lite::FutureExt as _;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, Result, Secret,
    SecretRegistry, deferred,
};
use gitaverse_ports::{
    ClockPort, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse, LoopbackCallback,
    LoopbackListener, LoopbackListenerPort, LoopbackOutcome, LoopbackPage, OAuthEndpoints,
    SecureRandomPort,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::accounts::{AccountConnector, ConnectAccountRequest, OAuthTokenSet, TokenRefresher};
use crate::registry::{AccountAuth, HostingAccount, ProviderRegistry};
use crate::sha256::sha256;
use crate::support::{
    base64url, emit_logged, form_decode, form_encode, integration_error, is_js_space, millis,
    normalize_host,
};

/// The registered OAuth application for a provider and host (from the host's configuration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClient {
    /// The client id.
    pub client_id: String,
    /// Only for providers that require it even with PKCE; treated as a secret.
    pub client_secret: Option<Secret>,
}

/// Looks up the OAuth application for `(provider_id, host)`; `None`: none configured.
pub type OAuthClientSource = Arc<dyn Fn(&str, &str) -> Option<OAuthClient> + Send + Sync>;

/// Which flow to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OAuthFlowKind {
    /// Authorization code with PKCE over a loopback redirect.
    Pkce,
    /// Device authorization (a code the user enters).
    Device,
}

/// Input of [`OAuthService::start`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OAuthStartRequest {
    /// The provider's factory id.
    pub provider_id: String,
    /// Default: the provider's first default host.
    pub host: Option<String>,
    /// API/web base URL of a self-hosted instance.
    pub base_url: Option<String>,
    /// `None` (TS `auto`): PKCE when a loopback listener exists, else the device flow.
    pub flow: Option<OAuthFlowKind>,
    /// Owner preferences of the new account.
    pub owners: Option<Vec<String>>,
    /// Make the new account the host's default.
    pub make_default: Option<bool>,
}

/// What the host shows while a flow runs (opening `authorize_url` / showing the user code).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OAuthFlowInfo {
    /// The browser flow.
    Pkce {
        /// Correlates the events of the flow.
        flow_id: String,
        /// The provider.
        provider_id: String,
        /// The host.
        host: String,
        /// Open in the system browser.
        authorize_url: String,
        /// Milliseconds since the epoch.
        expires_at: u64,
    },
    /// The device flow.
    Device {
        /// Correlates the events of the flow.
        flow_id: String,
        /// The provider.
        provider_id: String,
        /// The host.
        host: String,
        /// The code the user enters.
        user_code: String,
        /// Where the user enters it.
        verification_uri: String,
        /// The verification page with the code filled in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verification_uri_complete: Option<String>,
        /// Milliseconds since the epoch.
        expires_at: u64,
    },
}

impl OAuthFlowInfo {
    /// The flow id.
    pub fn flow_id(&self) -> &str {
        match self {
            Self::Pkce { flow_id, .. } | Self::Device { flow_id, .. } => flow_id,
        }
    }

    /// The flow's kind.
    pub fn kind(&self) -> OAuthFlowKind {
        match self {
            Self::Pkce { .. } => OAuthFlowKind::Pkce,
            Self::Device { .. } => OAuthFlowKind::Device,
        }
    }

    /// The host.
    pub fn host(&self) -> &str {
        match self {
            Self::Pkce { host, .. } | Self::Device { host, .. } => host,
        }
    }

    /// When the flow times out (milliseconds since the epoch).
    pub fn expires_at(&self) -> u64 {
        match self {
            Self::Pkce { expires_at, .. } | Self::Device { expires_at, .. } => *expires_at,
        }
    }
}

/// A running flow. [`result`](Self::result) settles once; [`cancel`](Self::cancel) ends it
/// with `Cancelled`.
pub struct OAuthFlow {
    info: OAuthFlowInfo,
    cancel: CancellationToken,
    run: BoxFuture<'static, Result<HostingAccount>>,
}

impl fmt::Debug for OAuthFlow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthFlow")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl OAuthFlow {
    /// What the host shows.
    pub fn info(&self) -> &OAuthFlowInfo {
        &self.info
    }

    /// Ends the flow with `Cancelled`.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// The flow: resolves with the connected account. Dropping it unfinished abandons the
    /// flow (its listener closes, it leaves [`OAuthService::active`], no event is emitted).
    ///
    /// # Errors
    ///
    /// `AuthFailed` (`reason: denied | stateMismatch | oauthError`), `Timeout`, `Cancelled`,
    /// `ParseError`, `Io`, `Internal` (a defect inside the flow), or the account service's
    /// errors.
    pub fn result(self) -> BoxFuture<'static, Result<HostingAccount>> {
        self.run
    }
}

/// Events of [`OAuthService`] (F-102 connect dialogs; correlated by `flow_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthEvent {
    /// `oauth.started`.
    Started {
        /// The flow.
        info: OAuthFlowInfo,
    },
    /// `oauth.completed`.
    Completed {
        /// The flow.
        flow_id: String,
        /// The connected account.
        account_id: String,
    },
    /// `oauth.failed`.
    Failed {
        /// The flow.
        flow_id: String,
        /// The error code.
        code: ErrorCode,
        /// The error's `details.reason`, when it has one.
        reason: Option<String>,
    },
}

impl OAuthEvent {
    /// The TS event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Started { .. } => "oauth.started",
            Self::Completed { .. } => "oauth.completed",
            Self::Failed { .. } => "oauth.failed",
        }
    }
}

/// Dependencies of [`OAuthService`] (TS `logger` is dropped: the service logs through
/// `tracing`).
#[derive(Clone)]
pub struct OAuthServiceDeps {
    /// Token and device endpoints.
    pub http: Arc<dyn HttpClientPort>,
    /// Deadlines and polling.
    pub clock: Arc<dyn ClockPort>,
    /// PKCE verifiers, `state` and flow ids.
    pub random: Arc<dyn SecureRandomPort>,
    /// Factories (OAuth endpoints).
    pub registry: ProviderRegistry,
    /// Connects the account at the end of a flow.
    pub accounts: Arc<dyn AccountConnector>,
    /// OAuth applications per provider and host.
    pub clients: OAuthClientSource,
    /// `None`: only the device flow is available.
    pub loopback: Option<Arc<dyn LoopbackListenerPort>>,
    /// How long the browser flow may take (default 5 minutes).
    pub timeout: Option<Duration>,
    /// Redirect path (default `/callback`).
    pub redirect_path: Option<String>,
}

impl fmt::Debug for OAuthServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthServiceDeps")
            .field("loopback", &self.loopback.is_some())
            .field("timeout", &self.timeout)
            .field("redirect_path", &self.redirect_path)
            .finish_non_exhaustive()
    }
}

/// PKCE verifier and S256 challenge (RFC 7636 §4.1–4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkcePair {
    /// The verifier (43 base64url characters).
    pub verifier: String,
    /// `BASE64URL(SHA256(verifier))`.
    pub challenge: String,
}

/// Builds a PKCE pair from 32 random bytes (a 43-character verifier).
///
/// # Errors
///
/// The random source's error.
pub fn create_pkce(random: &dyn SecureRandomPort) -> Result<PkcePair> {
    let verifier = base64url(&random.bytes(32)?);
    let challenge = pkce_challenge(&verifier);
    Ok(PkcePair {
        verifier,
        challenge,
    })
}

/// `BASE64URL(SHA256(ASCII(verifier)))`.
pub fn pkce_challenge(verifier: &str) -> String {
    base64url(&sha256(verifier.as_bytes()))
}

/// Constant-time string comparison over UTF-16 code units (the `state` check must not leak a
/// prefix by timing).
pub fn safe_equal(a: &str, b: &str) -> bool {
    let a: Vec<u16> = a.encode_utf16().collect();
    let b: Vec<u16> = b.encode_utf16().collect();
    let mut diff = u32::from(a.len() != b.len());
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= u32::from(x ^ y);
    }
    diff == 0
}

/// Appends query parameters to a URL that may already have some (a fragment is dropped).
pub fn with_query(url: &str, params: &[(&str, &str)]) -> String {
    let base = url.find('#').map_or(url, |hash| &url[..hash]);
    let sep = if base.contains('?') {
        if base.ends_with('?') || base.ends_with('&') {
            ""
        } else {
            "&"
        }
    } else {
        "?"
    };
    format!("{base}{sep}{}", form_encode(params))
}

/// Waits `delay` on the injected clock.
///
/// # Errors
///
/// `Cancelled` / `Timeout` (the token's reason) when `cancel` fires first.
pub(crate) async fn sleep(
    clock: &dyn ClockPort,
    delay: Duration,
    cancel: &CancellationToken,
) -> Result<()> {
    cancel.check()?;
    let (resolver, fired) = deferred::<()>();
    let timer = clock.set_timeout(
        delay,
        Box::new(move || {
            resolver.resolve(());
        }),
    );
    let r = async {
        fired.await;
        Ok(())
    }
    .or(async { Err(cancel.cancelled().await) })
    .await;
    drop(timer);
    r
}

/// Wrong-`state` requests tolerated before the flow fails (they are answered and ignored).
const MAX_STRAY_CALLBACKS: u32 = 5;
/// Consecutive transient failures while polling the device flow before it gives up.
const MAX_POLL_FAILURES: u32 = 5;
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const MAX_TOKEN_RESPONSE_BYTES: u64 = 64 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_mins(5);

type Fields = Map<String, Value>;

fn str_field(fields: &Fields, k: &str) -> Option<String> {
    match fields.get(k) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// JavaScript `Number(text)` for the strings OAuth servers send (decimal, exponent, `0x`).
fn js_number(text: &str) -> f64 {
    let t = text.trim_matches(is_js_space);
    if t.is_empty() {
        return 0.0;
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).map_or(f64::NAN, |v| {
            #[expect(clippy::cast_precision_loss, reason = "JS numbers are doubles")]
            let v = v as f64;
            v
        });
    }
    if t.chars()
        .any(|c| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E'))
    {
        // `Infinity` is finite-checked away anyway; `inf`, `nan` are not JS numbers.
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

fn num_field(fields: &Fields, k: &str) -> Option<f64> {
    let n = match fields.get(k) {
        Some(Value::Number(n)) => n.as_f64()?,
        Some(Value::String(s)) => js_number(s),
        _ => return None,
    };
    (n.is_finite() && n >= 0.0).then_some(n)
}

fn secs(n: f64) -> Duration {
    Duration::try_from_secs_f64(n).unwrap_or(Duration::MAX)
}

/// `^[\w.%+-]+=`: a form-encoded body.
fn looks_form_encoded(text: &str) -> bool {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '%' | '+' | '-')))
        .unwrap_or(text.len());
    end > 0 && text[end..].starts_with('=')
}

fn decode_answer(res: &HttpResponse) -> Result<Fields> {
    let text = String::from_utf8_lossy(&res.body);
    let text = text.trim_matches(is_js_space);
    let content_type = res
        .headers
        .get("content-type")
        .map(String::as_str)
        .unwrap_or_default();
    if content_type.contains("json") || text.starts_with('{') {
        if let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(text) {
            return Ok(fields);
        }
    } else if content_type.contains("x-www-form-urlencoded") || looks_form_encoded(text) {
        return Ok(form_decode(text)
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect());
    }
    Err(integration_error(
        ErrorCode::ParseError,
        "integration.oauth.badResponse",
        "The sign-in server sent an unreadable answer.",
    )
    .with_detail("status", u32::from(res.status)))
}

fn oauth_error(code: &str, description: Option<&str>) -> AppError {
    let e = integration_error(
        ErrorCode::AuthFailed,
        "integration.oauth.refused",
        "The sign-in was refused ({error}).",
    )
    .with_detail(
        "reason",
        if code == "access_denied" {
            "denied"
        } else {
            "oauthError"
        },
    )
    .with_detail("oauthError", code);
    match description {
        Some(d) => e.with_detail("description", d),
        None => e,
    }
}

fn error_of(fields: &Fields) -> Option<AppError> {
    let e = str_field(fields, "error")?;
    Some(oauth_error(
        &e,
        str_field(fields, "error_description").as_deref(),
    ))
}

fn token_set(fields: &Fields, now: u64, requested: &[String]) -> Result<OAuthTokenSet> {
    let Some(access) = str_field(fields, "access_token") else {
        return Err(integration_error(
            ErrorCode::ParseError,
            "integration.oauth.noToken",
            "The sign-in server sent no token.",
        ));
    };
    let expires_in = num_field(fields, "expires_in").filter(|n| *n != 0.0);
    let scopes = match str_field(fields, "scope") {
        None => requested.to_vec(),
        Some(scope) => scope
            .split(|c: char| c == ',' || is_js_space(c))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    };
    Ok(OAuthTokenSet {
        access_token: Secret::new(access),
        refresh_token: str_field(fields, "refresh_token").map(Secret::new),
        expires_at: expires_in.map(|n| now.saturating_add(millis(secs(n)))),
        scopes,
    })
}

fn unsupported(flow: &str, provider_id: &str) -> AppError {
    integration_error(
        ErrorCode::Unsupported,
        "integration.oauth.unsupported",
        "Sign-in in the browser is not available for {provider}; use a token.",
    )
    .with_detail("reason", flow)
    .with_detail("provider", provider_id)
}

fn fail(cb: &dyn LoopbackCallback, message: &str) {
    cb.respond(LoopbackPage {
        outcome: LoopbackOutcome::Failure,
        message: message.to_owned(),
    });
}

#[derive(Clone)]
struct ResolvedClient {
    provider_id: String,
    host: String,
    base_url: Option<String>,
    endpoints: OAuthEndpoints,
    client: OAuthClient,
}

impl ResolvedClient {
    fn scope(&self) -> String {
        self.endpoints
            .scopes
            .join(self.endpoints.scope_separator.as_deref().unwrap_or(" "))
    }

    /// `client_id` and, when configured, `client_secret` after `fields`.
    fn with_client<'a>(&'a self, fields: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut all = fields.to_vec();
        all.push(("client_id", &self.client.client_id));
        if let Some(s) = &self.client.client_secret {
            all.push(("client_secret", s.expose()));
        }
        all
    }
}

struct FlowEntry {
    info: OAuthFlowInfo,
    cancel: CancellationToken,
}

struct OAuthInner {
    deps: OAuthServiceDeps,
    events: EventBus<OAuthEvent>,
    flows: Mutex<Vec<FlowEntry>>,
}

impl OAuthInner {
    fn flows(&self) -> MutexGuard<'_, Vec<FlowEntry>> {
        self.flows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> u64 {
        millis(self.deps.clock.now())
    }

    fn emit(&self, event: &OAuthEvent) {
        emit_logged(&self.events, event, "oauth listener failed");
    }
}

/// Removes a flow from the active list when its future ends or is dropped.
struct FlowSlot {
    inner: Weak<OAuthInner>,
    flow_id: String,
}

impl Drop for FlowSlot {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            inner.flows().retain(|f| f.info.flow_id() != self.flow_id);
        }
    }
}

/// OAuth sign-in flows (PKCE loopback and device flow) and token refresh. Clones share the
/// service.
#[derive(Clone)]
pub struct OAuthService {
    /// `oauth.started`, `oauth.completed`, `oauth.failed`.
    pub events: EventBus<OAuthEvent>,
    inner: Arc<OAuthInner>,
}

impl fmt::Debug for OAuthService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthService")
            .field("active", &self.inner.flows().len())
            .finish_non_exhaustive()
    }
}

impl OAuthService {
    /// The service over `deps`.
    pub fn new(deps: OAuthServiceDeps) -> Self {
        let events = EventBus::new();
        Self {
            events: events.clone(),
            inner: Arc::new(OAuthInner {
                deps,
                events,
                flows: Mutex::new(Vec::new()),
            }),
        }
    }

    /// A refresher that does not keep this service alive (for the account service, which
    /// this service depends on).
    pub(crate) fn weak_refresher(&self) -> Arc<dyn TokenRefresher> {
        Arc::new(WeakOAuth(Arc::downgrade(&self.inner)))
    }

    /// The flows still running, oldest first.
    pub fn active(&self) -> Vec<OAuthFlowInfo> {
        self.inner.flows().iter().map(|f| f.info.clone()).collect()
    }

    /// Cancels a running flow; false when it is unknown or finished.
    pub fn cancel(&self, flow_id: &str) -> bool {
        let token = self
            .inner
            .flows()
            .iter()
            .find(|f| f.info.flow_id() == flow_id)
            .map(|f| f.cancel.clone());
        token.is_some_and(|t| {
            t.cancel();
            true
        })
    }

    /// Cancels every running flow. Idempotent.
    pub fn dispose(&self) {
        let tokens: Vec<CancellationToken> = self
            .inner
            .flows()
            .iter()
            .map(|f| f.cancel.clone())
            .collect();
        for t in tokens {
            t.cancel();
        }
    }

    /// Starts a flow. The returned flow's [`result`](OAuthFlow::result) resolves with the
    /// connected account.
    ///
    /// # Errors
    ///
    /// `NotFound` (unknown provider), `InvalidArgument` (no host), `Unsupported` (no OAuth for
    /// the provider or host, no client configured, or the requested flow is unavailable),
    /// `Io` (no loopback port, device authorization request failed), `AuthFailed`,
    /// `ParseError`, `Cancelled` / `Timeout` from `o`.
    pub async fn start(&self, req: &OAuthStartRequest, o: &CallOptions) -> Result<OAuthFlow> {
        o.cancel.check()?;
        let c = self.resolve(
            &req.provider_id,
            req.host.as_deref(),
            req.base_url.as_deref(),
        )?;
        let can_pkce = self.inner.deps.loopback.is_some() && c.endpoints.pkce != Some(false);
        let can_device = c.endpoints.device_authorization_url.is_some();
        let kind = match req.flow {
            None | Some(OAuthFlowKind::Pkce) if can_pkce => OAuthFlowKind::Pkce,
            None | Some(OAuthFlowKind::Device) if can_device => OAuthFlowKind::Device,
            None => return Err(unsupported("noFlow", &req.provider_id)),
            Some(OAuthFlowKind::Pkce) => return Err(unsupported("pkce", &req.provider_id)),
            Some(OAuthFlowKind::Device) => return Err(unsupported("device", &req.provider_id)),
        };
        let flow_id = base64url(&self.inner.deps.random.bytes(12)?);
        let r = match kind {
            OAuthFlowKind::Pkce => self.start_pkce(&flow_id, c, req, o).await,
            OAuthFlowKind::Device => self.start_device(&flow_id, c, req, o).await,
        };
        if let Err(e) = &r {
            self.inner.emit(&OAuthEvent::Failed {
                flow_id,
                code: e.code(),
                reason: None,
            });
        }
        r
    }

    /// Exchanges a refresh token (RFC 6749 §6); the account service calls this when a token
    /// expires.
    ///
    /// # Errors
    ///
    /// `AuthFailed` (refresh token refused), `NotFound`, `Unsupported`, `Io`, `ParseError`.
    pub async fn refresh(
        &self,
        account: &HostingAccount,
        refresh_token: &Secret,
        o: &CallOptions,
    ) -> Result<OAuthTokenSet> {
        let c = self.resolve(
            &account.provider_id,
            Some(&account.host),
            account.base_url.as_deref(),
        )?;
        let fields = post(
            &self.inner,
            &c.endpoints.token_url,
            &c.with_client(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token.expose()),
            ]),
            o,
        )
        .await?;
        if let Some(e) = error_of(&fields) {
            return Err(e);
        }
        token_set(&fields, self.inner.now(), &account.scopes)
    }

    fn resolve(
        &self,
        provider_id: &str,
        raw_host: Option<&str>,
        base_url: Option<&str>,
    ) -> Result<ResolvedClient> {
        let deps = &self.inner.deps;
        let Some(factory) = deps.registry.factory(provider_id) else {
            return Err(integration_error(
                ErrorCode::NotFound,
                "integration.provider.unknown",
                "Unknown hosting provider {id}.",
            )
            .with_detail("id", provider_id));
        };
        let Some(h) = raw_host
            .map(str::to_owned)
            .or_else(|| factory.default_hosts().first().cloned())
        else {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.account.hostRequired",
                "Enter the server address.",
            ));
        };
        let host = normalize_host(&h);
        let Some(endpoints) = factory.oauth(&host, base_url) else {
            return Err(unsupported("noOAuth", provider_id));
        };
        let Some(client) = (deps.clients)(provider_id, &host).filter(|c| !c.client_id.is_empty())
        else {
            return Err(unsupported("noClient", provider_id));
        };
        Ok(ResolvedClient {
            provider_id: provider_id.to_owned(),
            host,
            base_url: base_url.map(str::to_owned),
            endpoints,
            client,
        })
    }

    async fn start_pkce(
        &self,
        flow_id: &str,
        c: ResolvedClient,
        req: &OAuthStartRequest,
        o: &CallOptions,
    ) -> Result<OAuthFlow> {
        let deps = &self.inner.deps;
        let Some(loopback) = &deps.loopback else {
            return Err(unsupported("pkce", &c.provider_id));
        };
        let listener = loopback
            .listen(deps.redirect_path.as_deref().unwrap_or("/callback"), o)
            .await?;
        let pkce = create_pkce(&*deps.random)?;
        SecretRegistry::global().register(&pkce.verifier);
        let state = base64url(&deps.random.bytes(24)?);
        let timeout = deps.timeout.unwrap_or(DEFAULT_TIMEOUT);
        let scope = c.scope();
        let authorize_url = with_query(
            &c.endpoints.authorize_url,
            &[
                ("response_type", "code"),
                ("client_id", &c.client.client_id),
                ("redirect_uri", listener.redirect_uri()),
                ("scope", &scope),
                ("state", &state),
                ("code_challenge", &pkce.challenge),
                ("code_challenge_method", "S256"),
            ],
        );
        let info = OAuthFlowInfo::Pkce {
            flow_id: flow_id.to_owned(),
            provider_id: c.provider_id.clone(),
            host: c.host.clone(),
            authorize_url,
            expires_at: self.inner.now().saturating_add(millis(timeout)),
        };
        let inner = Arc::clone(&self.inner);
        let req = req.clone();
        Ok(self.run(info, timeout, move |cancel| {
            Box::pin(async move {
                await_redirect(
                    &inner,
                    &*listener,
                    &state,
                    &pkce.verifier,
                    &c,
                    &req,
                    &cancel,
                )
                .await
            })
        }))
    }

    async fn start_device(
        &self,
        flow_id: &str,
        c: ResolvedClient,
        req: &OAuthStartRequest,
        o: &CallOptions,
    ) -> Result<OAuthFlow> {
        let Some(url) = c.endpoints.device_authorization_url.clone() else {
            return Err(unsupported("device", &c.provider_id));
        };
        let scope = c.scope();
        let f = post(
            &self.inner,
            &url,
            &[("client_id", &c.client.client_id), ("scope", &scope)],
            o,
        )
        .await?;
        if let Some(e) = error_of(&f) {
            return Err(e);
        }
        let device_code = str_field(&f, "device_code");
        let user_code = str_field(&f, "user_code");
        let verification_uri =
            str_field(&f, "verification_uri").or_else(|| str_field(&f, "verification_url"));
        let (Some(device_code), Some(user_code), Some(verification_uri)) =
            (device_code, user_code, verification_uri)
        else {
            return Err(integration_error(
                ErrorCode::ParseError,
                "integration.oauth.badDeviceAnswer",
                "The sign-in server sent an incomplete answer.",
            ));
        };
        SecretRegistry::global().register(&device_code);
        let expires_in = secs(num_field(&f, "expires_in").unwrap_or(900.0));
        let interval = secs(num_field(&f, "interval").unwrap_or(5.0).max(1.0));
        let info = OAuthFlowInfo::Device {
            flow_id: flow_id.to_owned(),
            provider_id: c.provider_id.clone(),
            host: c.host.clone(),
            user_code,
            verification_uri,
            verification_uri_complete: str_field(&f, "verification_uri_complete"),
            expires_at: self.inner.now().saturating_add(millis(expires_in)),
        };
        let inner = Arc::clone(&self.inner);
        let req = req.clone();
        Ok(self.run(info, expires_in, move |cancel| {
            Box::pin(async move { poll(&inner, &c, &req, &device_code, interval, &cancel).await })
        }))
    }

    fn run(
        &self,
        info: OAuthFlowInfo,
        timeout: Duration,
        body: impl FnOnce(CancellationToken) -> BoxFuture<'static, Result<HostingAccount>>,
    ) -> OAuthFlow {
        let cancel = CancellationToken::new();
        let deadline = CancellationToken::with_timeout(&*self.inner.deps.clock, timeout);
        let linked = CancellationToken::linked(&[&cancel, &deadline]);
        let body = body(linked.token().clone());
        let flow_id = info.flow_id().to_owned();
        self.inner.flows().push(FlowEntry {
            info: info.clone(),
            cancel: cancel.clone(),
        });
        self.inner.emit(&OAuthEvent::Started { info: info.clone() });
        let slot = FlowSlot {
            inner: Arc::downgrade(&self.inner),
            flow_id: flow_id.clone(),
        };
        let inner = Arc::clone(&self.inner);
        let run = Box::pin(async move {
            // Unit-of-work boundary (rust-coding-standards.md §5.6): a panicking flow ends as
            // this flow's `Internal` failure, and its slot, deadline and events still settle.
            let r = AssertUnwindSafe(body)
                .catch_unwind()
                .await
                .unwrap_or_else(|_| {
                    tracing::error!("oauth flow failed");
                    Err(integration_error(
                        ErrorCode::Internal,
                        "integration.oauth.internal",
                        "The sign-in failed unexpectedly.",
                    ))
                });
            drop(slot);
            drop(deadline);
            drop(linked);
            match &r {
                Ok(account) => inner.emit(&OAuthEvent::Completed {
                    flow_id,
                    account_id: account.id.clone(),
                }),
                Err(e) => inner.emit(&OAuthEvent::Failed {
                    flow_id,
                    code: e.code(),
                    reason: e
                        .details()
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                }),
            }
            r
        });
        OAuthFlow { info, cancel, run }
    }
}

async fn await_redirect(
    inner: &OAuthInner,
    listener: &dyn LoopbackListener,
    state: &str,
    verifier: &str,
    c: &ResolvedClient,
    req: &OAuthStartRequest,
    cancel: &CancellationToken,
) -> Result<HostingAccount> {
    let o = CallOptions::with_cancel(cancel.clone());
    let mut stray = 0;
    loop {
        let cb = listener.next(&o).await?;
        let query = cb.query();
        if !query.get("state").is_some_and(|got| safe_equal(got, state)) {
            fail(
                &*cb,
                "This sign-in link is not valid. Start again from Gitaverse.",
            );
            stray += 1;
            if stray >= MAX_STRAY_CALLBACKS {
                return Err(integration_error(
                    ErrorCode::AuthFailed,
                    "integration.oauth.stateMismatch",
                    "The sign-in could not be verified.",
                )
                .with_detail("reason", "stateMismatch"));
            }
            continue;
        }
        if let Some(e) = query.get("error") {
            fail(
                &*cb,
                "The sign-in was not completed. You can close this window.",
            );
            return Err(oauth_error(
                e,
                query.get("error_description").map(String::as_str),
            ));
        }
        let Some(code) = query.get("code").filter(|c| !c.is_empty()).cloned() else {
            fail(
                &*cb,
                "The sign-in answer was incomplete. Start again from Gitaverse.",
            );
            return Err(integration_error(
                ErrorCode::ParseError,
                "integration.oauth.noCode",
                "The sign-in answer had no code.",
            ));
        };
        SecretRegistry::global().register(&code);
        let tokens = exchange(
            inner,
            c,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", listener.redirect_uri()),
                ("code_verifier", verifier),
            ],
            &o,
        )
        .await;
        let tokens = match tokens {
            Ok(t) => t,
            Err(e) => {
                fail(
                    &*cb,
                    "The sign-in failed. You can close this window and try again.",
                );
                return Err(e);
            }
        };
        let account = connect(inner, c, req, tokens, &o).await;
        if account.is_ok() {
            cb.respond(LoopbackPage {
                outcome: LoopbackOutcome::Success,
                message: "Signed in. You can close this window and return to Gitaverse.".to_owned(),
            });
        } else {
            fail(
                &*cb,
                "The account could not be connected. You can close this window.",
            );
        }
        return account;
    }
}

async fn poll(
    inner: &OAuthInner,
    c: &ResolvedClient,
    req: &OAuthStartRequest,
    device_code: &str,
    interval: Duration,
    cancel: &CancellationToken,
) -> Result<HostingAccount> {
    let o = CallOptions::with_cancel(cancel.clone());
    let mut interval = interval;
    let mut failures = 0;
    loop {
        sleep(&*inner.deps.clock, interval, cancel).await?;
        let answer = post(
            inner,
            &c.endpoints.token_url,
            &c.with_client(&[("grant_type", DEVICE_GRANT), ("device_code", device_code)]),
            &o,
        )
        .await;
        let f = match answer {
            Ok(f) => f,
            Err(e) => {
                if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
                    || !e.is_retryable()
                {
                    return Err(e);
                }
                failures += 1;
                if failures >= MAX_POLL_FAILURES {
                    return Err(e);
                }
                continue;
            }
        };
        failures = 0;
        match str_field(&f, "error").as_deref() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                // RFC 8628 §3.5: add 5 seconds to the interval for this and all later
                // requests.
                interval += Duration::from_secs(5);
                continue;
            }
            Some("expired_token") => {
                return Err(integration_error(
                    ErrorCode::Timeout,
                    "integration.oauth.expired",
                    "The sign-in code expired; start again.",
                )
                .with_detail("reason", "expired")
                .retryable(false));
            }
            Some(e) => {
                return Err(oauth_error(
                    e,
                    str_field(&f, "error_description").as_deref(),
                ));
            }
            None => {}
        }
        let tokens = token_set(&f, inner.now(), &c.endpoints.scopes)?;
        return connect(inner, c, req, tokens, &o).await;
    }
}

async fn exchange(
    inner: &OAuthInner,
    c: &ResolvedClient,
    fields: &[(&str, &str)],
    o: &CallOptions,
) -> Result<OAuthTokenSet> {
    let answer = post(inner, &c.endpoints.token_url, &c.with_client(fields), o).await?;
    if let Some(e) = error_of(&answer) {
        return Err(e);
    }
    token_set(&answer, inner.now(), &c.endpoints.scopes)
}

async fn connect(
    inner: &OAuthInner,
    c: &ResolvedClient,
    req: &OAuthStartRequest,
    t: OAuthTokenSet,
    o: &CallOptions,
) -> Result<HostingAccount> {
    let request = ConnectAccountRequest {
        host: Some(c.host.clone()),
        base_url: c.base_url.clone(),
        auth: Some(AccountAuth::Oauth),
        refresh_token: t.refresh_token,
        expires_at: t.expires_at,
        scopes: Some(t.scopes),
        owners: req.owners.clone(),
        make_default: req.make_default,
        ..ConnectAccountRequest::new(c.provider_id.clone(), t.access_token)
    };
    inner.deps.accounts.connect(&request, o).await
}

/// POSTs a form to an OAuth endpoint; 4xx answers carry OAuth errors and are decoded.
async fn post(
    inner: &OAuthInner,
    url: &str,
    fields: &[(&str, &str)],
    o: &CallOptions,
) -> Result<Fields> {
    let mut request = HttpRequest::new(HttpMethod::Post, url);
    request
        .headers
        .insert("accept".to_owned(), "application/json".into());
    request.headers.insert(
        "content-type".to_owned(),
        "application/x-www-form-urlencoded".into(),
    );
    request.body = Some(HttpBody::Text(form_encode(fields)));
    request.max_response_bytes = Some(MAX_TOKEN_RESPONSE_BYTES);
    let res = inner.deps.http.request(&request, o).await?;
    if res.status >= 500 || res.status == 429 {
        let e = integration_error(
            ErrorCode::Io,
            "integration.oauth.serverError",
            "The sign-in server is unavailable ({status}).",
        )
        .with_detail("status", u32::from(res.status))
        .retryable(true);
        return Err(if res.status == 429 {
            e.with_detail("reason", "rateLimited")
        } else {
            e
        });
    }
    let fields = decode_answer(&res)?;
    if res.status >= 400 && str_field(&fields, "error").is_none() {
        return Err(integration_error(
            ErrorCode::AuthFailed,
            "integration.oauth.httpError",
            "The sign-in server refused the request ({status}).",
        )
        .with_detail("status", u32::from(res.status)));
    }
    Ok(fields)
}

impl TokenRefresher for OAuthService {
    fn refresh<'a>(
        &'a self,
        account: &'a HostingAccount,
        refresh_token: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OAuthTokenSet>> {
        Box::pin(OAuthService::refresh(self, account, refresh_token, opts))
    }
}

/// The OAuth service seen from the account service: a weak handle (the OAuth service holds the
/// account service). A dropped service refreshes nothing (`Unsupported`).
struct WeakOAuth(Weak<OAuthInner>);

impl TokenRefresher for WeakOAuth {
    fn refresh<'a>(
        &'a self,
        account: &'a HostingAccount,
        refresh_token: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OAuthTokenSet>> {
        Box::pin(async move {
            let Some(inner) = self.0.upgrade() else {
                return Err(unsupported("disposed", &account.provider_id));
            };
            let service = OAuthService {
                events: inner.events.clone(),
                inner,
            };
            service.refresh(account, refresh_token, opts).await
        })
    }
}

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;
