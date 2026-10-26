//! The HTTP layer of the GitLab adapter: authentication, per-operation deadlines, retry with
//! exponential backoff and error mapping. Everything goes through `HttpClientPort`. Port of
//! `client.ts`.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use gitaverse_hosting_common::js::{decode_utf8, is_js_whitespace};
use gitaverse_hosting_common::retry::{backoff, sleep};
use gitaverse_hosting_common::web::token_authorization;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Result, TimerSource,
};
use gitaverse_ports::{HeaderValue, HttpBody, HttpMethod, HttpRequest, ProviderContext};
use serde_json::Value;

use crate::errors::{RawResponse, gitlab_error, is_rate_limited, map_http_error, retry_after_ms};
use crate::urls::{Bases, Query, resolve_bases, with_query};

/// Retry with backoff of idempotent requests (and of rate-limited ones, which the server did
/// not process).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts per request (1: never retry).
    pub max_attempts: u32,
    /// Wait before the first retry; it doubles per attempt.
    pub base_delay: Duration,
    /// Longest backoff wait.
    pub max_delay: Duration,
    /// A `Retry-After` longer than this is returned to the caller instead of waited for.
    pub max_retry_after: Duration,
}

/// The default policy: 3 attempts, 250 ms doubling up to 4 s, `Retry-After` up to 10 s.
pub const DEFAULT_RETRY_POLICY: RetryPolicy = RetryPolicy {
    max_attempts: 3,
    base_delay: Duration::from_millis(250),
    max_delay: Duration::from_millis(4000),
    max_retry_after: Duration::from_secs(10),
};

impl Default for RetryPolicy {
    fn default() -> Self {
        DEFAULT_RETRY_POLICY
    }
}

/// Largest JSON response read.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Largest text (diff) response read.
const MAX_TEXT_BYTES: u64 = 64 * 1024 * 1024;

/// A successful (2xx) response.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ApiResponse {
    /// Status code.
    pub(crate) status: u16,
    /// Header names in lower case.
    pub(crate) headers: BTreeMap<String, String>,
    /// The body as text.
    pub(crate) text: String,
    /// Parsed body; `None` for an empty body or a text request (TS `undefined`).
    pub(crate) json: Option<Value>,
}

impl ApiResponse {
    /// The parsed body, `null` when there is none (the mappers treat both alike).
    pub(crate) fn json(&self) -> &Value {
        self.json.as_ref().unwrap_or(&Value::Null)
    }
}

/// Custom mapping of a non-2xx response; `None` falls back to the standard mapping.
pub(crate) type ErrorMapper = fn(&RawResponse) -> Option<AppError>;

/// One request to the API.
#[derive(Debug, Clone)]
pub(crate) struct ApiRequest {
    method: HttpMethod,
    /// Path below the API root (`projects/1/issues`), without leading slash.
    path: String,
    query: Query,
    body: Option<Value>,
    /// Answer as text (diffs) instead of JSON.
    text: bool,
    /// Fail with `AuthFailed` (no request) when the connection is anonymous.
    require_auth: bool,
    map_error: Option<ErrorMapper>,
}

impl ApiRequest {
    pub(crate) fn new(method: HttpMethod, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            body: None,
            text: false,
            require_auth: false,
            map_error: None,
        }
    }

    pub(crate) fn get(path: impl Into<String>) -> Self {
        Self::new(HttpMethod::Get, path)
    }

    pub(crate) fn query(mut self, query: Query) -> Self {
        self.query = query;
        self
    }

    pub(crate) fn body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    pub(crate) fn text(mut self) -> Self {
        self.text = true;
        self
    }

    pub(crate) fn require_auth(mut self) -> Self {
        self.require_auth = true;
        self
    }

    pub(crate) fn map_error(mut self, mapper: ErrorMapper) -> Self {
        self.map_error = Some(mapper);
        self
    }
}

/// Stateless-per-call client for one connection.
pub struct GitlabClient {
    ctx: ProviderContext,
    retry: RetryPolicy,
    bases: Result<Bases>,
}

