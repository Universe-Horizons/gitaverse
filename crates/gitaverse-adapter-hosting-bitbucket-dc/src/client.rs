//! The HTTP layer of the adapter: authentication, error mapping, retry with backoff (port of
//! `client.ts`).
//!
//! - The token goes into an `Authorization: Bearer` header only (a `Secret`, never logged).
//! - Redirects are never followed (a redirect would carry the token to another place); a
//!   redirect to a login page is `AuthFailed`, any other redirect an `Io` error naming the
//!   problem.
//! - GET/HEAD are retried (network errors, 502/503/504, 429); other methods only on 429, which
//!   the server answers without having processed the request. Waits above `max_retry_wait` are
//!   not taken: the rate-limit error is returned at once so the circuit breaker can act on it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_hosting_common::js::{date_parse, decode_utf8};
use gitaverse_hosting_common::json::JsonExt;
use gitaverse_hosting_common::retry::{backoff, sleep};
use gitaverse_hosting_common::web::token_authorization;
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    ClockPort, HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
    TokenSource,
};
use serde_json::Value;

use crate::urls::{ApiFamily, ServerBase, family_url, query_string, resolve_server_base};
use crate::util::{dc_error, js_trim, truncate};

/// Tunables of the retry behaviour (TS `RetryOptions`; build a partial set with struct update
/// syntax over [`RetryOptions::default`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryOptions {
    /// Total tries per request including the first (default 3).
    pub max_attempts: u32,
    /// First backoff delay; doubles each retry (default 250 ms).
    pub base_delay: Duration,
    /// Longest server-requested wait still taken (default 10 s).
    pub max_retry_wait: Duration,
    /// Fallback `retryAfterMs` when a 429 carries no hint (default 30 s).
    pub default_rate_limit: Duration,
}

/// Defaults of [`RetryOptions`] (TS `defaultRetry`).
pub const DEFAULT_RETRY: RetryOptions = RetryOptions {
    max_attempts: 3,
    base_delay: Duration::from_millis(250),
    max_retry_wait: Duration::from_secs(10),
    default_rate_limit: Duration::from_secs(30),
};

impl Default for RetryOptions {
    fn default() -> Self {
        DEFAULT_RETRY
    }
}

/// What the response body is expected to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accept {
    Json,
    Text,
}

/// One REST request.
#[derive(Debug, Clone)]
pub(crate) struct DcRequest {
    pub(crate) method: HttpMethod,
    pub(crate) family: ApiFamily,
    /// Path below the family root, starting with `/`, already percent-encoded.
    pub(crate) path: String,
    pub(crate) query: Vec<(String, Option<String>)>,
    pub(crate) body: Option<Value>,
    pub(crate) accept: Accept,
    pub(crate) max_response_bytes: Option<u64>,
    /// Statuses treated as a normal answer (returned, not an error).
    pub(crate) allow_status: Vec<u16>,
}

impl DcRequest {
    /// A JSON request of the `api` family.
    pub(crate) fn new(method: HttpMethod, path: impl Into<String>) -> Self {
        Self {
            method,
            family: ApiFamily::Api,
            path: path.into(),
            query: Vec::new(),
            body: None,
            accept: Accept::Json,
            max_response_bytes: None,
            allow_status: Vec::new(),
        }
    }

    pub(crate) fn get(path: impl Into<String>) -> Self {
        Self::new(HttpMethod::Get, path)
    }

    #[must_use]
    pub(crate) fn family(mut self, family: ApiFamily) -> Self {
        self.family = family;
        self
    }

    #[must_use]
    pub(crate) fn query(mut self, key: &str, value: Option<String>) -> Self {
        self.query.push((key.to_owned(), value));
        self
    }

    #[must_use]
    pub(crate) fn body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    #[must_use]
    pub(crate) fn text(mut self, max_response_bytes: u64) -> Self {
        self.accept = Accept::Text;
        self.max_response_bytes = Some(max_response_bytes);
        self
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn allow(mut self, status: u16) -> Self {
        self.allow_status.push(status);
        self
    }
}

/// A successful response with its body decoded as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DcResponse {
    pub(crate) status: u16,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) text: String,
}

const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const BODY_EXCERPT: usize = 300;

