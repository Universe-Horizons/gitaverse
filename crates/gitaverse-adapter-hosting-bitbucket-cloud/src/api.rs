//! The HTTP layer of the adapter (TS `api.ts`): authentication, same-origin redirect handling,
//! retry with backoff for idempotent requests, and decoding. Nothing here knows Bitbucket
//! resources.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_hosting_common::json::parse_json;
use gitaverse_hosting_common::retry;
use gitaverse_hosting_common::web::{basic_authorization, token_authorization};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result, Secret, TimerSource};
use gitaverse_ports::{
    ClockPort, HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
    ProviderContext, TokenSource,
};
use serde_json::Value;
use url::Url;

use crate::errors::{error_from_response, is_rate_limited, retry_after_ms};

/// Default API root of Bitbucket Cloud.
pub const DEFAULT_API_BASE: &str = "https://api.bitbucket.org/2.0";

const MAX_ATTEMPTS: u32 = 3;
const BACKOFF_BASE: Duration = Duration::from_millis(200);
const BACKOFF_FACTOR: u32 = 4;
/// A server-requested wait longer than this is reported instead of slept through.
const MAX_INLINE_WAIT_MS: i64 = 5000;
const MAX_REDIRECTS: usize = 5;
/// Default response cap.
pub(crate) const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Response cap of a pull request diff.
pub(crate) const MAX_DIFF_BYTES: u64 = 64 * 1024 * 1024;

const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// The `Authorization` header for a stored token (TS `authorization`). A token containing `:`
/// is an app password (`username:app_password`, HTTP Basic); anything else is an OAuth access
/// token (Bearer). The value is a [`Secret`], so logs and errors never show it.
pub(crate) fn authorization(token: &Secret) -> Secret {
    let raw = token.expose();
    if raw.contains(':') {
        basic_authorization(raw)
    } else {
        token_authorization("Bearer", raw)
    }
}

/// One request of the adapter. `url` is absolute and must be on the API origin.
#[derive(Debug, Clone)]
pub(crate) struct ApiRequest {
    pub(crate) method: HttpMethod,
    pub(crate) url: String,
    pub(crate) body: Option<String>,
    pub(crate) content_type: Option<&'static str>,
    pub(crate) accept: Option<&'static str>,
    pub(crate) max_bytes: Option<u64>,
    /// Retry transient failures (`None`: GET and HEAD only).
    pub(crate) retry: Option<bool>,
}

impl ApiRequest {
    /// A request without body or options.
    pub(crate) fn new(method: HttpMethod, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            body: None,
            content_type: None,
            accept: None,
            max_bytes: None,
            retry: None,
        }
    }

    /// A GET request.
    pub(crate) fn get(url: impl Into<String>) -> Self {
        Self::new(HttpMethod::Get, url)
    }
}

/// The authenticated HTTP client of one provider connection (TS `BitbucketApi`).
pub(crate) struct BitbucketApi {
    http: Arc<dyn HttpClientPort>,
    clock: Arc<dyn ClockPort>,
    token: Arc<dyn TokenSource>,
    /// The parsed API root; `None` when the configured base URL does not parse, in which case
    /// every request is refused as off the API (TS throws from the constructor).
    base: Option<Url>,
    root: String,
}

impl BitbucketApi {
    /// The client for `ctx`, rooted at `base_url` (trailing slashes ignored).
    pub(crate) fn new(ctx: &ProviderContext, base_url: &str) -> Self {
        let trimmed = base_url.trim_end_matches('/');
        let base = Url::parse(trimmed).ok();
        let root = base.as_ref().map_or_else(
            || trimmed.to_owned(),
            |u| u.as_str().trim_end_matches('/').to_owned(),
        );
        Self {
            http: Arc::clone(&ctx.http),
            clock: Arc::clone(&ctx.clock),
            token: Arc::clone(&ctx.token),
            base,
            root,
        }
    }

    /// The API root without a trailing slash.
    pub(crate) fn root(&self) -> &str {
        &self.root
    }

    /// The clock of the connection.
    pub(crate) fn clock(&self) -> &dyn ClockPort {
        self.clock.as_ref()
    }

    /// The wall clock in milliseconds since the Unix epoch (TS `clock.now()`).
    pub(crate) fn now_ms(&self) -> i64 {
        i64::try_from(self.clock.now().as_millis()).unwrap_or(i64::MAX)
    }

