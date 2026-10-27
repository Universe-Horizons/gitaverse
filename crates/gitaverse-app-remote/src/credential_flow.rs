//! `CredentialRequestFlow`: turns askpass prompts of running git commands into
//! `credential.requested` events and waits, bounded in time, for the host's `respond(...)`
//! (Observer; F-080, F-081 passphrases and host keys). Port of `remote/credential-flow.ts`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, EventBus, Release, Resolver, Result,
    Secret, deferred,
};
use gitaverse_ports::{
    AskpassHandler, AskpassKind, AskpassRequest, ClockPort, CredentialStorePort,
};
use serde::{Deserialize, Serialize};

use crate::support::{has_control, js_len, remote_error};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_USERNAME_LENGTH: usize = 1024;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A prompt waiting for the host's answer (plain data; texts are redacted by the bridge).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRequestEvent {
    /// Identifies the prompt in [`CredentialRequestFlow::respond`].
    pub request_id: String,
    /// What was asked for.
    pub kind: AskpassKind,
    /// The prompt as git or ssh printed it (redacted).
    pub prompt: String,
    /// The URL of a user-name or password prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The user name of a password prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The key file of a passphrase prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    /// What asked: `fetch`, `pull`, `push`, `clone`, `lsRemote`, ...
    pub operation: String,
    /// The repository, when the operation runs in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    /// `ClockPort::now()` in milliseconds after which the prompt is declined.
    pub expires_at: u64,
}

/// Whether an answer serves later prompts too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialRemember {
    /// Kept in memory for later operations on the same host (or key) until `forget*`, a failed
    /// authentication or `dispose()`.
    Session,
    /// This operation only (TS absent or `'never'`).
    #[default]
    Never,
}

/// An answer to a prompt (TS `CredentialResponse`).
#[derive(Clone, PartialEq, Eq)]
pub enum CredentialResponse {
    /// User name / password / passphrase / other prompts. Answering the user-name prompt with
    /// both fields answers the following password prompt of the same host without asking again.
    Credentials {
        /// The user name.
        username: Option<String>,
        /// The password, token or passphrase.
        password: Option<Secret>,
        /// Whether the answer serves later operations.
        remember: CredentialRemember,
    },
    /// Host key confirmation.
    HostKey {
        /// Whether the host key is accepted.
        accept: bool,
    },
}

impl CredentialResponse {
    /// A user name and password, remembered for this operation only.
    pub fn login(username: impl Into<String>, password: Secret) -> Self {
        Self::Credentials {
            username: Some(username.into()),
            password: Some(password),
            remember: CredentialRemember::Never,
        }
    }

    /// A password (or passphrase) alone, remembered for this operation only.
    pub fn password(password: Secret) -> Self {
        Self::Credentials {
            username: None,
            password: Some(password),
            remember: CredentialRemember::Never,
        }
    }

    /// This answer, remembered for the session.
    #[must_use]
    pub fn remembered(self) -> Self {
        match self {
            Self::Credentials {
                username, password, ..
            } => Self::Credentials {
                username,
                password,
                remember: CredentialRemember::Session,
            },
            other @ Self::HostKey { .. } => other,
        }
    }
}

impl fmt::Debug for CredentialResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Credentials {
                username,
                password,
                remember,
            } => f
                .debug_struct("Credentials")
                .field("username", username)
                .field("password", password)
                .field("remember", remember)
                .finish(),
            Self::HostKey { accept } => f.debug_struct("HostKey").field("accept", accept).finish(),
        }
    }
}

/// How a request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialOutcome {
    /// The host answered.
    Answered,
    /// The host declined (`respond(id, None)`).
    Declined,
    /// Nobody answered in time.
    TimedOut,
    /// The operation was cancelled or the flow disposed.
    Cancelled,
}

/// Events of [`CredentialRequestFlow::events`] (TS `CredentialFlowEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialFlowEvent {
    /// `credential.requested`.
    Requested(CredentialRequestEvent),
    /// `credential.resolved`.
    Resolved {
        /// The request.
        request_id: String,
        /// How it ended.
        outcome: CredentialOutcome,
    },
}

