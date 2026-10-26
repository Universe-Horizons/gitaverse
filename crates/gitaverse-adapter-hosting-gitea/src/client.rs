//! The HTTP layer of the Gitea adapter (port of `client.ts`): authentication, same-origin
//! redirects, retry with exponential backoff for idempotent requests, rate-limit handling,
//! pagination headers and the status to `AppError` mapping. Every request goes through
//! [`GiteaClient::call`].
//!
//! Security: the token is attached only to requests whose URL is under the configured API
//! origin (redirects to other origins are refused, pagination cursors are page numbers, never
//! URLs), is passed to the HTTP port as a `Secret`, and is validated against header injection.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_hosting_common::js::{is_js_whitespace, utf16_len};
use gitaverse_hosting_common::json::parse_json;
use gitaverse_hosting_common::retry;
use gitaverse_hosting_common::web::{search_params, token_authorization};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, MessageParam, Result, Secret};
use gitaverse_ports::{
    ClockPort, HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
    TokenSource,
};
use serde_json::Value;
use url::Url;

use crate::config::{Endpoints, invalid, is_page_number};
use crate::errors::{
    ApiMessage, FailedResponse, FailureContext, api_message, is_rate_limited, map_failure, ms,
    retry_after_ms,
};

/// Retry tuning (TS `RetryPolicy`; `GiteaProviderOptions::retry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts for an idempotent request (default 3).
    pub max_attempts: u32,
    /// First backoff (default 250 ms); doubles per attempt.
    pub base_delay: Duration,
    /// Backoff cap (default 4000 ms).
    pub max_delay: Duration,
    /// A rate-limit wait up to this long is waited out for idempotent requests (default
    /// 2000 ms).
    pub max_auto_wait: Duration,
}

impl Default for RetryPolicy {
    /// TS `defaultRetryPolicy`.
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_millis(4000),
            max_auto_wait: Duration::from_millis(2000),
        }
    }
}

/// Maps a failed response before the default mapping; `None` falls through.
pub(crate) type MapError =
    Box<dyn Fn(&FailedResponse<'_>, &ApiMessage) -> Option<AppError> + Send + Sync>;

/// One API request (TS `ApiRequest`).
pub(crate) struct ApiRequest {
    pub(crate) method: HttpMethod,
    /// Path under the REST base, starting with `/` (already encoded).
    pub(crate) path: String,
    /// Query parameters in order (TS skips `undefined` values; callers leave them out).
    pub(crate) query: Vec<(&'static str, String)>,
    pub(crate) body: Option<Value>,
    pub(crate) accept: Option<&'static str>,
    /// Short phrase for messages ("listing pull requests").
    pub(crate) what: &'static str,
    /// Fail with `AuthFailed` before touching the network when there is no token.
    pub(crate) require_auth: bool,
    /// Safe to repeat (`None`: GET and HEAD).
    pub(crate) idempotent: Option<bool>,
    /// Cap on the response body.
    pub(crate) max_response_bytes: Option<u64>,
    pub(crate) map_error: Option<MapError>,
}

impl ApiRequest {
    /// A request for `path` under the REST base.
    pub(crate) fn new(method: HttpMethod, path: impl Into<String>, what: &'static str) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            body: None,
            accept: None,
            what,
            require_auth: false,
            idempotent: None,
            max_response_bytes: None,
            map_error: None,
        }
    }

    /// A `GET` of `path`.
    pub(crate) fn get(path: impl Into<String>, what: &'static str) -> Self {
        Self::new(HttpMethod::Get, path, what)
    }

    /// Requires a token.
    #[must_use]
    pub(crate) fn auth(mut self) -> Self {
        self.require_auth = true;
        self
    }

    /// Sets the JSON body.
    #[must_use]
    pub(crate) fn json(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    /// Sets the query.
    #[must_use]
    pub(crate) fn query(mut self, query: Vec<(&'static str, String)>) -> Self {
        self.query = query;
        self
    }

    /// Sets the `Accept` header.
    #[must_use]
    pub(crate) fn accept(mut self, accept: &'static str) -> Self {
        self.accept = Some(accept);
        self
    }

    /// Caps the response body.
    #[must_use]
    pub(crate) fn max_bytes(mut self, max: u64) -> Self {
        self.max_response_bytes = Some(max);
        self
    }

    /// Sets the custom error mapping.
    #[must_use]
    pub(crate) fn map_error(
        mut self,
        f: impl Fn(&FailedResponse<'_>, &ApiMessage) -> Option<AppError> + Send + Sync + 'static,
    ) -> Self {
        self.map_error = Some(Box::new(f));
        self
    }
}

/// A successful (2xx) response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiReply {
    pub(crate) status: u16,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: Vec<u8>,
    /// Page number of `rel="next"` in the `Link` header, `None` on the last page.
    pub(crate) next_page: Option<u32>,
    /// The `X-Total-Count` header, when the server sent one.
    pub(crate) total: Option<u64>,
}

/// Everything the client needs (TS `ClientDeps`; the logger is `tracing`).
#[derive(Clone)]
pub(crate) struct ClientDeps {
    pub(crate) http: Arc<dyn HttpClientPort>,
    pub(crate) clock: Arc<dyn ClockPort>,
    pub(crate) endpoints: Result<Endpoints>,
    pub(crate) token: Arc<dyn TokenSource>,
    pub(crate) retry: RetryPolicy,
}

const MAX_REDIRECTS: u32 = 3;
const DEFAULT_MAX_BYTES: u64 = 32 * 1024 * 1024;
const RETRYABLE_STATUSES: [u16; 3] = [502, 503, 504];
const USER_AGENT: &str = "gitaverse-hosting-gitea";

/// `link.split(/,\s*(?=<)/)`: splits at commas followed by optional white space and `<`.
fn split_link(link: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, c) in link.char_indices() {
        if c != ',' || i < start {
            continue;
        }
        let after = link.get(i + 1..).unwrap_or_default();
        let trimmed = after.trim_start_matches(is_js_whitespace);
        if trimmed.starts_with('<') {
            parts.push(link.get(start..i).unwrap_or_default());
            start = link.len() - trimmed.len();
        }
    }
    parts.push(link.get(start..).unwrap_or_default());
    parts
}

/// TS `/;\s*rel="?next"?/i`.
fn has_rel_next(part: &str) -> bool {
    let mut search = part;
    while let Some(semi) = search.find(';') {
        let after = search.get(semi + 1..).unwrap_or_default();
        let value = after.trim_start_matches(is_js_whitespace);
        if value
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("rel="))
        {
            let v = value.get(4..).unwrap_or_default();
            let v = v.strip_prefix('"').unwrap_or(v);
            if v.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("next")) {
                return true;
            }
        }
        search = after;
    }
    false
}