/// `Retry-After` in seconds or as an HTTP date, as a wait in ms; `None` when absent or
/// unusable.
pub fn parse_retry_after(value: Option<&str>, now_ms: i64) -> Option<i64> {
    let v = js_trim(value?);
    if (1..=9).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()) {
        return v.parse::<i64>().ok().map(|n| n * 1000);
    }
    if !v.bytes().any(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    date_parse(v).map(|at| (at - now_ms).max(0))
}

/// Epoch seconds or milliseconds of a rate-limit reset header, as a wait in ms.
pub(crate) fn parse_reset_header(value: Option<&str>, now_ms: i64) -> Option<i64> {
    let v = js_trim(value?);
    if !(1..=16).contains(&v.len()) || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i64 = v.parse().ok()?;
    let at = if n > 1_000_000_000_000 {
        n
    } else {
        n.saturating_mul(1000)
    };
    Some((at - now_ms).max(0))
}

fn duration_ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

fn ms_duration(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

/// What one attempt produced.
enum Outcome {
    Done(Result<DcResponse>),
    Retry {
        error: AppError,
        rate_limited: bool,
        wait: Option<Duration>,
    },
}

/// Authenticated access to one Data Center server.
pub(crate) struct DcClient {
    http: Arc<dyn HttpClientPort>,
    clock: Arc<dyn ClockPort>,
    token: Arc<dyn TokenSource>,
    retry: RetryOptions,
    base: Result<ServerBase>,
}

impl DcClient {
    pub(crate) fn new(
        http: Arc<dyn HttpClientPort>,
        clock: Arc<dyn ClockPort>,
        token: Arc<dyn TokenSource>,
        host: &str,
        base_url: Option<&str>,
        retry: RetryOptions,
    ) -> Self {
        Self {
            http,
            clock,
            token,
            retry,
            base: resolve_server_base(host, base_url),
        }
    }

    /// The server root URL (web UI base), or the configuration error.
    pub(crate) fn root(&self) -> Result<String> {
        self.base
            .as_ref()
            .map(|b| b.root.clone())
            .map_err(Clone::clone)
    }

    fn now_ms(&self) -> i64 {
        duration_ms(self.clock.now())
    }

    /// Performs the request; `Ok` only for 2xx (or an `allow_status` status).
    pub(crate) async fn send(&self, req: &DcRequest, opts: &CallOptions) -> Result<DcResponse> {
        opts.cancel.check()?;
        let root = self.root()?;
        let url = format!(
            "{}{}",
            family_url(&root, req.family, &req.path),
            query_string(&req.query)
        );
        let idempotent = matches!(req.method, HttpMethod::Get | HttpMethod::Head);
        let mut attempt: u32 = 1;
        loop {
            let (error, rate_limited, wait) = match self.once(req, &url, opts).await {
                Outcome::Done(result) => return result,
                Outcome::Retry {
                    error,
                    rate_limited,
                    wait,
                } => (error, rate_limited, wait),
            };
            let last = attempt >= self.retry.max_attempts;
            let retryable = rate_limited || idempotent;
            let wait = wait.unwrap_or_else(|| backoff(attempt, self.retry.base_delay, 2, None));
            if last || !retryable || wait > self.retry.max_retry_wait {
                return Err(error);
            }
            tracing::debug!(
                method = req.method.as_str(),
                path = req.path.as_str(),
                attempt,
                wait_ms = duration_ms(wait),
                "bitbucketDc retry"
            );
            sleep(&*self.clock, wait, &opts.cancel).await?;
            attempt += 1;
        }
    }

    /// `send` plus JSON parsing of the body; an empty body is `Value::Null` (TS `undefined`).
    pub(crate) async fn json(&self, req: &DcRequest, opts: &CallOptions) -> Result<Value> {
        let mut req = req.clone();
        req.accept = Accept::Json;
        let r = self.send(&req, opts).await?;
        if js_trim(&r.text).is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&r.text).map_err(|_| {
            dc_error(
                ErrorCode::Io,
                "bitbucketDc.badJson",
                "Bitbucket sent a response that is not valid JSON.",
                None,
            )
            .with_detail("path", req.path.as_str())
        })
    }

    async fn once(&self, req: &DcRequest, url: &str, opts: &CallOptions) -> Outcome {
        let token = match self.token.token(opts).await {
            Ok(t) => t,
            Err(e) => return Outcome::Done(Err(e)),
        };
        let mut headers: BTreeMap<String, HeaderValue> = BTreeMap::new();
        let accept = match req.accept {
            Accept::Text => "text/plain, */*;q=0.1",
            Accept::Json => "application/json",
        };
        headers.insert("accept".into(), accept.into());
        headers.insert("user-agent".into(), "gitaverse".into());
        // Bitbucket rejects POST/PUT/DELETE from "browser-like" agents without this opt-out.
        headers.insert("x-atlassian-token".into(), "no-check".into());
        if let Some(token) = &token {
            headers.insert(
                "authorization".into(),
                token_authorization("Bearer", token.expose()).into(),
            );
        }
        let body = req.body.as_ref().map(|b| HttpBody::Text(b.to_string()));
        if body.is_some() {
            headers.insert("content-type".into(), "application/json".into());
        }
        let call_opts = CallOptions {
            cancel: opts.cancel.clone(),
            priority: opts.priority,
            timeout: Some(opts.timeout.unwrap_or(DEFAULT_TIMEOUT)),
            correlation_id: opts.correlation_id.clone(),
        };
        let request = HttpRequest {
            method: req.method,
            url: url.to_owned(),
            headers,
            body,
            max_response_bytes: Some(req.max_response_bytes.unwrap_or(DEFAULT_MAX_BYTES)),
            follow_redirects: false,
        };
        let response = match self.http.request(&request, &call_opts).await {
            Ok(r) => r,
            Err(e) if e.code() == ErrorCode::Io && e.is_retryable() => {
                return Outcome::Retry {
                    error: e,
                    rate_limited: false,
                    wait: None,
                };
            }
            Err(e) => return Outcome::Done(Err(e)),
        };
        tracing::debug!(
            method = req.method.as_str(),
            path = req.path.as_str(),
            status = response.status,
            "bitbucketDc response"
        );
        if (200..300).contains(&response.status) || req.allow_status.contains(&response.status) {
            return Outcome::Done(Ok(DcResponse {
                status: response.status,
                text: decode_utf8(&response.body),
                headers: response.headers,
            }));
        }
        self.failure(req, &response)
    }

    fn failure(&self, req: &DcRequest, res: &HttpResponse) -> Outcome {
        let info = parse_error_body(&res.body);
        let s = res.status;
        let with_base = |e: AppError| {
            let e = e
                .with_detail("status", u32::from(s))
                .with_detail("endpoint", format!("{} {}", req.method.as_str(), req.path));
            match &info.exception_name {
                Some(name) => e.with_detail("exceptionName", name.as_str()),
                None => e,
            }
        };
        let summary = truncate(info.message.as_deref().unwrap_or(""), BODY_EXCERPT);
        let fallback = if summary.is_empty() {
            format!("Bitbucket answered {s}")
        } else {
            format!("Bitbucket answered {s}: {summary}")
        };
        let done = |code: ErrorCode, key: &'static str, retryable: Option<bool>| {
            Outcome::Done(Err(with_base(dc_error(
                code,
                key,
                fallback.clone(),
                retryable,
            ))))
        };
        match s {
            401 => done(ErrorCode::AuthFailed, "bitbucketDc.auth", None),
            429 => {
                let now = self.now_ms();
                let wait =
                    parse_retry_after(res.headers.get("retry-after").map(String::as_str), now)
                        .or_else(|| {
                            parse_reset_header(
                                res.headers.get("x-ratelimit-reset").map(String::as_str),
                                now,
                            )
                        })
                        .unwrap_or_else(|| duration_ms(self.retry.default_rate_limit));
                let error = with_base(dc_error(
                    ErrorCode::Io,
                    "bitbucketDc.rateLimited",
                    "Bitbucket is rate limiting requests.",
                    Some(true),
                ))
                .with_detail("reason", "rateLimited")
                .with_detail("retryAfterMs", wait);
                Outcome::Retry {
                    error,
                    rate_limited: true,
                    wait: Some(ms_duration(wait)),
                }
            }
            403 => done(ErrorCode::AuthFailed, "bitbucketDc.forbidden", None),
            404 => done(ErrorCode::NotFound, "bitbucketDc.notFound", None),
            409 => {
                let reason = conflict_reason(info.exception_name.as_deref());
                let mut e = with_base(dc_error(
                    ErrorCode::PreconditionFailed,
                    "bitbucketDc.conflict",
                    fallback.clone(),
                    None,
                ))
                .with_detail("reason", reason);
                if !info.vetoes.is_empty() {
                    e = e.with_detail("vetoes", info.vetoes.clone());
                }
                Outcome::Done(Err(e))
            }
            400 | 413 | 422 => done(ErrorCode::InvalidArgument, "bitbucketDc.invalid", None),
            502..=504 => {
                let retry_after = parse_retry_after(
                    res.headers.get("retry-after").map(String::as_str),
                    self.now_ms(),
                );
                Outcome::Retry {
                    error: with_base(dc_error(
                        ErrorCode::Io,
                        "bitbucketDc.unavailable",
                        fallback.clone(),
                        Some(true),
                    )),
                    rate_limited: false,
                    wait: retry_after.map(ms_duration),
                }
            }
            500.. => done(ErrorCode::Io, "bitbucketDc.server", Some(true)),
            300..=399 => {
                let location = res.headers.get("location").map_or("", String::as_str);
                if is_login_location(location) {
                    Outcome::Done(Err(with_base(dc_error(
                        ErrorCode::AuthFailed,
                        "bitbucketDc.loginRedirect",
                        "Bitbucket redirected to its login page.",
                        None,
                    ))))
                } else {
                    Outcome::Done(Err(with_base(dc_error(
                        ErrorCode::Io,
                        "bitbucketDc.redirect",
                        format!(
                            "Bitbucket answered a redirect ({s}); check the configured base URL."
                        ),
                        None,
                    ))))
                }
            }
            _ => done(ErrorCode::Io, "bitbucketDc.status", None),
        }
    }
}

