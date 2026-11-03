//! [`FakeLanguageModel`] and [`InMemorySecretStore`]: the test doubles of the language-model
//! and secret-store ports ("Analyse with Claude", Rust additions). No test ever reaches the real
//! model or the OS keychain.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use event_listener::Event;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{
    BackendStatus, LanguageModelPort, ModelRequest, ModelResponse, ModelStopReason, ModelUsage,
    SecretBackend, SecretStorePort,
};

use crate::fault::ErrorLike;
use crate::internal::lock;

/// What one scripted `messages` call answers.
#[derive(Debug, Clone)]
pub enum ModelOutcome {
    /// This response.
    Response(ModelResponse),
    /// This failure.
    Error(ErrorLike),
}

impl ModelOutcome {
    /// A complete answer with `text`, served by `model`, with the given token counts.
    pub fn text(model: &str, text: impl Into<String>, usage: ModelUsage) -> Self {
        Self::Response(ModelResponse {
            id: "msg_fake".to_owned(),
            served_model: model.to_owned(),
            stop: ModelStopReason::EndTurn,
            text: text.into(),
            usage,
            reported_cost_micro_usd: None,
        })
    }

    /// An answer that stopped with `stop` (cut off, refused) and no usable text.
    pub fn stopped(model: &str, stop: ModelStopReason, usage: ModelUsage) -> Self {
        Self::Response(ModelResponse {
            id: "msg_fake".to_owned(),
            served_model: model.to_owned(),
            stop,
            text: String::new(),
            usage,
            reported_cost_micro_usd: None,
        })
    }

    /// `self` with a backend-reported cost (the Claude Code CLI's `total_cost_usd`).
    #[must_use]
    pub fn with_reported_cost(self, micro_usd: u64) -> Self {
        match self {
            Self::Response(mut r) => {
                r.reported_cost_micro_usd = Some(micro_usd);
                Self::Response(r)
            }
            other @ Self::Error(_) => other,
        }
    }
}

/// A gate that holds `messages` calls until it is opened (single-flight tests).
#[derive(Debug, Default)]
struct Gate {
    open: AtomicBool,
    event: Event,
}

#[derive(Debug, Default)]
struct State {
    script: VecDeque<ModelOutcome>,
    requests: Vec<ModelRequest>,
    counts: Vec<ModelRequest>,
    keys: Vec<String>,
    count_answer: Option<u64>,
    count_error: Option<ErrorLike>,
    status: Option<BackendStatus>,
    status_calls: usize,
}

/// A scripted language model.
///
/// `messages` answers the scripted outcomes in order; with none left it fails with `Internal`
/// (`testing.model.unscripted`), so a test that did not expect a call fails. `count_tokens`
/// answers [`set_count`](Self::set_count), or the prompt's bytes divided by 4. Every request is
/// recorded, with the key it was sent with.
#[derive(Debug, Default)]
pub struct FakeLanguageModel {
    state: Mutex<State>,
    gate: Arc<Gate>,
    held: AtomicBool,
    waiting: AtomicUsize,
}

impl FakeLanguageModel {
    /// A model with an empty script.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an outcome to the script.
    pub fn push(&self, outcome: ModelOutcome) {
        lock(&self.state).script.push_back(outcome);
    }

    /// Makes `count_tokens` answer `tokens`.
    pub fn set_count(&self, tokens: u64) {
        lock(&self.state).count_answer = Some(tokens);
    }

    /// Makes every `count_tokens` call fail with `error`.
    pub fn fail_count(&self, error: impl Into<ErrorLike>) {
        lock(&self.state).count_error = Some(error.into());
    }

    /// Makes `status` answer `status` (the default answers [`BackendStatus::NotLocal`]).
    pub fn set_status(&self, status: BackendStatus) {
        lock(&self.state).status = Some(status);
    }

    /// How many times `status` was asked.
    pub fn status_calls(&self) -> usize {
        lock(&self.state).status_calls
    }

    /// Holds `messages` calls until [`release`](Self::release).
    pub fn hold(&self) {
        self.held.store(true, Ordering::SeqCst);
    }