impl CredentialFlowEvent {
    /// The TS event name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Requested(_) => "credential.requested",
            Self::Resolved { .. } => "credential.resolved",
        }
    }
}

/// Dependencies of [`CredentialRequestFlow`].
#[derive(Clone)]
pub struct CredentialRequestFlowDeps {
    /// Timers and the request ids' time part.
    pub clock: Arc<dyn ClockPort>,
    /// Erased by `forget_all` (F-080 "Forget All Credentials").
    pub store: Option<Arc<dyn CredentialStorePort>>,
    /// How long a prompt waits for `respond` (default 2 minutes).
    pub timeout: Option<Duration>,
}

impl fmt::Debug for CredentialRequestFlowDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialRequestFlowDeps")
            .field("store", &self.store.is_some())
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// Where a prompt comes from (attached to its event).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CredentialContext {
    /// `fetch`, `pull`, `push`, `clone`, `lsRemote`, ...
    pub operation: String,
    /// The repository.
    pub repo_id: Option<String>,
}

#[derive(Clone, Default)]
struct Cached {
    username: Option<String>,
    password: Option<Secret>,
}

struct Pending {
    event: CredentialRequestEvent,
    resolver: Resolver<Option<CredentialResponse>>,
    releases: Vec<Release>,
}

#[derive(Default)]
struct FlowState {
    /// Oldest first.
    pending: Vec<Pending>,
    session: BTreeMap<String, Cached>,
    seq: u64,
    disposed: bool,
}

struct FlowInner {
    deps: CredentialRequestFlowDeps,
    state: Mutex<FlowState>,
    events: EventBus<CredentialFlowEvent>,
}

/// Relays credential prompts to the host.
///
/// - [`scope`](Self::scope) gives the askpass handler for one operation (services pass it to
///   `AskpassStarterPort::start`); each prompt emits `credential.requested` and waits for
///   [`respond`](Self::respond), at most the timeout, then declines (git fails with
///   `AuthFailed`). The bridge's token (operation cancelled) declines at once.
/// - Answers flagged [`CredentialRemember::Session`] answer later prompts of the same host or
///   key file.
/// - Secrets live only in memory, inside `Secret` values; events carry no secret.
///
/// Cloning shares the flow.
#[derive(Clone)]
pub struct CredentialRequestFlow {
    inner: Arc<FlowInner>,
    /// `credential.requested` / `credential.resolved`.
    pub events: EventBus<CredentialFlowEvent>,
}

impl fmt::Debug for CredentialRequestFlow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialRequestFlow")
            .field("pending", &lock(&self.inner.state).pending.len())
            .finish_non_exhaustive()
    }
}

/// A user name as askpass answers it.
///
/// User names are not secrets: like TS (which brands them without registering), they are
/// wrapped without registration, so redaction does not start masking them everywhere.
fn user_name(name: &str) -> Secret {
    Secret::unregistered(name)
}

/// ssh's answer to a host-key confirmation (not registered, see [`user_name`]).
fn host_key_accepted() -> Secret {
    Secret::unregistered("yes")
}

/// Cache key of a prompt: host (and user name) for credentials, the key file for passphrases.
fn key_of(r: &AskpassRequest) -> Option<String> {
    match r.kind {
        AskpassKind::Passphrase => r.key_path.as_ref().map(|k| format!("key:{k}")),
        AskpassKind::Username | AskpassKind::Password => r
            .host
            .as_ref()
            .map(|h| format!("host:{}", h.to_lowercase())),
        AskpassKind::HostKey | AskpassKind::Other => None,
    }
}