/// TS `/\/(?:login|j_atl_security_check|plugins\/servlet\/login)/i`.
fn is_login_location(location: &str) -> bool {
    let lower = location.to_ascii_lowercase();
    ["/login", "/j_atl_security_check", "/plugins/servlet/login"]
        .iter()
        .any(|p| lower.contains(p))
}

/// The first error of a `{ errors: [{ message, exceptionName, vetoes }] }` body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ErrorInfo {
    pub(crate) message: Option<String>,
    pub(crate) exception_name: Option<String>,
    pub(crate) vetoes: Vec<String>,
}

/// First error of a `{ errors: [{ message, exceptionName, vetoes }] }` body, when it is one;
/// a body that is not JSON becomes a truncated message.
pub(crate) fn parse_error_body(body: &[u8]) -> ErrorInfo {
    if body.is_empty() || body.len() > 1_000_000 {
        return ErrorInfo::default();
    }
    let text = decode_utf8(body);
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        return ErrorInfo {
            message: Some(truncate(js_trim(&text), BODY_EXCERPT)),
            ..ErrorInfo::default()
        };
    };
    let first = parsed
        .as_obj()
        .and_then(|o| o.get("errors"))
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .and_then(Value::as_object);
    let Some(first) = first else {
        return ErrorInfo::default();
    };
    let vetoes = first
        .get("vetoes")
        .and_then(Value::as_array)
        .map(|raw| {
            raw.iter()
                .take(10)
                .filter_map(|v| v.str("summaryMessage"))
                .map(|v| truncate(v, 200))
                .collect()
        })
        .unwrap_or_default();
    ErrorInfo {
        message: first.str("message").map(str::to_owned),
        exception_name: first.str("exceptionName").map(str::to_owned),
        vetoes,
    }
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// The `PreconditionFailed` reason of a 409 by the server's exception class.
pub(crate) fn conflict_reason(exception_name: Option<&str>) -> &'static str {
    let n = exception_name.unwrap_or("");
    if contains_ci(n, "draft") {
        return "draft";
    }
    if contains_ci(n, "duplicate") || contains_ci(n, "exist") {
        return "alreadyExists";
    }
    if contains_ci(n, "outofdate") {
        return "headChanged";
    }
    let lower = n.to_lowercase();
    let conflict_pull = lower
        .find("conflict")
        .is_some_and(|i| lower.get(i..).is_some_and(|rest| rest.contains("pull")));
    let pull_conflict = lower
        .find("pull")
        .is_some_and(|i| lower.get(i..).is_some_and(|rest| rest.contains("conflict")));
    if ["veto", "state", "merge"].iter().any(|w| lower.contains(w))
        || conflict_pull
        || pull_conflict
    {
        return "notMergeable";
    }
    "conflict"
}

#[cfg(test)]
mod tests;
