//! The HTTP layer of the GitHub adapter (port of `client.ts`): authentication, same-origin
//! redirects, retry with exponential backoff for idempotent requests, rate-limit handling,
//! pagination headers and the status to `AppError` mapping. Every request goes through
//! [`GithubClient::call`].
//!
//! Security: the token is attached only to requests whose URL is under the configured API
//! origin (redirects to other origins are refused, pagination cursors are page numbers, never
//! URLs), is passed to the HTTP port as a `Secret`, and is validated against header injection.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_hosting_common::js::is_js_whitespace;
use gitaverse_hosting_common::json::parse_json;
use gitaverse_hosting_common::retry;
use gitaverse_hosting_common::web::{search_params, token_authorization};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{
    ClockPort, HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
    TokenSource,
};
use serde_json::Value;
use url::Url;

use crate::config::{Endpoints, invalid, is_page_number};
use crate::errors::{
    ApiMessage, FailedResponse, FailureContext, api_message, is_rate_limited, map_failure,
    retry_after_ms,
};

/// Retry tuning (TS `RetryPolicy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RetryPolicy {
    /// Total attempts for an idempotent request.
    pub(crate) max_attempts: u32,
    /// First backoff; doubles per attempt.
    pub(crate) base_delay: Duration,
    /// Backoff cap.
    pub(crate) max_delay: Duration,
    /// A rate-limit wait up to this long is waited out for idempotent requests.
    pub(crate) max_auto_wait: Duration,
}

impl Default for RetryPolicy {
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
    /// Path under the REST base, starting with `/` (already encoded). Ignored when `url` is
    /// set.
    pub(crate) path: Option<String>,
    /// Absolute URL under the API origin (GraphQL).
    pub(crate) url: Option<String>,
    /// Query parameters in order.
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
            path: Some(path.into()),
            url: None,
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
}

const MAX_REDIRECTS: u32 = 3;
const DEFAULT_MAX_BYTES: u64 = 32 * 1024 * 1024;
const RETRYABLE_STATUSES: [u16; 3] = [502, 503, 504];
const USER_AGENT: &str = "gitaverse-hosting-github";

/// `link.split(/,\s*(?=<)/)`: splits at commas followed by optional whitespace and `<`.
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

/// The value of the first `;\s*rel=` parameter of a link part (TS
/// `/;\s*rel=(?:"([^"]*)"|([^\s;,]+))/i`), or `None`.
fn rel_of(part: &str) -> Option<&str> {
    let mut search = part;
    while let Some(semi) = search.find(';') {
        let after = search.get(semi + 1..).unwrap_or_default();
        let value = after.trim_start_matches(is_js_whitespace);
        if value.len() >= 4
            && value
                .get(..4)
                .is_some_and(|p| p.eq_ignore_ascii_case("rel="))
            && let Some(v) = value.get(4..)
        {
            if let Some(quoted) = v.strip_prefix('"')
                && let Some(end) = quoted.find('"')
            {
                return quoted.get(..end);
            }
            let end = v
                .find(|c: char| is_js_whitespace(c) || c == ';' || c == ',')
                .unwrap_or(v.len());
            if end > 0 {
                return v.get(..end);
            }
        }
        search = after;
    }
    None
}