/// `n` in base 36 (TS `toString(36)`).
fn base36(mut n: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[usize::try_from(n % 36).unwrap_or(0)]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl FlowInner {
    /// Settles the pending request `id` (no-op when it already settled).
    fn settle(&self, id: &str, response: Option<CredentialResponse>, outcome: CredentialOutcome) {
        let taken = {
            let mut state = lock(&self.state);
            let i = state.pending.iter().position(|p| p.event.request_id == id);
            i.map(|i| state.pending.remove(i))
        };
        let Some(p) = taken else {
            return;
        };
        drop(p.releases);
        p.resolver.resolve(response);
        self.emit(&CredentialFlowEvent::Resolved {
            request_id: id.to_owned(),
            outcome,
        });
    }

    fn emit(&self, event: &CredentialFlowEvent) {
        // Listener boundary (rust-coding-standards.md §5.6): a panicking listener is a defect
        // of the listener; the prompt still waits for
        // `respond` or the timeout, so nothing here depends on the listener having run.
        if catch_unwind(AssertUnwindSafe(|| self.events.emit(event))).is_err() {
            tracing::error!(event = event.name(), "credential flow listener threw");
        }
    }

    async fn ask(
        self: &Arc<Self>,
        request: &AskpassRequest,
        context: &CredentialContext,
        cancel: &CancellationToken,
    ) -> Option<CredentialResponse> {
        let timeout = self.deps.timeout.unwrap_or(DEFAULT_TIMEOUT);
        let now = millis(self.deps.clock.now());
        let (resolver, answer) = deferred();
        let event = {
            let mut state = lock(&self.state);
            state.seq += 1;
            let event = CredentialRequestEvent {
                request_id: format!("cred-{}-{}", base36(now), base36(state.seq)),
                kind: request.kind,
                prompt: request.prompt.clone(),
                url: request.url.clone(),
                host: request.host.clone(),
                username: request.username.clone(),
                key_path: request.key_path.clone(),
                operation: context.operation.clone(),
                repo_id: context.repo_id.clone(),
                expires_at: now.saturating_add(millis(timeout)),
            };
            state.pending.push(Pending {
                event: event.clone(),
                resolver,
                releases: Vec::new(),
            });
            event
        };
        let id = event.request_id.clone();
        let weak: Weak<Self> = Arc::downgrade(self);
        let timer = {
            let (weak, id) = (weak.clone(), id.clone());
            self.deps.clock.set_timeout(
                timeout,
                Box::new(move || {
                    if let Some(inner) = weak.upgrade() {
                        inner.settle(&id, None, CredentialOutcome::TimedOut);
                    }
                }),
            )
        };
        // An already-cancelled token settles synchronously here; then nobody is asked.
        let on_cancel = {
            let id = id.clone();
            cancel.on_cancel(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.settle(&id, None, CredentialOutcome::Cancelled);
                }
            })
        };
        let unused = {
            let mut state = lock(&self.state);
            match state.pending.iter_mut().find(|p| p.event.request_id == id) {
                Some(p) => {
                    p.releases.push(timer);
                    p.releases.push(on_cancel);
                    None
                }
                None => Some((timer, on_cancel)),
            }
        };
        let still_pending = unused.is_none();
        drop(unused);
        if still_pending {
            self.emit(&CredentialFlowEvent::Requested(event));
        }
        answer.await.flatten()
    }
}

/// A handler bound to one operation, with the hooks the services call when it ends. Dropping it
/// (or [`release`](Self::release)) declines its later prompts.
pub struct CredentialScope {
    handler: AskpassHandler,
    scope: Arc<ScopeState>,
    flow: Arc<FlowInner>,
}