/// Page of `rel="next"` in a `Link` header value, or `None`.
pub(crate) fn next_page_of(link: Option<&str>) -> Option<u32> {
    let link = link?;
    for part in split_link(link) {
        if !has_rel_next(part) {
            continue;
        }
        let Some(inner) = part.trim_start_matches(is_js_whitespace).strip_prefix('<') else {
            continue;
        };
        let Some(end) = inner.find('>') else {
            continue;
        };
        let target = inner.get(..end).unwrap_or_default();
        // TS: `new URL(...)` throws for a relative or malformed target and the whole header
        // is then ignored.
        let Ok(url) = Url::parse(target) else {
            return None;
        };
        let page = url
            .query_pairs()
            .find(|(k, _)| k == "page")
            .map(|(_, v)| v.into_owned());
        if let Some(page) = page
            && is_page_number(&page)
        {
            return page.parse().ok();
        }
    }
    None
}

/// The numeric `X-Total-Count` (`^\d{1,12}$`), or `None`.
pub(crate) fn total_of(value: Option<&str>) -> Option<u64> {
    let value = value?;
    if (1..=12).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit()) {
        value.parse().ok()
    } else {
        None
    }
}

/// A token that is safe to place into a header value.
fn token_ok(token: &str) -> bool {
    let units = utf16_len(token);
    (1..=4096).contains(&units)
        && !token
            .chars()
            .any(|c| c <= '\u{1f}' || c == '\u{7f}' || is_js_whitespace(c))
}

fn what_param(what: &str) -> MessageParam {
    MessageParam::Text(what.to_owned())
}

fn no_token(what: &str) -> AppError {
    AppError::new(
        ErrorCode::AuthFailed,
        Message::new(
            "gitea.noToken",
            "Signing in to Gitea is required for {what}.",
        )
        .with_param("what", what_param(what)),
    )
    .with_detail("what", what)
}

fn bad_token(what: &str) -> AppError {
    AppError::new(
        ErrorCode::AuthFailed,
        Message::new(
            "gitea.badToken",
            "The stored Gitea token is malformed (whitespace or control characters) while {what}.",
        )
        .with_param("what", what_param(what)),
    )
    .with_detail("what", what)
}