/// Page of `rel="next"` in a `Link` header value, or `None`. The URL's host is ignored: cursors
/// are page numbers only.
pub(crate) fn next_page_of(link: Option<&str>) -> Option<u32> {
    let link = link?;
    for part in split_link(link) {
        let rel = rel_of(part).unwrap_or_default().to_lowercase();
        if !rel.split(is_js_whitespace).any(|r| r == "next") {
            continue;
        }
        let trimmed = part.trim_start_matches(is_js_whitespace);
        let Some(inner) = trimmed.strip_prefix('<') else {
            continue;
        };
        let Some(end) = inner.find('>') else {
            continue;
        };
        let target = inner.get(..end).unwrap_or_default();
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

/// A token that is safe to place into a header value: printable ASCII only, so no whitespace
/// or control characters (header injection) and nothing the HTTP stack would refuse or
/// re-encode.
fn token_ok(token: &str) -> bool {
    !token.is_empty() && token.len() <= 4096 && token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// The GitHub request loop (TS `GithubClient`).
pub(crate) struct GithubClient {
    http: Arc<dyn HttpClientPort>,
    clock: Arc<dyn ClockPort>,
    endpoints: Result<Endpoints>,
    token: Arc<dyn TokenSource>,
    retry: RetryPolicy,
}

impl GithubClient {
    /// A client.
    pub(crate) fn new(
        http: Arc<dyn HttpClientPort>,
        clock: Arc<dyn ClockPort>,
        endpoints: Result<Endpoints>,
        token: Arc<dyn TokenSource>,
        retry: RetryPolicy,
    ) -> Self {
        Self {
            http,
            clock,
            endpoints,
            token,
            retry,
        }
    }

    /// The configured endpoints, or the configuration error.
    pub(crate) fn endpoints(&self) -> &Result<Endpoints> {
        &self.endpoints
    }

    /// The configured GraphQL endpoint, or the configuration error.
    pub(crate) fn graphql_url(&self) -> Result<String> {
        self.endpoints
            .as_ref()
            .map(|e| e.graphql.clone())
            .map_err(Clone::clone)
    }

    /// The wall clock in milliseconds.
    fn now_ms(&self) -> i64 {
        i64::try_from(self.clock.now().as_millis()).unwrap_or(i64::MAX)
    }

    /// Performs `req`; `Ok` only for 2xx statuses.
    ///
    /// Errors: the configuration error, `Cancelled`/`Timeout` from `opts`, `AuthFailed`
    /// without a (valid) token where one is required, `InvalidArgument` for a URL outside the
    /// API origin, `Io` for refused redirects and network failures, and the mapped status
    /// otherwise.
    pub(crate) async fn call(&self, req: &ApiRequest, opts: &CallOptions) -> Result<ApiReply> {
        let eps = self.endpoints.as_ref().map_err(Clone::clone)?;
        opts.cancel.check()?;

        let token = self.token.token(opts).await?;
        if token.is_none() && req.require_auth {
            return Err(no_token(req.what));
        }
        if let Some(t) = &token
            && !token_ok(t.expose())
        {
            return Err(bad_token(req.what));
        }

        let url = Self::url(eps, req)?;
        let deadline = opts.timeout.map(|t| self.clock.monotonic() + t);
        let idempotent = req
            .idempotent
            .unwrap_or(matches!(req.method, HttpMethod::Get | HttpMethod::Head));
        let max_attempts = if idempotent {
            self.retry.max_attempts
        } else {
            1
        };

        let mut hops = 0;
        let mut target = url;
        let mut method = req.method;
        let mut attempt = 1;
        loop {
            let remaining = self.remaining(deadline, opts)?;
            let request = Self::http_request(req, method, &target, token.as_ref());
            let call_opts = CallOptions {
                cancel: opts.cancel.clone(),
                priority: opts.priority,
                timeout: remaining,
                correlation_id: opts.correlation_id.clone(),
            };
            let res = match self.http.request(&request, &call_opts).await {
                Ok(res) => res,
                Err(e) => {
                    if e.code() == ErrorCode::Io && e.is_retryable() && attempt < max_attempts {
                        self.sleep(self.backoff(attempt), opts, deadline).await?;
                        attempt += 1;
                        continue;
                    }
                    return Err(e);
                }
            };

            if (300..400).contains(&res.status) && res.status != 304 {
                hops += 1;
                let (next, next_method) =
                    Self::redirect(eps, &target, &res, method, req.what, hops)?;
                target = next;
                method = next_method;
                // A redirect is not a retry.
                continue;
            }
            if (200..300).contains(&res.status) {
                return Ok(reply(res));
            }

            let failed = FailedResponse {
                status: res.status,
                headers: &res.headers,
                body: &res.body,
            };
            let msg = api_message(&res.body);
            if attempt < max_attempts
                && let Some(wait) = self.wait_before_retry(&failed, &msg, attempt)
            {
                tracing::debug!(
                    status = res.status,
                    attempt,
                    wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                    "github.retry"
                );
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
    /// Errors: `ParseError` on malformed JSON.
    pub(crate) fn json(reply: &ApiReply, what: &str) -> Result<Value> {
        parse_json(&reply.body).ok_or_else(|| {
            AppError::new(
                ErrorCode::ParseError,
                Message::new(
                    "github.badJson",
                    "GitHub sent a malformed JSON response while {what}.",
                )
                .with_param("what", what),
            )
        })
    }

    fn url(eps: &Endpoints, req: &ApiRequest) -> Result<String> {
        let base = if let Some(url) = &req.url {
            if !url.starts_with(&format!("{}/", eps.origin)) {
                return Err(invalid(Message::new(
                    "github.url.origin",
                    "Refusing a request outside the GitHub API origin.",
                )));
            }
            url.clone()
        } else {
            match &req.path {
                Some(path) if path.starts_with('/') => format!("{}{path}", eps.rest),
                _ => {
                    return Err(invalid(Message::new(
                        "github.url.path",
                        "Invalid request path.",
                    )));
                }
            }
        };
        let qs = search_params(req.query.iter().map(|(k, v)| (*k, v.as_str())));
        Ok(if qs.is_empty() {
            base
        } else {
            format!("{base}?{qs}")
        })
    }

    fn http_request(
        req: &ApiRequest,
        method: HttpMethod,
        target: &str,
        token: Option<&Secret>,
    ) -> HttpRequest {
        let mut headers: BTreeMap<String, HeaderValue> = BTreeMap::new();
        headers.insert(
            "accept".to_owned(),
            req.accept.unwrap_or("application/vnd.github+json").into(),
        );
        headers.insert("x-github-api-version".to_owned(), "2022-11-28".into());
        headers.insert("user-agent".to_owned(), USER_AGENT.into());
        if req.body.is_some() {
            headers.insert(
                "content-type".to_owned(),
                "application/json; charset=utf-8".into(),
            );
        }
        if let Some(token) = token {
            headers.insert(
                "authorization".to_owned(),
                token_authorization("Bearer", token.expose()).into(),
            );
        }
        let body = match (&req.body, method) {
            (Some(body), m) if m != HttpMethod::Get => Some(HttpBody::Text(body.to_string())),
            _ => None,
        };
        HttpRequest {
            method,
            url: target.to_owned(),
            headers,
            body,
            max_response_bytes: Some(req.max_response_bytes.unwrap_or(DEFAULT_MAX_BYTES)),
            follow_redirects: false,
        }
    }

    fn redirect(
        eps: &Endpoints,
        from: &str,
        res: &HttpResponse,
        method: HttpMethod,
        what: &str,
        hops: u32,
    ) -> Result<(String, HttpMethod)> {
        let fail = |why: &str| {
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "github.redirect",
                    "Refused a redirect from GitHub while {what}: {why}",
                )
                .with_param("what", what)
                .with_param("why", why),
            )
            .with_detail("status", u32::from(res.status))
        };
        let Some(location) = res.headers.get("location") else {
            return Err(fail("no usable Location"));
        };
        if hops > MAX_REDIRECTS {
            return Err(fail("no usable Location"));
        }
        let Ok(to) = Url::parse(from).and_then(|base| base.join(location)) else {
            return Err(fail("malformed Location"));
        };
        if to.origin().ascii_serialization() != eps.origin {
            return Err(fail("it leaves the API origin"));
        }
        // 301/302/303 turn other methods into GET in browsers; the GitHub API uses 301 for
        // renamed repositories (GET) and 307/308 for the rest, which keep the method.
        let keep = res.status == 307 || res.status == 308;
        if !keep && method != HttpMethod::Get && method != HttpMethod::Head {
            return Err(fail("it would change the method"));
        }
        Ok((to.into(), method))
    }

    fn wait_before_retry(
        &self,
        res: &FailedResponse<'_>,
        msg: &ApiMessage,
        attempt: u32,
    ) -> Option<Duration> {
        let rate_limit_wait = || {
            let wait = Duration::from_millis(retry_after_ms(res.headers, self.now_ms()));
            (wait <= self.retry.max_auto_wait).then_some(wait)
        };
        if is_rate_limited(res, msg) {
            return rate_limit_wait();
        }
        if RETRYABLE_STATUSES.contains(&res.status) {
            if res.headers.contains_key("retry-after") {
                return rate_limit_wait();
            }
            return Some(self.backoff(attempt));
        }
        None
    }

    fn backoff(&self, attempt: u32) -> Duration {
        retry::backoff(
            attempt,
            self.retry.base_delay,
            2,
            Some(self.retry.max_delay),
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
        match deadline.checked_sub(self.clock.monotonic()) {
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
            && self.clock.monotonic() + wait >= deadline
        {
            return Err(AppError::timeout(opts.timeout.unwrap_or_default()));
        }
        retry::sleep(&*self.clock, wait, &opts.cancel).await
    }
}

fn reply(res: HttpResponse) -> ApiReply {
    let next_page = next_page_of(res.headers.get("link").map(String::as_str));
    ApiReply {
        status: res.status,
        headers: res.headers,
        body: res.body,
        next_page,
    }
}

fn no_token(what: &str) -> AppError {
    AppError::new(
        ErrorCode::AuthFailed,
        Message::new(
            "github.noToken",
            "Signing in to GitHub is required for {what}.",
        )
        .with_param("what", what),
    )
    .with_detail("what", what)
}

fn bad_token(what: &str) -> AppError {
    AppError::new(
        ErrorCode::AuthFailed,
        Message::new(
            "github.badToken",
            "The stored GitHub token is malformed (whitespace or control characters) while \
             {what}.",
        )
        .with_param("what", what),
    )
    .with_detail("what", what)
}

#[cfg(test)]
mod tests;
