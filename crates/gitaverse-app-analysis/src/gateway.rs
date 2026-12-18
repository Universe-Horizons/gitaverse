//! [`ModelGateway`]: the one way an application crate sends a request to a language model, with
//! the backends, the key and the error mapping of "Analyse with Claude" (ADR-0007).
//!
//! Two backends answer (`analysis.backend`, [`AnalysisBackend`]): the Claude Code CLI with the
//! user's own login, which needs no key, and the Messages API with a key. The key comes from
//! `ANTHROPIC_API_KEY`, then from the keychain. The gateway never looks it up inside
//! [`send`](ModelGateway::send) or [`count_tokens`](ModelGateway::count_tokens): a keychain read
//! can show the system's prompt, so a caller reads it once per run with
//! [`key`](ModelGateway::key) and passes it to every count and send of that run.

use std::sync::Arc;

use gitaverse_kernel::{CallOptions, Result, Secret};
use gitaverse_ports::{EnvPort, LanguageModelPort, ModelRequest, ModelResponse, SecretStorePort};

use crate::cost::cost_of;
use crate::errors;
use crate::model::{AnalysisBackend, KeySource, KeyStatus};

/// The keychain entry of the API key.
pub const KEY_SERVICE: &str = "gitaverse";
/// See [`KEY_SERVICE`].
pub const KEY_ACCOUNT: &str = "anthropic-api-key";
/// The environment variable read before the keychain.
pub const KEY_ENV: &str = "ANTHROPIC_API_KEY";

/// The backends, the key lookup and the error mapping that "Analyse with Claude" uses, for any
/// application crate that sends a request to a language model. It holds no key.
pub struct ModelGateway {
    model: Arc<dyn LanguageModelPort>,
    claude_code: Arc<dyn LanguageModelPort>,
    secrets: Arc<dyn SecretStorePort>,
    env: Arc<dyn EnvPort>,
}

impl std::fmt::Debug for ModelGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelGateway").finish_non_exhaustive()
    }
}

/// The backend's analysis reason for the Claude Code CLI's own states (not installed, not
/// logged in), so the UI can show what to do; other failures pass through.
fn map_cli_error(e: gitaverse_kernel::AppError) -> gitaverse_kernel::AppError {
    match e
        .details()
        .get("claudeCode")
        .and_then(gitaverse_kernel::DetailValue::as_str)
    {
        Some("not_found") => errors::cli_not_found(&e),
        Some("not_logged_in") => errors::cli_not_logged_in(),
        _ => e,
    }
}

impl ModelGateway {
    /// A gateway over the Messages API (`model`, the `api-key` backend), the Claude Code CLI
    /// (`claude_code`), the keychain and the environment.
    pub fn new(
        model: Arc<dyn LanguageModelPort>,
        claude_code: Arc<dyn LanguageModelPort>,
        secrets: Arc<dyn SecretStorePort>,
        env: Arc<dyn EnvPort>,
    ) -> Self {
        Self {
            model,
            claude_code,
            secrets,
            env,
        }
    }

    /// The API key and where it comes from: [`KEY_ENV`] first, then the keychain; `None` when
    /// neither holds one (an unavailable keychain included). May show the system's keychain
    /// prompt, so a caller reads it once per run.
    pub async fn key(&self) -> Option<(Secret, KeySource)> {
        if let Some(v) = self.env.get(KEY_ENV).filter(|v| !v.trim().is_empty()) {
            return Some((Secret::new(v.trim()), KeySource::Env));
        }
        match self.secrets.get(KEY_SERVICE, KEY_ACCOUNT).await {
            Ok(Some(s)) if !s.expose().is_empty() => Some((s, KeySource::Stored)),
            _ => None,
        }
    }

    /// Where the key comes from and which keychain there is; never the key.
    pub async fn key_status(&self) -> KeyStatus {
        let source = self.key().await.map_or(KeySource::None, |(_, s)| s);
        KeyStatus {
            source,
            backend: self.secrets.backend().await,
        }
    }

    /// The language model of `backend`.
    pub fn port(&self, backend: AnalysisBackend) -> &Arc<dyn LanguageModelPort> {
        match backend {
            AnalysisBackend::ClaudeCode => &self.claude_code,
            AnalysisBackend::ApiKey => &self.model,
        }
    }

    /// Sends `request` through `backend` and waits for the whole answer. The `api-key` backend
    /// needs `key` (read once per run with [`key`](Self::key)); the Claude Code backend ignores
    /// it and never touches the keychain. Neither reads the environment or the keychain here.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`no_key`) for the `api-key` backend without a key, before anything
    /// is sent; `NotFound` (`cli_not_found`) and `AuthFailed` (`cli_not_logged_in`) for the
    /// Claude Code CLI's own states; the model's other errors (`AuthFailed`, `InvalidArgument`,
    /// `NotFound`, `Io`, `Timeout`, `Cancelled`) as it reports them.
    pub async fn send(
        &self,
        backend: AnalysisBackend,
        request: &ModelRequest,
        key: Option<&Secret>,
        opts: &CallOptions,
    ) -> Result<ModelResponse> {
        match backend {
            AnalysisBackend::ClaudeCode => self
                .claude_code
                .messages(request, &Secret::new(""), opts)
                .await
                .map_err(map_cli_error),
            AnalysisBackend::ApiKey => {
                let key = key.ok_or_else(errors::no_key)?;
                self.model
                    .messages(request, key, opts)
                    .await
                    .map_err(map_cli_error)
            }
        }
    }

    /// The input tokens `request` would use, by the Messages API's own count (the `api-key`
    /// backend; the Claude Code CLI has no count). Uploads the prompt, so it is called only
    /// after consent.
    ///
    /// # Errors
    ///
    /// The model's errors (`AuthFailed`, `InvalidArgument`, `NotFound`, `Io`, `Timeout`,
    /// `Cancelled`).
    pub async fn count_tokens(
        &self,
        request: &ModelRequest,
        key: &Secret,
        opts: &CallOptions,
    ) -> Result<u64> {
        self.model.count_tokens(request, key, opts).await
    }

    /// The cost of a response in dollars, and whether the backend reported it: the backend's
    /// own report when it made one (the Claude Code CLI), else the price table's (`None` for a
    /// model the table does not know).
    pub fn cost(response: &ModelResponse) -> (Option<f64>, bool) {
        match response.reported_cost_micro_usd {
            #[expect(
                clippy::cast_precision_loss,
                reason = "micro-dollars of one request, far below 2^52"
            )]
            Some(micro) => (Some(micro as f64 / 1_000_000.0), true),
            None => (cost_of(&response.served_model, &response.usage), false),
        }
    }
}

#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
