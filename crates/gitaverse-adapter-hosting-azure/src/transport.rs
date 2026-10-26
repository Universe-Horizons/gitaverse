//! HTTP transport of the Azure DevOps adapter (port of `transport.ts`): authentication,
//! redirects, retry with backoff, cancellation and error mapping. Everything above this module
//! deals in JSON values and `Result`s.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_hosting_common::js::{decode_utf8, encode_uri_component};
use gitaverse_hosting_common::json::parse_json;
use gitaverse_hosting_common::retry;
use gitaverse_hosting_common::web::{basic_authorization, token_authorization};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{
    ClockPort, HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
    TokenSource,
};
use serde_json::Value;
use url::Url;

use crate::errors::{
    AzureFailure, error_from_failure, is_sign_in_response, rate_limited_error, read_failure,
    seconds_to_ms,
};
use crate::mappers::url_host;

/// Retry policy: exponential backoff without jitter (there is no randomness source in this
/// layer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Retries after the first attempt.
    pub max_retries: u32,
    /// Wait before the first retry; doubled for each further one.
    pub base_delay: Duration,
    /// Upper bound of a backoff wait.
    pub max_delay: Duration,
    /// A `Retry-After` above this is not waited for; the rate-limit error is returned instead.
    pub max_retry_after: Duration,
}

impl Default for RetryPolicy {
    /// 3 retries at 250, 500 and 1000 ms; waits for at most 10 s of `Retry-After`.
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_millis(4000),
            max_retry_after: Duration::from_secs(10),
        }
    }
}

/// Operation-specific error mapping, tried before the generic one.
pub(crate) type OnError = Box<dyn Fn(&AzureFailure) -> Option<AppError> + Send + Sync>;

/// One request of the adapter.
pub(crate) struct AzureRequest {
    pub(crate) method: HttpMethod,
    /// Absolute URL without the query.
    pub(crate) url: String,
    /// Query parameters in order (absent TS values are simply not pushed).
    pub(crate) query: Vec<(String, String)>,
    /// `api-version` (default `7.1`).
    pub(crate) api_version: &'static str,
    /// JSON request body.
    pub(crate) json: Option<Value>,
    /// Media type of the body (default `application/json`).
    pub(crate) content_type: Option<&'static str>,
    pub(crate) accept: Option<&'static str>,
    pub(crate) max_response_bytes: Option<u64>,
    /// Safe to repeat after a lost response; default: GET, HEAD, PUT and DELETE.
    pub(crate) idempotent: Option<bool>,
    /// Statuses returned as `Ok` instead of being mapped to errors (404 probes).
    pub(crate) accept_statuses: Vec<u16>,
    pub(crate) on_error: Option<OnError>,
}

impl fmt::Debug for AzureRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AzureRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("query", &self.query)
            .finish_non_exhaustive()
    }
}

impl AzureRequest {
    /// A request with the defaults.
    pub(crate) fn new(method: HttpMethod, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            query: Vec::new(),
            api_version: "7.1",
            json: None,
            content_type: None,
            accept: None,
            max_response_bytes: None,
            idempotent: None,
            accept_statuses: Vec::new(),
            on_error: None,
        }
    }

    /// A `GET`.
    pub(crate) fn get(url: impl Into<String>) -> Self {
        Self::new(HttpMethod::Get, url)
    }

    /// Adds a query parameter (`String(value)` in TS).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "builder ergonomics: numbers, booleans and owned strings are passed directly"
    )]
    pub(crate) fn query(mut self, key: &str, value: impl ToString) -> Self {
        self.query.push((key.to_owned(), value.to_string()));
        self
    }

    /// Adds a query parameter when `value` is present.
    pub(crate) fn query_opt(self, key: &str, value: Option<impl ToString>) -> Self {
        match value {
            Some(v) => self.query(key, v),
            None => self,
        }
    }

    /// Sets the JSON body.
    pub(crate) fn json(mut self, body: Value) -> Self {
        self.json = Some(body);
        self
    }

    /// Sets `api-version`.
    pub(crate) fn api_version(mut self, version: &'static str) -> Self {
        self.api_version = version;
        self
    }

    /// Marks the request as safe (or unsafe) to repeat.
    pub(crate) fn idempotent(mut self, idempotent: bool) -> Self {
        self.idempotent = Some(idempotent);
        self
    }
}

/// A successful reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AzureReply {
    pub(crate) status: u16,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: Vec<u8>,
}

impl AzureReply {
    /// The body decoded as UTF-8 (lossy, BOM removed, as `TextDecoder`).
    pub(crate) fn text(&self) -> String {
        decode_utf8(&self.body)
    }

    /// The body parsed as JSON; `None` when empty or malformed.
    pub(crate) fn json(&self) -> Option<Value> {
        parse_json(&self.body)
    }
}