    /// The access token of a request.
    pub(crate) async fn token(&self, o: &CallOptions) -> Result<Option<Secret>> {
        self.token.token(o).await
    }

    /// Builds an API URL from already-encoded path segments and query pairs (repeated keys
    /// allowed), serialised as `URLSearchParams` does.
    pub(crate) fn url(&self, path: &str, query: &[(&str, String)]) -> String {
        let joined = format!("{}{path}", self.root);
        let Ok(mut url) = Url::parse(&joined) else {
            return joined;
        };
        if !query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())));
        }
        url.into()
    }

    /// Whether `candidate` is under the API root (same origin, no credentials, path prefix).
    pub(crate) fn is_api_url(&self, candidate: &str) -> bool {
        let (Some(base), Ok(url)) = (&self.base, Url::parse(candidate)) else {
            return false;
        };
        let base_path = base.path();
        url.origin() == base.origin()
            && url.username().is_empty()
            && url.password().is_none()
            && (url.path() == base_path
                || url
                    .path()
                    .strip_prefix(base_path)
                    .is_some_and(|rest| rest.starts_with('/')))
    }

    /// A short label for diagnostics: method and path without query or origin.
    pub(crate) fn label(method: HttpMethod, url: &str) -> String {
        let path = Url::parse(url).map_or_else(|_| url.to_owned(), |u| u.path().to_owned());
        format!("{} {path}", method.as_str())
    }

    /// Sleeps on the clock (TS `sleep`).
    ///
    /// # Errors
    ///
    /// The cancellation reason when `o.cancel` fires first.
    pub(crate) async fn sleep(&self, delay: Duration, o: &CallOptions) -> Result<()> {
        let timers: &dyn TimerSource = self.clock.as_ref();
        retry::sleep(timers, delay, &o.cancel).await
    }

    async fn headers(
        &self,
        req: &ApiRequest,
        o: &CallOptions,
    ) -> Result<BTreeMap<String, HeaderValue>> {
        let mut headers = BTreeMap::new();
        headers.insert(
            "accept".to_owned(),
            HeaderValue::from(req.accept.unwrap_or("application/json")),
        );
        headers.insert("user-agent".to_owned(), HeaderValue::from("gitaverse"));
        if let Some(content_type) = req.content_type {
            headers.insert("content-type".to_owned(), HeaderValue::from(content_type));
        }
        if let Some(token) = self.token(o).await? {
            headers.insert(
                "authorization".to_owned(),
                HeaderValue::Secret(authorization(&token)),
            );
        }
        Ok(headers)
    }

    /// Sends one request (TS `raw`). Any HTTP status is `Ok` (after retries); transport
    /// failures, cancellation, a refused redirect and token errors are `Err`. Redirects are
    /// followed only for GET and HEAD and only within the API origin, so credentials never
    /// leave it.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a URL off the API, `Io` for transport failures and refused
    /// redirects, the token source's errors, `Cancelled`/`Timeout` from `o`.
    pub(crate) async fn raw(&self, req: &ApiRequest, o: &CallOptions) -> Result<HttpResponse> {
        if !self.is_api_url(&req.url) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "hosting.bitbucketCloud.foreignUrl",
                    "The URL is not on the Bitbucket Cloud API.",
                ),
            ));
        }
        let retry = req
            .retry
            .unwrap_or(matches!(req.method, HttpMethod::Get | HttpMethod::Head));
        let attempts = if retry { MAX_ATTEMPTS } else { 1 };
        let mut attempt = 1;
        loop {
            o.cancel.check()?;
            let last = self.once(req, o).await;
            if attempt >= attempts {
                return last;
            }
            let wait = match &last {
                Err(e) => {
                    if e.code() != ErrorCode::Io || !e.is_retryable() {
                        return last;
                    }
                    retry::backoff(attempt, BACKOFF_BASE, BACKOFF_FACTOR, None)
                }
                Ok(res) if is_rate_limited(res) || matches!(res.status, 502..=504) => {
                    let asked = retry_after_ms(&res.headers, self.now_ms());
                    match asked {
                        Some(ms) if ms > MAX_INLINE_WAIT_MS => return last,
                        None if is_rate_limited(res) => return last,
                        Some(ms) => Duration::from_millis(u64::try_from(ms).unwrap_or(0)),
                        None => retry::backoff(attempt, BACKOFF_BASE, BACKOFF_FACTOR, None),
                    }
                }
                Ok(_) => return last,
            };
            tracing::debug!(
                request = %Self::label(req.method, &req.url),
                attempt,
                wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                "bitbucket request retry"
            );
            self.sleep(wait, o).await?;
            attempt += 1;
        }
    }

    async fn once(&self, req: &ApiRequest, o: &CallOptions) -> Result<HttpResponse> {
        let headers = self.headers(req, o).await?;
        let mut url = req.url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let out = HttpRequest {
                method: req.method,
                url: url.clone(),
                headers: headers.clone(),
                body: req.body.clone().map(HttpBody::Text),
                max_response_bytes: Some(req.max_bytes.unwrap_or(MAX_JSON_BYTES)),
                follow_redirects: false,
            };
            let res = self.http.request(&out, o).await?;
            let Some(location) = res.headers.get("location") else {
                return Ok(res);
            };
            if !REDIRECT_STATUSES.contains(&res.status)
                || !matches!(req.method, HttpMethod::Get | HttpMethod::Head)
            {
                return Ok(res);
            }
            let Some(next) = Url::parse(&url)
                .ok()
                .and_then(|current| current.join(location).ok())
            else {
                return Ok(res);
            };
            let next: String = next.into();
            if !self.is_api_url(&next) {
                return Err(AppError::new(
                    ErrorCode::Io,
                    Message::new(
                        "hosting.bitbucketCloud.foreignRedirect",
                        "Refused a redirect away from the Bitbucket Cloud API.",
                    ),
                )
                .retryable(false)
                .with_detail("status", u32::from(res.status)));
            }
            url = next;
        }
        Err(AppError::new(
            ErrorCode::Io,
            Message::new(
                "hosting.bitbucketCloud.redirectLoop",
                "Too many redirects from Bitbucket Cloud.",
            ),
        )
        .retryable(false))
    }

    /// [`raw`](Self::raw) plus mapping of non-2xx answers to errors (TS `ok`).
    ///
    /// # Errors
    ///
    /// Those of `raw`, and the mapped status (see `errors.rs`).
    pub(crate) async fn ok(&self, req: &ApiRequest, o: &CallOptions) -> Result<HttpResponse> {
        let res = self.raw(req, o).await?;
        if !(200..300).contains(&res.status) {
            return Err(error_from_response(
                &res,
                self.now_ms(),
                &Self::label(req.method, &req.url),
            ));
        }
        Ok(res)
    }

    /// [`ok`](Self::ok) plus JSON decoding (TS `json`).
    ///
    /// # Errors
    ///
    /// Those of `ok`; `ParseError` for an empty or malformed body.
    pub(crate) async fn json(&self, req: &ApiRequest, o: &CallOptions) -> Result<Value> {
        let res = self.ok(req, o).await?;
        parse_json(&res.body).ok_or_else(|| Self::parse_error(req.method, &req.url, None))
    }

    /// The error for a response that is not what Bitbucket documents (TS `parseError`);
    /// `what` defaults to `an unexpected response`.
    pub(crate) fn parse_error(method: HttpMethod, url: &str, what: Option<&str>) -> AppError {
        AppError::new(
            ErrorCode::ParseError,
            Message::new(
                "hosting.bitbucketCloud.parse",
                "Bitbucket Cloud sent {what}.",
            )
            .with_param("what", what.unwrap_or("an unexpected response")),
        )
        .with_detail("request", Self::label(method, url))
    }

    /// A write with an optional JSON body (TS `send`): `None` for 204 and empty bodies.
    ///
    /// # Errors
    ///
    /// Those of `ok`; `ParseError` for a body that is not JSON.
    pub(crate) async fn send(
        &self,
        method: HttpMethod,
        url: &str,
        body: Option<&Value>,
        o: &CallOptions,
    ) -> Result<Option<Value>> {
        let mut req = ApiRequest::new(method, url);
        if let Some(body) = body {
            req.body = Some(body.to_string());
            req.content_type = Some("application/json");
        }
        let res = self.ok(&req, o).await?;
        if res.status == 204 || res.body.is_empty() {
            return Ok(None);
        }
        parse_json(&res.body)
            .map(Some)
            .ok_or_else(|| Self::parse_error(method, url, None))
    }
}

#[cfg(test)]
mod tests;