impl fmt::Debug for CredentialScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialScope")
            .field("released", &self.scope.released.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct ScopeState {
    released: AtomicBool,
    used: Mutex<HashSet<String>>,
    local: Mutex<HashMap<String, Cached>>,
}

impl CredentialScope {
    /// The askpass handler of this operation.
    pub fn handler(&self) -> AskpassHandler {
        Arc::clone(&self.handler)
    }

    /// The operation failed to authenticate: drops what this scope answered from the session
    /// cache.
    pub fn auth_failed(&self) {
        let used: Vec<String> = lock(&self.scope.used).iter().cloned().collect();
        let mut state = lock(&self.flow.state);
        for k in used {
            state.session.remove(&k);
        }
    }

    /// Declines later prompts of this scope and forgets its operation-local answers.
    pub fn release(&self) {
        self.scope.released.store(true, Ordering::SeqCst);
        lock(&self.scope.local).clear();
    }
}

impl Drop for CredentialScope {
    fn drop(&mut self) {
        self.release();
    }
}

fn from_cache(request: &AskpassRequest, cached: Option<&Cached>) -> Option<Secret> {
    let cached = cached?;
    if request.kind == AskpassKind::Username {
        return cached.username.as_deref().map(user_name);
    }
    // A password prompt for another user than the remembered one must ask again.
    if request.kind == AskpassKind::Password
        && let (Some(asked), Some(remembered)) = (&request.username, &cached.username)
        && asked != remembered
    {
        return None;
    }
    cached.password.clone()
}

async fn answer(
    flow: Arc<FlowInner>,
    scope: Arc<ScopeState>,
    request: AskpassRequest,
    context: CredentialContext,
    cancel: CancellationToken,
) -> Option<Secret> {
    let key = key_of(&request);
    let from = key.as_ref().and_then(|k| {
        let local = lock(&scope.local).get(k).cloned();
        let remembered = local
            .is_none()
            .then(|| lock(&flow.state).session.get(k).cloned());
        from_cache(&request, local.or(remembered.flatten()).as_ref())
    });
    if let Some(secret) = from {
        if let Some(k) = &key
            && lock(&flow.state).session.contains_key(k)
        {
            lock(&scope.used).insert(k.clone());
        }
        return Some(secret);
    }
    let response = flow.ask(&request, &context, &cancel).await?;
    let (username, password, remember) = match response {
        CredentialResponse::HostKey { accept } => {
            return accept.then(host_key_accepted);
        }
        CredentialResponse::Credentials {
            username,
            password,
            remember,
        } => (username, password, remember),
    };
    if let Some(k) = key {
        let entry = Cached {
            username: username.clone(),
            password: password.clone(),
        };
        lock(&scope.local).insert(k.clone(), entry.clone());
        if remember == CredentialRemember::Session {
            lock(&flow.state).session.insert(k.clone(), entry);
            lock(&scope.used).insert(k);
        }
    }
    if request.kind == AskpassKind::Username {
        return username.as_deref().map(user_name);
    }
    password
}

impl CredentialRequestFlow {
    /// A flow over `deps`.
    pub fn new(deps: CredentialRequestFlowDeps) -> Self {
        let events = EventBus::new();
        Self {
            inner: Arc::new(FlowInner {
                deps,
                state: Mutex::new(FlowState::default()),
                events: events.clone(),
            }),
            events,
        }
    }

    /// Prompts waiting for an answer, oldest first.
    pub fn pending(&self) -> Vec<CredentialRequestEvent> {
        lock(&self.inner.state)
            .pending
            .iter()
            .map(|p| p.event.clone())
            .collect()
    }

    /// Hosts and key files with remembered answers (no secrets), sorted.
    pub fn remembered(&self) -> Vec<String> {
        lock(&self.inner.state).session.keys().cloned().collect()
    }

    /// Answers a pending prompt (`None` declines it).
    ///
    /// # Errors
    ///
    /// `NotFound` when the request is unknown, already answered or timed out;
    /// `InvalidArgument` when the answer does not fit the prompt (the request stays pending).
    pub fn respond(&self, request_id: &str, response: Option<CredentialResponse>) -> Result<()> {
        let kind = lock(&self.inner.state)
            .pending
            .iter()
            .find(|p| p.event.request_id == request_id)
            .map(|p| p.event.kind);
        let Some(kind) = kind else {
            return Err(remote_error(
                ErrorCode::NotFound,
                "remote.credential.unknownRequest",
                "This credential request is no longer waiting for an answer.",
            )
            .with_detail("requestId", request_id));
        };
        if let Some(r) = &response
            && let Some(invalid) = validate(kind, r)
        {
            return Err(invalid);
        }
        let outcome = if response.is_none() {
            CredentialOutcome::Declined
        } else {
            CredentialOutcome::Answered
        };
        self.inner.settle(request_id, response, outcome);
        Ok(())
    }

    /// A handler for one operation; drop (or release) it when the operation ends.
    pub fn scope(&self, context: CredentialContext) -> CredentialScope {
        let scope = Arc::new(ScopeState::default());
        let flow = Arc::clone(&self.inner);
        let handler: AskpassHandler = {
            let (scope, flow) = (Arc::clone(&scope), Arc::clone(&flow));
            Arc::new(move |request: AskpassRequest, cancel: CancellationToken| {
                let (scope, flow, context) =
                    (Arc::clone(&scope), Arc::clone(&flow), context.clone());
                Box::pin(async move {
                    if scope.released.load(Ordering::SeqCst) || lock(&flow.state).disposed {
                        return Ok(None);
                    }
                    Ok(answer(flow, scope, request, context, cancel).await)
                })
            })
        };
        CredentialScope {
            handler,
            scope,
            flow,
        }
    }

    /// Forgets remembered answers of `host` (or of every host and key when `None`).
    pub fn forget_session(&self, host: Option<&str>) {
        let mut state = lock(&self.inner.state);
        match host {
            None => state.session.clear(),
            Some(h) => {
                state.session.remove(&format!("host:{}", h.to_lowercase()));
            }
        }
    }

    /// Forgets everything: remembered answers here and, when a store is configured, every
    /// credential it approved (`CredentialStorePort::forget_all`).
    ///
    /// # Errors
    ///
    /// The store's error.
    pub async fn forget_all(&self, opts: &CallOptions) -> Result<()> {
        lock(&self.inner.state).session.clear();
        match &self.inner.deps.store {
            None => Ok(()),
            Some(store) => store.forget_all(opts).await,
        }
    }

    /// Declines every pending prompt and forgets everything in memory. Idempotent.
    pub fn dispose(&self) {
        let ids: Vec<String> = {
            let mut state = lock(&self.inner.state);
            state.disposed = true;
            state.session.clear();
            state
                .pending
                .iter()
                .map(|p| p.event.request_id.clone())
                .collect()
        };
        for id in ids {
            self.inner.settle(&id, None, CredentialOutcome::Cancelled);
        }
    }
}

fn validate(kind: AskpassKind, r: &CredentialResponse) -> Option<AppError> {
    let bad = |why: &str| {
        remote_error(
            ErrorCode::InvalidArgument,
            "remote.credential.invalidAnswer",
            "This answer does not fit the prompt.",
        )
        .with_detail("kind", kind_name(kind))
        .with_detail("why", why)
    };
    let (username, password) = match (kind, r) {
        (AskpassKind::HostKey, CredentialResponse::HostKey { .. }) => return None,
        (AskpassKind::HostKey, CredentialResponse::Credentials { .. }) => {
            return Some(bad("expectedAccept"));
        }
        (_, CredentialResponse::HostKey { .. }) => return Some(bad("unexpectedAccept")),
        (
            _,
            CredentialResponse::Credentials {
                username, password, ..
            },
        ) => (username, password),
    };
    if let Some(u) = username
        && (js_len(u) > MAX_USERNAME_LENGTH || has_control(u))
    {
        return Some(bad("username"));
    }
    if let Some(p) = password
        && p.expose().contains(['\r', '\n', '\0'])
    {
        return Some(bad("password"));
    }
    if kind == AskpassKind::Username && username.is_none() {
        return Some(bad("missingUsername"));
    }
    if kind != AskpassKind::Username && password.is_none() {
        return Some(bad("missingPassword"));
    }
    None
}

fn kind_name(kind: AskpassKind) -> &'static str {
    match kind {
        AskpassKind::Username => "username",
        AskpassKind::Password => "password",
        AskpassKind::Passphrase => "passphrase",
        AskpassKind::HostKey => "hostKey",
        AskpassKind::Other => "other",
    }
}

#[cfg(test)]
#[path = "credential_flow_tests.rs"]
mod tests;
