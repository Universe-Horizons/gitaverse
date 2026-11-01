//! [`ClaudeClient`]: [`LanguageModelPort`] over `HttpClientPort`.
//!
//! - **One host.** Requests go to `base_url` only; 3xx answers are errors, never followed, so the
//!   `x-api-key` header cannot reach another host. `base_url` is set by code (the host passes
//!   [`API_BASE`](crate::API_BASE), tests a loopback server); plain http is accepted for
//!   loopback hosts only.
//! - **Retries that cannot double-bill.** 429 and 5xx (529 included) are retried with
//!   exponential backoff, honouring `retry-after` (seconds or an HTTP date, at most 60 s), and so
//!   is a connection refused before anything was sent. A timeout or a connection lost after
//!   sending is never retried: the request may already be billed (`maybeCharged`). 400, 401,
//!   403, 404 and 413 are never retried. Cancellation interrupts the backoff.
//! - **Nothing sensitive in logs.** Tracing records the status, the attempt and the usage; never
//!   a header or a body.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_hosting_common::js::{date_parse, number};
use gitaverse_hosting_common::retry::{backoff, sleep};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result, Secret};
use gitaverse_ports::{
    ClockPort, HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
    LanguageModelPort, ModelRequest, ModelResponse,
};
use serde_json::Value;

use crate::constants::{
    API_BASE, API_VERSION, BASE_BACKOFF, COUNT_TOKENS_PATH, FALLBACK_BETA, MAX_ATTEMPTS,
    MAX_BACKOFF, MAX_RESPONSE_BYTES, MAX_RETRY_AFTER, MESSAGES_PATH, TIMEOUT,
};
use crate::errors::{bad_base_url, redirect_error, status_error, unreachable};
use crate::wire::{count_tokens_body, error_message, messages_body, parse_count, parse_message};

/// Client settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeOptions {
    /// Scheme and host (and port), without a trailing slash.
    pub base_url: String,
    /// Deadline of one attempt.
    pub timeout: Duration,
    /// Largest response body read.
    pub max_response_bytes: u64,
    /// Attempts of one request.
    pub max_attempts: u32,
}

impl Default for ClaudeOptions {
    /// The production settings: [`API_BASE`], 600 s, 4 MiB, 4 attempts.
    fn default() -> Self {
        Self {
            base_url: API_BASE.to_owned(),
            timeout: TIMEOUT,
            max_response_bytes: MAX_RESPONSE_BYTES,
            max_attempts: MAX_ATTEMPTS,
        }
    }
}