    /// Lets held and later calls through.
    pub fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
        self.gate.open.store(true, Ordering::SeqCst);
        self.gate.event.notify(usize::MAX);
    }

    /// Calls currently held at the gate.
    pub fn waiting(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }

    /// Every `messages` request, in order.
    pub fn requests(&self) -> Vec<ModelRequest> {
        lock(&self.state).requests.clone()
    }

    /// Every `count_tokens` request, in order.
    pub fn count_requests(&self) -> Vec<ModelRequest> {
        lock(&self.state).counts.clone()
    }

    /// The keys of every call (`messages` and `count_tokens`), in order.
    pub fn keys(&self) -> Vec<String> {
        lock(&self.state).keys.clone()
    }

    /// Calls of both methods.
    pub fn calls(&self) -> usize {
        let state = lock(&self.state);
        state.requests.len() + state.counts.len()
    }

    async fn pass_gate(&self) {
        if !self.held.load(Ordering::SeqCst) {
            return;
        }
        self.waiting.fetch_add(1, Ordering::SeqCst);
        loop {
            if self.gate.open.load(Ordering::SeqCst) {
                break;
            }
            let listener = self.gate.event.listen();
            if self.gate.open.load(Ordering::SeqCst) {
                break;
            }
            listener.await;
        }
        self.waiting.fetch_sub(1, Ordering::SeqCst);
    }
}

fn prompt_bytes(req: &ModelRequest) -> usize {
    req.system
        .iter()
        .chain(&req.user)
        .map(|b| b.text.len())
        .sum::<usize>()
        + req.output_schema.as_ref().map_or(0, |s| s.len())
}

impl LanguageModelPort for FakeLanguageModel {
    fn messages<'a>(
        &'a self,
        req: &'a ModelRequest,
        key: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ModelResponse>> {
        Box::pin(async move {
            {
                let mut state = lock(&self.state);
                state.requests.push(req.clone());
                state.keys.push(key.expose().to_owned());
            }
            opts.cancel.check()?;
            self.pass_gate().await;
            opts.cancel.check()?;
            let next = lock(&self.state).script.pop_front();
            match next {
                Some(ModelOutcome::Response(r)) => Ok(r),
                Some(ModelOutcome::Error(e)) => Err(e.into_error("model.messages")),
                None => Err(AppError::new(
                    ErrorCode::Internal,
                    Message::new(
                        "testing.model.unscripted",
                        "FakeLanguageModel: no scripted response for this request.",
                    ),
                )),
            }
        })
    }

    fn count_tokens<'a>(
        &'a self,
        req: &'a ModelRequest,
        key: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(async move {
            let mut state = lock(&self.state);
            state.counts.push(req.clone());
            state.keys.push(key.expose().to_owned());
            opts.cancel.check()?;
            if let Some(e) = state.count_error.clone() {
                return Err(e.into_error("model.countTokens"));
            }
            Ok(state
                .count_answer
                .unwrap_or_else(|| u64::try_from(prompt_bytes(req) / 4).unwrap_or(u64::MAX)))
        })
    }

    fn status<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<BackendStatus>> {
        Box::pin(async move {
            opts.cancel.check()?;
            let mut state = lock(&self.state);
            state.status_calls += 1;
            Ok(state.status.clone().unwrap_or(BackendStatus::NotLocal))
        })
    }
}

/// A secret store in memory, with a configurable backend. `set` and `delete` refuse with
/// `Unsupported` while the backend is unavailable, as the keychain adapter does.
#[derive(Debug)]
pub struct InMemorySecretStore {
    secrets: Mutex<HashMap<(String, String), Secret>>,
    backend: Mutex<SecretBackend>,
    probes: AtomicUsize,
}

impl Default for InMemorySecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemorySecretStore {
    /// An empty store whose backend is a keychain named "In-memory keychain".
    pub fn new() -> Self {
        Self::with_backend(SecretBackend::Keychain {
            name: "In-memory keychain".to_owned(),
        })
    }

    /// An empty store with `backend`.
    pub fn with_backend(backend: SecretBackend) -> Self {
        Self {
            secrets: Mutex::new(HashMap::new()),
            backend: Mutex::new(backend),
            probes: AtomicUsize::new(0),
        }
    }