fn redirect_error(what: &str, why: &str, status: u16) -> AppError {
    AppError::new(
        ErrorCode::Io,
        Message::new(
            "gitea.redirect",
            "Refused a redirect from Gitea while {what}: {why}",
        )
        .with_param("what", what_param(what))
        .with_param("why", what_param(why)),
    )
    .with_detail("status", u32::from(status))
}

/// The HTTP layer (TS `GiteaClient`).
pub(crate) struct GiteaClient {
    deps: ClientDeps,
}

impl GiteaClient {
    pub(crate) fn new(deps: ClientDeps) -> Self {
        Self { deps }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.deps.clock.now().as_millis()).unwrap_or(u64::MAX)
    }

    /// Performs `req`; `Ok` only for 2xx statuses.
    pub(crate) async fn call(&self, req: &ApiRequest, opts: &CallOptions) -> Result<ApiReply> {
        let eps = self.deps.endpoints.as_ref().map_err(Clone::clone)?;
        opts.cancel.check()?;

        let token = self.deps.token.token(opts).await?;
        if token.is_none() && req.require_auth {
            return Err(no_token(req.what));
        }
        if let Some(t) = &token
            && !token_ok(t.expose())
        {
            return Err(bad_token(req.what));
        }

        let url = self.url(eps, req)?;
        let deadline = opts.timeout.map(|t| self.deps.clock.monotonic() + t);
        let idempotent = req
            .idempotent
            .unwrap_or(matches!(req.method, HttpMethod::Get | HttpMethod::Head));
        let max_attempts = if idempotent {
            self.deps.retry.max_attempts
        } else {
            1
        };

        let mut hops = 0;
        let mut target = url;
        let method = req.method;
        let mut attempt: u32 = 1;
        loop {
            let remaining = self.remaining(deadline, opts)?;
            let request = HttpRequest {
                method,
                url: target.clone(),
                headers: Self::headers(req, token.as_ref()),
                body: match &req.body {
                    Some(body) if method != HttpMethod::Get => {
                        Some(HttpBody::Text(body.to_string()))
                    }
                    _ => None,
                },
                max_response_bytes: Some(req.max_response_bytes.unwrap_or(DEFAULT_MAX_BYTES)),
                follow_redirects: false,
            };
            let call_opts = CallOptions {
                cancel: opts.cancel.clone(),
                priority: opts.priority,
                timeout: remaining,
                correlation_id: opts.correlation_id.clone(),
            };
            let r = match self.deps.http.request(&request, &call_opts).await {
                Ok(r) => r,
                Err(e) => {
                    if e.code() == ErrorCode::Io && e.is_retryable() && attempt < max_attempts {
                        self.sleep(self.backoff(attempt), opts, deadline).await?;
                        attempt += 1;
                        continue;
                    }
                    return Err(e);
                }
            };

            if (300..400).contains(&r.status) && r.status != 304 {
                hops += 1;
                target = Self::redirect(eps, &target, &r, method, req.what, hops)?;
                // A redirect is not a retry.
                continue;
            }
            if (200..300).contains(&r.status) {
                return Ok(Self::reply(r));
            }

            let failed = FailedResponse {
                status: r.status,
                headers: &r.headers,
                body: &r.body,
            };
            let msg = api_message(&r.body);
            if attempt < max_attempts
                && let Some(wait) = self.wait_before_retry(&failed, &msg, attempt)
            {
                let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
                tracing::debug!(status = r.status, attempt, wait_ms, "gitea.retry");
                self.sleep(wait, opts, deadline).await?;
                attempt += 1;
                continue;
            }
            let custom = req.map_error.as_ref().and_then(|f| f(&failed, &msg));
            return Err(custom.unwrap_or_else(|| {
                map_failure(
                    &failed,
                    FailureContext {
                        what: req.what,
                        now_ms: self.now_ms(),
                    },
                )
            }));
        }
    }

    /// JSON body of a reply.
    ///
    /// # Errors
    ///
    /// `ParseError` on malformed JSON (and on an empty body).
    pub(crate) fn json(reply: &ApiReply, what: &str) -> Result<Value> {
        parse_json(&reply.body).ok_or_else(|| {
            AppError::new(
                ErrorCode::ParseError,
                Message::new(
                    "gitea.badJson",
                    "Gitea sent a malformed JSON response while {what}.",
                )
                .with_param("what", what_param(what)),
            )
        })
    }

    fn url(&self, eps: &Endpoints, req: &ApiRequest) -> Result<String> {
        let _ = self;
        if !req.path.starts_with('/') {
            return Err(invalid("gitea.url.path", "Invalid request path."));
        }
        let base = format!("{}{}", eps.api, req.path);
        let qs = search_params(req.query.iter().map(|(k, v)| (*k, v.as_str())));
        Ok(if qs.is_empty() {
            base
        } else {
            format!("{base}?{qs}")
        })
    }

    fn headers(req: &ApiRequest, token: Option<&Secret>) -> BTreeMap<String, HeaderValue> {
        let mut h = BTreeMap::new();
        h.insert(
            "accept".to_owned(),
            HeaderValue::from(req.accept.unwrap_or("application/json")),
        );
        h.insert("user-agent".to_owned(), HeaderValue::from(USER_AGENT));
        if req.body.is_some() {
            h.insert(
                "content-type".to_owned(),
                HeaderValue::from("application/json; charset=utf-8"),
            );
        }
        if let Some(token) = token {
            h.insert(
                "authorization".to_owned(),
                HeaderValue::Secret(token_authorization("token", token.expose())),
            );
        }
        h
    }

    fn reply(r: HttpResponse) -> ApiReply {
        let next_page = next_page_of(r.headers.get("link").map(String::as_str));
        let total = total_of(r.headers.get("x-total-count").map(String::as_str));
        ApiReply {
            status: r.status,
            headers: r.headers,
            body: r.body,
            next_page,
            total,
        }
    }

    fn redirect(
        eps: &Endpoints,
        from: &str,
        r: &HttpResponse,
        method: HttpMethod,
        what: &str,
        hops: u32,
    ) -> Result<String> {
        let fail = |why: &str| redirect_error(what, why, r.status);
        let Some(location) = r.headers.get("location") else {
            return Err(fail("no usable Location"));
        };
        if hops > MAX_REDIRECTS {
            return Err(fail("no usable Location"));
        }
        let to = Url::parse(from)
            .and_then(|base| base.join(location))
            .map_err(|_| fail("malformed Location"))?;
        if to.origin().ascii_serialization() != eps.origin {
            return Err(fail("it leaves the API origin"));
        }
        // Only 307/308 keep the method; a 301/302/303 would turn a write into a GET (or replay
        // it elsewhere), so those are refused for writes.
        let keep = r.status == 307 || r.status == 308;
        if !keep && method != HttpMethod::Get && method != HttpMethod::Head {
            return Err(fail("it would change the method"));
        }
        Ok(to.to_string())
    }

    fn wait_before_retry(
        &self,
        res: &FailedResponse<'_>,
        msg: &ApiMessage,
        attempt: u32,
    ) -> Option<Duration> {
        if is_rate_limited(res, msg) {
            let wait = ms(retry_after_ms(res.headers, self.now_ms()));
            return (wait <= self.deps.retry.max_auto_wait).then_some(wait);
        }
        if RETRYABLE_STATUSES.contains(&res.status) {
            if res.headers.contains_key("retry-after") {
                let wait = ms(retry_after_ms(res.headers, self.now_ms()));
                return (wait <= self.deps.retry.max_auto_wait).then_some(wait);
            }
            return Some(self.backoff(attempt));
        }
        None
    }

    fn backoff(&self, attempt: u32) -> Duration {
        retry::backoff(
            attempt,
            self.deps.retry.base_delay,
            2,
            Some(self.deps.retry.max_delay),
        )
    }

    fn remaining(
        &self,
        deadline: Option<Duration>,
        opts: &CallOptions,
    ) -> Result<Option<Duration>> {
        let Some(deadline) = deadline else {
            return Ok(None);
        };
        match deadline.checked_sub(self.deps.clock.monotonic()) {
            Some(left) if !left.is_zero() => Ok(Some(left)),
            _ => Err(AppError::timeout(opts.timeout.unwrap_or_default())),
        }
    }

    async fn sleep(
        &self,
        wait: Duration,
        opts: &CallOptions,
        deadline: Option<Duration>,
    ) -> Result<()> {
        if let Some(deadline) = deadline
            && self.deps.clock.monotonic() + wait >= deadline
        {
            return Err(AppError::timeout(opts.timeout.unwrap_or_default()));
        }
        retry::sleep(&*self.deps.clock, wait, &opts.cancel).await
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