impl std::fmt::Debug for GitlabClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitlabClient")
            .field("host", &self.ctx.host)
            .field("retry", &self.retry)
            .field("bases", &self.bases)
            .finish_non_exhaustive()
    }
}

impl GitlabClient {
    /// A client for the connection `ctx` with the retry policy `retry`.
    pub fn new(ctx: ProviderContext, retry: RetryPolicy) -> Self {
        let bases = resolve_bases(&ctx.host, ctx.base_url.as_deref());
        Self { ctx, retry, bases }
    }

    /// The web and API roots; `Err` when the host or base URL is invalid.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid host or base URL.
    pub fn bases(&self) -> std::result::Result<&Bases, &AppError> {
        self.bases.as_ref()
    }

    /// The connection's host as given.
    pub(crate) fn host(&self) -> &str {
        &self.ctx.host
    }

    fn timer(&self) -> &dyn TimerSource {
        &*self.ctx.clock
    }

    /// The current Unix time in milliseconds.
    pub(crate) fn now_ms(&self) -> i64 {
        i64::try_from(self.ctx.clock.now().as_millis()).unwrap_or(i64::MAX)
    }

    /// Runs one public operation under the caller's token and `timeout` deadline (spanning
    /// every request and retry of the operation). `f` receives the options of the inner calls
    /// (the linked token, the caller's priority and correlation id, no timeout). A failure
    /// after the token fired is reported as the token's reason (`Cancelled` or `Timeout`),
    /// whatever the lower layer said.
    ///
    /// # Errors
    ///
    /// What `f` returns, or the cancellation reason.
    pub(crate) async fn run<T, F, Fut>(&self, opts: &CallOptions, f: F) -> Result<T>
    where
        F: FnOnce(CallOptions) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        opts.cancel.check()?;
        let deadline = opts
            .timeout
            .map(|t| CancellationToken::with_timeout(self.timer(), t));
        let linked = deadline
            .as_ref()
            .map(|d| CancellationToken::linked(&[&opts.cancel, d.token()]));
        let token = linked
            .as_ref()
            .map_or_else(|| opts.cancel.clone(), |l| l.token().clone());
        let scope = CallOptions {
            cancel: token.clone(),
            priority: opts.priority,
            timeout: None,
            correlation_id: opts.correlation_id.clone(),
        };
        let result = f(scope).await;
        drop(linked);
        drop(deadline);
        match (result, token.reason()) {
            (Err(_), Some(reason)) => Err(reason),
            (result, _) => result,
        }
    }

    /// Performs a request; 2xx is `Ok`, everything else the mapped error.
    ///
    /// # Errors
    ///
    /// The conventions of `HostingProviderPort` (see [`map_http_error`]), `ParseError` for a
    /// body that is not JSON, `AuthFailed` for an anonymous connection when `require_auth` is
    /// set, the token source's error, and the cancellation reason.
    pub(crate) async fn call(&self, req: &ApiRequest, scope: &CallOptions) -> Result<ApiResponse> {
        let bases = self.bases.as_ref().map_err(Clone::clone)?;
        let url = format!("{}/{}", bases.api, with_query(&req.path, &req.query));
        let can_retry = matches!(
            req.method,
            HttpMethod::Get | HttpMethod::Head | HttpMethod::Put | HttpMethod::Delete
        );
        let body = req.body.as_ref().map(Value::to_string);
        let mut attempt: u32 = 1;
        loop {
            scope.cancel.check()?;
            let token = self
                .ctx
                .token
                .token(scope)
                .await?
                .filter(|t| !t.expose().is_empty());
            if req.require_auth && token.is_none() {
                return Err(gitlab_error(
                    ErrorCode::AuthFailed,
                    Message::new("hosting.gitlab.anonymous", "Not signed in to GitLab."),
                ));
            }
            let mut http = HttpRequest::new(req.method, url.clone());
            let accept = if req.text {
                "text/plain, */*"
            } else {
                "application/json"
            };
            http.headers.insert("accept".into(), accept.into());
            http.headers.insert("user-agent".into(), "gitaverse".into());
            if let Some(token) = &token {
                http.headers.insert(
                    "authorization".into(),
                    HeaderValue::Secret(token_authorization("Bearer", token.expose())),
                );
            }
            if let Some(body) = &body {
                http.headers
                    .insert("content-type".into(), "application/json".into());
                http.body = Some(HttpBody::Text(body.clone()));
            }
            http.max_response_bytes = Some(if req.text {
                MAX_TEXT_BYTES
            } else {
                MAX_JSON_BYTES
            });
            // A redirect would resend the token to wherever the server points; the API has
            // none.
            http.follow_redirects = false;
            let res = self.ctx.http.request(&http, scope).await;
            match &res {
                Ok(r) => tracing::debug!(
                    method = req.method.as_str(),
                    path = %req.path,
                    attempt,
                    status = r.status,
                    "gitlab request"
                ),
                Err(e) => tracing::debug!(
                    method = req.method.as_str(),
                    path = %req.path,
                    attempt,
                    status = e.code().as_str(),
                    "gitlab request"
                ),
            }
            let res = match res {
                Ok(res) => res,
                Err(e) => {
                    if can_retry
                        && e.code() == ErrorCode::Io
                        && e.is_retryable()
                        && attempt < self.retry.max_attempts
                    {
                        sleep(self.timer(), self.backoff(attempt), &scope.cancel).await?;
                        attempt += 1;
                        continue;
                    }
                    return Err(e);
                }
            };
            let raw = RawResponse {
                status: res.status,
                headers: res.headers,
                text: decode_utf8(&res.body),
            };
            if (200..300).contains(&raw.status) {
                return parse_body(raw, req.text);
            }
            if attempt < self.retry.max_attempts
                && let Some(wait) = self.retry_wait(&raw, can_retry, attempt)
            {
                sleep(self.timer(), wait, &scope.cancel).await?;
                attempt += 1;
                continue;
            }
            let mapped = req.map_error.and_then(|f| f(&raw));
            return Err(mapped.unwrap_or_else(|| map_http_error(&raw, self.now_ms())));
        }
    }

    fn backoff(&self, attempt: u32) -> Duration {
        backoff(
            attempt,
            self.retry.base_delay,
            2,
            Some(self.retry.max_delay),
        )
    }

    /// How long to wait before retrying, or `None` when the response is final.
    fn retry_wait(&self, res: &RawResponse, can_retry: bool, attempt: u32) -> Option<Duration> {
        let limit = self.retry.max_retry_after;
        let within = |ms: i64| {
            let wait = Duration::from_millis(u64::try_from(ms).unwrap_or(0));
            (wait <= limit).then_some(wait)
        };
        if is_rate_limited(res) {
            return within(retry_after_ms(&res.headers, self.now_ms()));
        }
        if can_retry && matches!(res.status, 502..=504) {
            if res.headers.contains_key("retry-after") {
                return within(retry_after_ms(&res.headers, self.now_ms()));
            }
            return Some(self.backoff(attempt));
        }
        None
    }

    /// Waits `delay` on the connection's clock.
    ///
    /// # Errors
    ///
    /// The cancellation reason when `scope`'s token fires first.
    pub(crate) async fn sleep(&self, delay: Duration, scope: &CallOptions) -> Result<()> {
        sleep(self.timer(), delay, &scope.cancel).await
    }
}

fn parse_body(raw: RawResponse, as_text: bool) -> Result<ApiResponse> {
    let blank = raw.text.trim_matches(is_js_whitespace).is_empty();
    let json = if as_text || blank {
        None
    } else {
        match serde_json::from_str::<Value>(&raw.text) {
            Ok(v) => Some(v),
            Err(_) => {
                return Err(gitlab_error(
                    ErrorCode::ParseError,
                    Message::new(
                        "hosting.gitlab.badJson",
                        "GitLab answered with something that is not JSON.",
                    ),
                )
                .with_detail("status", u32::from(raw.status)));
            }
        }
    };
    Ok(ApiResponse {
        status: raw.status,
        headers: raw.headers,
        text: raw.text,
        json,
    })
}