    /// Replaces the backend.
    pub fn set_backend(&self, backend: SecretBackend) {
        *lock(&self.backend) = backend;
    }

    /// How many times [`SecretStorePort::backend`] was asked.
    pub fn probes(&self) -> usize {
        self.probes.load(Ordering::SeqCst)
    }

    /// True when a secret is stored under `(service, account)`.
    pub fn contains(&self, service: &str, account: &str) -> bool {
        lock(&self.secrets).contains_key(&(service.to_owned(), account.to_owned()))
    }

    fn check_available(&self) -> Result<()> {
        match &*lock(&self.backend) {
            SecretBackend::Keychain { .. } => Ok(()),
            SecretBackend::Unavailable { reason } => Err(AppError::new(
                ErrorCode::Unsupported,
                Message::new("testing.secrets.unavailable", "No keychain: {reason}")
                    .with_param("reason", reason.clone()),
            )),
        }
    }
}

impl SecretStorePort for InMemorySecretStore {
    fn get<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async move {
            self.check_available()?;
            Ok(lock(&self.secrets)
                .get(&(service.to_owned(), account.to_owned()))
                .cloned())
        })
    }

    fn set<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
        value: &'a Secret,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.check_available()?;
            lock(&self.secrets).insert((service.to_owned(), account.to_owned()), value.clone());
            Ok(())
        })
    }

    fn delete<'a>(&'a self, service: &'a str, account: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.check_available()?;
            lock(&self.secrets).remove(&(service.to_owned(), account.to_owned()));
            Ok(())
        })
    }

    fn backend(&self) -> BoxFuture<'_, SecretBackend> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        let backend = lock(&self.backend).clone();
        Box::pin(std::future::ready(backend))
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::*;

    fn req() -> ModelRequest {
        ModelRequest {
            model: "m".into(),
            effort: gitaverse_ports::Effort::Low,
            max_tokens: 10,
            system: vec![gitaverse_ports::TextBlock::new("12345678")],
            user: Vec::new(),
            output_schema: None,
            fallback: false,
            max_budget_micro_usd: None,
        }
    }

    #[test]
    fn answers_the_script_in_order_then_fails_unscripted() {
        let m = FakeLanguageModel::new();
        m.push(ModelOutcome::text("m", "{}", ModelUsage::default()));
        m.push(ModelOutcome::Error(ErrorCode::Io.into()));
        let key = Secret::unregistered("k");
        let o = CallOptions::default();
        assert_eq!(block_on(m.messages(&req(), &key, &o)).unwrap().text, "{}");
        assert_eq!(
            block_on(m.messages(&req(), &key, &o)).unwrap_err().code(),
            ErrorCode::Io
        );
        assert_eq!(
            block_on(m.messages(&req(), &key, &o)).unwrap_err().code(),
            ErrorCode::Internal
        );
        assert_eq!(block_on(m.count_tokens(&req(), &key, &o)).unwrap(), 2);
        m.set_count(99);
        assert_eq!(block_on(m.count_tokens(&req(), &key, &o)).unwrap(), 99);
        assert_eq!(m.requests().len(), 3);
        assert_eq!(m.count_requests().len(), 2);
        assert_eq!(m.calls(), 5);
        assert_eq!(m.keys()[0], "k");
    }

    #[test]
    fn secret_store_refuses_while_unavailable() {
        let s = InMemorySecretStore::new();
        let v = Secret::unregistered("v");
        block_on(s.set("svc", "acc", &v)).unwrap();
        assert!(s.contains("svc", "acc"));
        assert_eq!(block_on(s.get("svc", "acc")).unwrap(), Some(v.clone()));
        s.set_backend(SecretBackend::Unavailable {
            reason: "none".into(),
        });
        assert_eq!(
            block_on(s.set("svc", "acc", &v)).unwrap_err().code(),
            ErrorCode::Unsupported
        );
        assert!(!block_on(s.backend()).is_available());
        assert_eq!(s.probes(), 1);
    }
}
