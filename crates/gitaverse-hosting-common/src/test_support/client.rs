//! A plain-HTTP `HttpClientPort` for integration tests (port of the TS
//! `__fixtures__/undici-http*.ts` clients of the hosting packages).

use std::collections::BTreeMap;
use std::time::Duration;

use futures_lite::future::or;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{HeaderValue, HttpClientPort, HttpRequest, HttpResponse};
use url::Url;

/// Body cap when the request sets none (TS Azure fixture `defaultMax`).
const DEFAULT_MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// An `HttpClientPort` over `ureq` without TLS, proxy or redirects, as the TS hosting tests'
/// undici clients behave:
///
/// - redirects are never followed (the adapters handle them), whatever
///   `follow_redirects` says, and the response `url` is the request URL;
/// - `Secret` header values are sent as they are; response header names are lower case and
///   repeated headers are joined with `, `;
/// - a body above `max_response_bytes` (default 64 MiB) is `Io` (not retryable);
/// - `opts.timeout` is `Timeout`, a cancelled `opts.cancel` its reason (checked first), a
///   malformed URL `InvalidArgument` and any network failure `Io` (retryable).
///
/// Each request runs on the `blocking` thread pool; a cancelled request returns at once and its
/// thread ends when the server answers or closes the connection.
#[derive(Debug, Clone, Copy, Default)]
pub struct TestHttpClient;

impl TestHttpClient {
    /// A client.
    pub fn new() -> Self {
        Self
    }
}

impl HttpClientPort for TestHttpClient {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            opts.cancel.check()?;
            if Url::parse(&request.url).is_err() {
                return Err(test_error(ErrorCode::InvalidArgument, "bad url"));
            }
            let owned = request.clone();
            let timeout = opts.timeout;
            let work = blocking::unblock(move || send(&owned, timeout));
            let cancelled = opts.cancel.cancelled();
            or(work, async { Err(cancelled.await) }).await
        })
    }
}

fn test_error(code: ErrorCode, what: &str) -> AppError {
    let key = match code {
        ErrorCode::InvalidArgument => "test.http.InvalidArgument",
        _ => "test.http.Io",
    };
    AppError::new(code, Message::new(key, what.to_owned()))
}

/// Performs `request` synchronously (on a `blocking` thread).
fn send(request: &HttpRequest, timeout: Option<Duration>) -> Result<HttpResponse> {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .user_agent(ureq::config::AutoHeaderValue::None)
        .timeout_global(timeout)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut builder = ureq::http::Request::builder()
        .method(request.method.as_str())
        .uri(request.url.as_str());
    for (name, value) in &request.headers {
        let value = match value {
            HeaderValue::Plain(text) => text.as_str(),
            HeaderValue::Secret(secret) => secret.expose(),
        };
        builder = builder.header(name.as_str(), value);
    }
    let response = match &request.body {
        None => builder
            .body(())
            .map_err(|e| invalid_request(&e))
            .and_then(|r| agent.run(r).map_err(|e| network_error(&e, timeout))),
        Some(body) => builder
            .body(body.as_bytes().to_vec())
            .map_err(|e| invalid_request(&e))
            .and_then(|r| agent.run(r).map_err(|e| network_error(&e, timeout))),
    }?;
    let status = response.status().as_u16();
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in response.headers() {
        let value = String::from_utf8_lossy(value.as_bytes());
        headers
            .entry(name.as_str().to_ascii_lowercase())
            .and_modify(|v| {
                v.push_str(", ");
                v.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    let limit = request
        .max_response_bytes
        .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    // ureq fails a read once `limit` bytes were read, even at the end of the body, so read one
    // byte more than allowed and compare.
    let too_large = || test_error(ErrorCode::Io, "response too large");
    let body = response
        .into_body()
        .with_config()
        .limit(limit.saturating_add(1))
        .read_to_vec()
        .map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => too_large(),
            other => network_error(&other, timeout),
        })?;
    if u64::try_from(body.len()).map_or(true, |len| len > limit) {
        return Err(too_large());
    }
    Ok(HttpResponse {
        status,
        headers,
        body,
        url: request.url.clone(),
    })
}

fn invalid_request(error: &ureq::http::Error) -> AppError {
    test_error(ErrorCode::InvalidArgument, &format!("bad request: {error}"))
}

fn network_error(error: &ureq::Error, timeout: Option<Duration>) -> AppError {
    match (error, timeout) {
        (ureq::Error::Timeout(_), Some(timeout)) => AppError::timeout(timeout),
        _ => test_error(ErrorCode::Io, &format!("network: {error}")).retryable(true),
    }
}