const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 3;

/// An Entra ID access token (a JWT, `^eyJ[\w-]+\.[\w-]+\.[\w-]*$`) is sent as Bearer;
/// everything else is a PAT (Basic).
pub(crate) fn is_jwt(token: &str) -> bool {
    let word = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let Some(rest) = token.strip_prefix("eyJ") else {
        return false;
    };
    let mut parts = rest.split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), Some(c), None) => {
            !a.is_empty() && word(a) && !b.is_empty() && word(b) && word(c)
        }
        _ => false,
    }
}

/// The `Authorization` header value for `token`, a [`Secret`] so it is never logged.
pub(crate) fn authorization(token: &str) -> Secret {
    if is_jwt(token) {
        token_authorization("Bearer", token)
    } else {
        basic_authorization(&format!(":{token}"))
    }
}

fn with_query(url: &str, query: &[(String, String)], api_version: &str) -> String {
    let mut parts: Vec<String> = query
        .iter()
        // `$top`-style keys keep their `$`; values are always encoded.
        .map(|(k, v)| {
            format!(
                "{}={}",
                encode_uri_component(k).replace("%24", "$"),
                encode_uri_component(v)
            )
        })
        .collect();
    parts.push(format!("api-version={}", encode_uri_component(api_version)));
    format!("{url}?{}", parts.join("&"))
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn same_host(a: &Url, b: &Url) -> bool {
    url_host(a) == url_host(b)
}

/// `opts` without the deadline: it is enforced once per public call (the API scope), not per
/// HTTP attempt.
fn strip_timeout(opts: &CallOptions) -> CallOptions {
    CallOptions {
        cancel: opts.cancel.clone(),
        priority: opts.priority,
        timeout: None,
        correlation_id: opts.correlation_id.clone(),
    }
}

/// Talks to one Azure DevOps host on behalf of one account.
#[derive(Clone)]
pub(crate) struct AzureTransport {
    pub(crate) http: Arc<dyn HttpClientPort>,
    pub(crate) clock: Arc<dyn ClockPort>,
    pub(crate) token: Arc<dyn TokenSource>,
    pub(crate) retry: RetryPolicy,
}

impl fmt::Debug for AzureTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AzureTransport")
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

/// `Duration` in whole milliseconds, for details and logs.
pub(crate) fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Non-negative milliseconds as a `Duration`.
fn from_millis(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

impl AzureTransport {
    /// Whether the connection has a token (anonymous access reads public projects only).
    ///
    /// # Errors
    ///
    /// The token source's error.
    pub(crate) async fn has_token(&self, opts: &CallOptions) -> Result<bool> {
        Ok(self.token.token(opts).await?.is_some())
    }

    fn backoff(&self, attempt: u32) -> Duration {
        retry::backoff(
            attempt.saturating_add(1),
            self.retry.base_delay,
            2,
            Some(self.retry.max_delay),
        )
    }

    /// Waits `delay` of clock time, ending early with the reason when `cancel` fires.
    ///
    /// # Errors
    ///
    /// The cancellation reason; `Internal` when the clock drops the timer.
    pub(crate) async fn sleep(&self, delay: Duration, opts: &CallOptions) -> Result<()> {
        let clock: &dyn ClockPort = &*self.clock;
        retry::sleep(clock, delay, &opts.cancel).await?;
        opts.cancel.check()
    }

    /// Performs `req` with retries.
    ///
    /// # Errors
    ///
    /// `AuthFailed`, `NotFound`, `InvalidArgument`, `PreconditionFailed`, retryable `Io`
    /// (network, 5xx, rate limit with `details.retryAfterMs`), or `Cancelled`/`Timeout` when
    /// `opts.cancel` fired.
    pub(crate) async fn request(
        &self,
        req: &AzureRequest,
        opts: &CallOptions,
    ) -> Result<AzureReply> {
        opts.cancel.check()?;
        let idempotent = req.idempotent.unwrap_or(matches!(
            req.method,
            HttpMethod::Get | HttpMethod::Head | HttpMethod::Put | HttpMethod::Delete
        ));
        let target = with_query(&req.url, &req.query, req.api_version);
        let body = match &req.json {
            Some(v) => Some(serde_json::to_string(v).map_err(|e| {
                AppError::internal("cannot serialise a request body").with_cause(&e)
            })?),
            None => None,
        };

        let mut attempt: u32 = 0;
        loop {
            let token = self.token.token(opts).await?;
            let mut headers: BTreeMap<String, HeaderValue> = BTreeMap::new();
            headers.insert(
                "accept".into(),
                req.accept.unwrap_or("application/json").into(),
            );
            // Azure answers 401 with a sign-in page for browsers; this asks for plain errors.
            headers.insert("x-tfs-fedauthredirect".into(), "Suppress".into());
            if body.is_some() {
                headers.insert(
                    "content-type".into(),
                    req.content_type.unwrap_or("application/json").into(),
                );
            }
            if let Some(token) = &token {
                headers.insert(
                    "authorization".into(),
                    HeaderValue::Secret(authorization(token.expose())),
                );
            }
            let sent = self
                .send(&target, req, headers, body.as_deref(), opts)
                .await;
            opts.cancel.check()?;

            let mut retry_after_ms: Option<i64> = None;
            let failure: AppError;
            let transient: bool;
            let mut network_retryable = false;
            match sent {
                Err(e) => {
                    // Network-level failure of the HttpClientPort (or a cancellation it saw).
                    if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) {
                        return Err(e);
                    }
                    transient = e.is_retryable();
                    network_retryable = e.is_retryable();
                    failure = e;
                }
                Ok(res) => {
                    let accepted = req.accept_statuses.contains(&res.status);
                    if ((200..300).contains(&res.status) && res.status != 203) || accepted {
                        return Ok(AzureReply {
                            status: res.status,
                            headers: res.headers,
                            body: res.body,
                        });
                    }
                    let text = decode_utf8(&res.body);
                    let f = read_failure(res.status, &res.headers, &text);
                    if is_sign_in_response(res.status, &res.headers) {
                        let signed_out = AzureFailure { status: 401, ..f };
                        return Err(error_from_failure(&signed_out, 1000));
                    }
                    let backoff_ms = millis(self.backoff(attempt));
                    if res.status == 429 {
                        let ms = f.retry_after_seconds.map_or(backoff_ms, seconds_to_ms);
                        retry_after_ms = Some(ms);
                        failure = rate_limited_error(ms, Some(&f));
                        transient = true;
                    } else {
                        let mapped = req.on_error.as_ref().and_then(|map| map(&f));
                        let error = mapped.unwrap_or_else(|| error_from_failure(&f, backoff_ms));
                        // 502/503/504 are retried for idempotent requests; 500 only for reads.
                        let mut is_transient = idempotent
                            && (matches!(res.status, 502..=504)
                                || (res.status == 500 && req.method == HttpMethod::Get));
                        if error.code() == ErrorCode::Io
                            && error.details().get("reason").and_then(|v| v.as_str())
                                == Some("rateLimited")
                        {
                            retry_after_ms = error
                                .details()
                                .get("retryAfterMs")
                                .and_then(gitaverse_kernel::DetailValue::as_i64);
                            is_transient = true;
                        }
                        transient = is_transient;
                        failure = error;
                    }
                }
            }

            let can_retry = attempt < self.retry.max_retries
                && (retry_after_ms.is_some()
                    || (transient && idempotent)
                    || (network_retryable && idempotent));
            if !can_retry {
                return Err(failure);
            }
            let delay = retry_after_ms.map_or_else(|| self.backoff(attempt), from_millis);
            if retry_after_ms.is_some_and(|ms| ms > millis(self.retry.max_retry_after)) {
                return Err(failure);
            }
            tracing::debug!(
                attempt = attempt + 1,
                delay_ms = millis(delay),
                method = req.method.as_str(),
                "azure.retry"
            );
            self.sleep(delay, opts).await?;
            attempt += 1;
        }
    }

    /// Sends one attempt, following same-host redirects (at most three).
    async fn send(
        &self,
        first_url: &str,
        req: &AzureRequest,
        headers: BTreeMap<String, HeaderValue>,
        body: Option<&str>,
        opts: &CallOptions,
    ) -> Result<HttpResponse> {
        let inner = strip_timeout(opts);
        let mut request = HttpRequest {
            method: req.method,
            url: first_url.to_owned(),
            headers,
            body: body.map(|b| HttpBody::Text(b.to_owned())),
            max_response_bytes: Some(req.max_response_bytes.unwrap_or(DEFAULT_MAX_BYTES)),
            follow_redirects: false,
        };
        let mut hop = 0;
        loop {
            let res = self.http.request(&request, &inner).await?;
            let Some(location) = res.headers.get("location") else {
                return Ok(res);
            };
            if !is_redirect(res.status) || is_sign_in_response(res.status, &res.headers) {
                return Ok(res);
            }
            // Only follow redirects within the same host, so the credential never leaves it.
            let Ok(current) = Url::parse(&request.url) else {
                return Ok(res);
            };
            let Ok(next) = current.join(location) else {
                return Ok(res);
            };
            if hop >= MAX_REDIRECTS || !same_host(&next, &current) {
                return Err(AppError::new(
                    ErrorCode::Io,
                    Message::new(
                        "hosting.azure.redirect",
                        "Azure DevOps redirected the request somewhere unexpected.",
                    ),
                )
                .with_detail("status", i64::from(res.status)));
            }
            request.url = next.to_string();
            hop += 1;
        }
    }
}