/// True for `https://host` and for `http://` on a loopback host.
fn base_url_allowed(url: &str) -> bool {
    if url.ends_with('/') || url.contains(char::is_whitespace) {
        return false;
    }
    if let Some(rest) = url.strip_prefix("https://") {
        return !rest.is_empty() && !rest.contains('/');
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    if rest.contains('/') || rest.contains('@') {
        return false;
    }
    let host = rest
        .strip_prefix('[')
        .and_then(|r| r.split_once(']'))
        .map_or_else(
            || rest.rsplit_once(':').map_or(rest, |(h, _)| h),
            |(h, _)| h,
        );
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// The Anthropic Messages API client.
pub struct ClaudeClient {
    http: Arc<dyn HttpClientPort>,
    clock: Arc<dyn ClockPort>,
    options: ClaudeOptions,
}

impl std::fmt::Debug for ClaudeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeClient")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

/// What one attempt produced.
enum Attempt {
    Done(HttpResponse),
    Retry(Duration),
    Fail(AppError),
}

impl ClaudeClient {
    /// A client over `http`; `clock` times the backoff.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a `base_url` that is neither https nor a loopback http address.
    pub fn new(
        http: Arc<dyn HttpClientPort>,
        clock: Arc<dyn ClockPort>,
        options: ClaudeOptions,
    ) -> Result<Self> {
        if !base_url_allowed(&options.base_url) {
            return Err(bad_base_url(&options.base_url));
        }
        Ok(Self {
            http,
            clock,
            options,
        })
    }

    /// The settings.
    pub fn options(&self) -> &ClaudeOptions {
        &self.options
    }

    fn request(&self, path: &str, body: &Value, key: &Secret, beta: bool) -> HttpRequest {
        let mut headers = BTreeMap::new();
        headers.insert("x-api-key".to_owned(), HeaderValue::Secret(key.clone()));
        headers.insert("anthropic-version".to_owned(), API_VERSION.into());
        headers.insert("content-type".to_owned(), "application/json".into());
        if beta {
            headers.insert("anthropic-beta".to_owned(), FALLBACK_BETA.into());
        }
        HttpRequest {
            method: HttpMethod::Post,
            url: format!("{}{path}", self.options.base_url),
            headers,
            body: Some(HttpBody::Text(body.to_string())),
            max_response_bytes: Some(self.options.max_response_bytes),
            follow_redirects: false,
        }
    }

    /// The wait a retryable response asks for: `retry-after` (capped), else the backoff.
    fn wait_for(&self, response: &HttpResponse, attempt: u32) -> Duration {
        if let Some(ra) = response.headers.get("retry-after") {
            let ra = ra.trim();
            if let Some(secs) = number(ra).filter(|s| s.is_finite() && *s >= 0.0) {
                return Duration::from_secs_f64(secs.min(MAX_RETRY_AFTER.as_secs_f64()));
            }
            if let Some(at_ms) = date_parse(ra) {
                let now_ms = i64::try_from(self.clock.now().as_millis()).unwrap_or(i64::MAX);
                let wait = u64::try_from(at_ms.saturating_sub(now_ms)).unwrap_or(0);
                return Duration::from_millis(wait).min(MAX_RETRY_AFTER);
            }
        }
        backoff(attempt, BASE_BACKOFF, 2, Some(MAX_BACKOFF))
    }

    fn classify(
        &self,
        outcome: Result<HttpResponse>,
        attempt: u32,
        last: bool,
        timeout: Duration,
    ) -> Attempt {
        match outcome {
            Ok(r) if (200..300).contains(&r.status) => Attempt::Done(r),
            Ok(r) if (300..400).contains(&r.status) => Attempt::Fail(redirect_error(r.status)),
            Ok(r) if (r.status == 429 || r.status >= 500) && !last => {
                Attempt::Retry(self.wait_for(&r, attempt))
            }
            Ok(r) => Attempt::Fail(status_error(r.status, error_message(&r.body).as_deref())),
            Err(e) => match e.code() {
                ErrorCode::Timeout => Attempt::Fail(unreachable(true, Some(timeout))),
                ErrorCode::Io => {
                    // Only a refused connection proves nothing was sent.
                    let refused = e
                        .details()
                        .get("errno")
                        .and_then(|v| v.as_str().map(|s| s == "ECONNREFUSED"))
                        .unwrap_or(false);
                    if refused && !last {
                        Attempt::Retry(backoff(attempt, BASE_BACKOFF, 2, Some(MAX_BACKOFF)))
                    } else {
                        Attempt::Fail(unreachable(!refused, None))
                    }
                }
                _ => Attempt::Fail(e),
            },
        }
    }

    async fn send(&self, req: &HttpRequest, opts: &CallOptions) -> Result<HttpResponse> {
        let timeout = opts.timeout.unwrap_or(self.options.timeout);
        let attempt_opts = CallOptions {
            timeout: Some(timeout),
            ..opts.clone()
        };
        let attempts = self.options.max_attempts.max(1);
        for attempt in 1..=attempts {
            opts.cancel.check()?;
            let outcome = self.http.request(req, &attempt_opts).await;
            if let Ok(r) = &outcome {
                tracing::debug!(status = r.status, attempt, "claude request");
            }
            match self.classify(outcome, attempt, attempt == attempts, timeout) {
                Attempt::Done(r) => return Ok(r),
                Attempt::Fail(e) => return Err(e),
                Attempt::Retry(wait) => {
                    let clock: &dyn gitaverse_kernel::TimerSource = self.clock.as_ref();
                    sleep(clock, wait, &opts.cancel).await?;
                }
            }
        }
        Err(AppError::internal(
            "claude: the retry loop ended without an outcome",
        ))
    }
}

impl LanguageModelPort for ClaudeClient {
    fn messages<'a>(
        &'a self,
        req: &'a ModelRequest,
        key: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ModelResponse>> {
        Box::pin(async move {
            let body = messages_body(req)?;
            let http = self.request(MESSAGES_PATH, &body, key, req.fallback);
            let response = self.send(&http, opts).await?;
            let parsed = parse_message(&response.body)?;
            tracing::debug!(
                input = parsed.usage.input,
                output = parsed.usage.output,
                cache_read = parsed.usage.cache_read,
                cache_creation = parsed.usage.cache_creation,
                "claude usage"
            );
            Ok(parsed)
        })
    }

    fn count_tokens<'a>(
        &'a self,
        req: &'a ModelRequest,
        key: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(async move {
            let body = count_tokens_body(req)?;
            let http = self.request(COUNT_TOKENS_PATH, &body, key, false);
            let response = self.send(&http, opts).await?;
            parse_count(&response.body)
        })
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
