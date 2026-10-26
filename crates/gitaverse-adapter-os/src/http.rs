//! `HttpClientPort` on `ureq`, run on the `blocking` thread pool (port of
//! `http/node-http-client.ts`, ADR-0005).

use std::collections::BTreeMap;
use std::fmt;
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, TimerSource};
use gitaverse_ports::{
    HeaderValue, HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
};
use url::Url;

use crate::clock::SystemClock;
use crate::internal::errors::errno_name;
use crate::internal::lock;
use crate::internal::scope::CallScope;

#[path = "http_proxy.rs"]
mod proxy;

use proxy::Tunnel;

/// Options of [`OsHttpClient`].
#[derive(Clone)]
pub struct OsHttpClientOptions {
    /// Sent as `User-Agent` unless the request sets one.
    pub user_agent: String,
    /// `http://` proxy URL (credentials allowed: `http://user:pass@host:port`); every request
    /// tunnels through it with `CONNECT`.
    pub proxy: Option<String>,
    /// Default deadline per request, redirects and body included (default 30 s).
    pub timeout: Option<Duration>,
    /// PEM file of trusted CA certificates; replaces the operating system's trust store.
    pub ca_file: Option<PathBuf>,
    /// Clock of the deadline (default: a [`SystemClock`]).
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl OsHttpClientOptions {
    /// Options with `user_agent` and the defaults otherwise.
    pub fn new(user_agent: impl Into<String>) -> Self {
        Self {
            user_agent: user_agent.into(),
            proxy: None,
            timeout: None,
            ca_file: None,
            clock: None,
        }
    }
}

impl fmt::Debug for OsHttpClientOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsHttpClientOptions")
            .field("user_agent", &self.user_agent)
            .field(
                "proxy",
                &self.proxy.as_ref().map(|p| gitaverse_kernel::redact(p)),
            )
            .field("timeout", &self.timeout)
            .field("ca_file", &self.ca_file)
            .finish_non_exhaustive()
    }
}

const MAX_REDIRECTS: usize = 10;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];
const CREDENTIAL_HEADERS: [&str; 3] = ["authorization", "cookie", "proxy-authorization"];
const READ_CHUNK: usize = 64 * 1024;

fn invalid_url(url: &str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new("error.http.invalidUrl", "Invalid URL: {url}").with_param("url", url),
    )
    .with_detail("url", url)
}

fn io_error(key: &'static str, fallback: &'static str, url: &str) -> AppError {
    AppError::new(
        ErrorCode::Io,
        Message::new(key, fallback).with_param("url", url),
    )
    .retryable(true)
    .with_detail("url", url)
}

fn closed_error(url: &str) -> AppError {
    io_error(
        "error.http.closed",
        "The HTTP client is closed ({url}).",
        url,
    )
}

fn parse_http_url(raw: &str, base: Option<&Url>) -> Result<Url> {
    let parsed = match base {
        Some(base) => base.join(raw),
        None => Url::parse(raw),
    };
    match parsed {
        Ok(url) if url.scheme() == "http" || url.scheme() == "https" => Ok(url),
        _ => Err(invalid_url(raw)),
    }
}

/// HTTP(S) client with proxy and CA support (ADR-0005).
///
/// - A proxy is reached with `CONNECT` for every request; its URL's user name and password are
///   percent-decoded before they are sent as `Proxy-Authorization: Basic` (as undici does).
/// - TLS is rustls with the ring provider; the trust roots are the operating system's store,
///   or exactly the certificates of `ca_file` (as Node's `ca` option replaced the defaults).
/// - Redirects are followed by the adapter (at most 10), so `HttpResponse::url` is the final
///   URL; 303 (and 301/302 for `POST`) switch to `GET` without a body, and credential headers
///   are dropped when a redirect leaves the origin.
/// - The deadline (`opts.timeout`, else the options' `timeout`) covers the whole exchange,
///   body included. `Cancelled` and `Timeout` return at once; the request's pool thread stops
///   at its next read or at the deadline.
/// - Environment proxies (`HTTP_PROXY`, ...) are ignored, as in TypeScript; no response
///   decompression.
pub struct OsHttpClient {
    options: OsHttpClientOptions,
    clock: Arc<dyn TimerSource>,
    /// Built on first use (and again after a failed build).
    agent: Mutex<Option<ureq::Agent>>,
    closed: AtomicBool,
}

impl fmt::Debug for OsHttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsHttpClient")
            .field("options", &self.options)
            .field("closed", &self.closed.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl OsHttpClient {
    /// A client with `options`.
    pub fn new(options: OsHttpClientOptions) -> Self {
        let clock = options
            .clock
            .clone()
            .unwrap_or_else(|| Arc::new(SystemClock::new()));
        Self {
            options,
            clock,
            agent: Mutex::new(None),
            closed: AtomicBool::new(false),
        }
    }

    /// Closes pooled connections; later requests fail with `Io`. Idempotent.
    pub fn dispose(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let agent = lock(&self.agent).take();
        drop(agent);
    }

    async fn agent(&self, url: &str) -> Result<ureq::Agent> {
        if let Some(agent) = lock(&self.agent).as_ref() {
            return Ok(agent.clone());
        }
        // The CA file is read on the blocking pool (coding standards §9). A failed
        // configuration (unreadable CA file) is retried on the next request, as the TypeScript
        // client did.
        let pem = match &self.options.ca_file {
            None => None,
            Some(path) => {
                let path = path.clone();
                Some(blocking::unblock(move || read_ca_file(&path)).await?)
            }
        };
        let agent = build_agent(&self.options, pem.as_deref())?;
        let mut slot = lock(&self.agent);
        if self.closed.load(Ordering::SeqCst) {
            return Err(closed_error(url));
        }
        Ok(slot.get_or_insert(agent).clone())
    }

    async fn send(&self, request: &HttpRequest, opts: &CallOptions) -> Result<HttpResponse> {
        let first = parse_http_url(&request.url, None)?;
        if self.closed.load(Ordering::SeqCst) {
            return Err(closed_error(&request.url));
        }
        let scope = CallScope::new(
            opts,
            self.clock.as_ref(),
            Some(self.options.timeout.unwrap_or(DEFAULT_TIMEOUT)),
        );
        if let Some(reason) = scope.aborted() {
            return Err(reason);
        }
        let agent = self.agent(&request.url).await?;
        let deadline = opts
            .timeout
            .or(self.options.timeout)
            .unwrap_or(DEFAULT_TIMEOUT);
        let started = self.clock.now();
        let stop = Arc::new(AtomicBool::new(false));
        let job = Exchange {
            agent,
            original_url: request.url.clone(),
            url: first,
            method: request.method,
            body: request.body.clone(),
            headers: initial_headers(request, &self.options.user_agent),
            follow: request.follow_redirects,
            limit: request.max_response_bytes,
            deadline,
            stop: Arc::clone(&stop),
        };
        let clock = Arc::clone(&self.clock);
        let remaining = move || deadline.saturating_sub(clock.now().saturating_sub(started));
        let work = blocking::unblock(move || job.run(&remaining));
        let cancelled = scope.token().cancelled();
        let outcome = futures_lite::future::or(work, async { Err(cancelled.await) }).await;
        stop.store(true, Ordering::SeqCst);
        match outcome {
            Ok(response) => Ok(response),
            // A failure caused by our deadline or the caller is reported as such.
            Err(e) => Err(scope.aborted().unwrap_or(e)),
        }
    }
}

fn initial_headers(request: &HttpRequest, user_agent: &str) -> Vec<(String, HeaderValue)> {
    let mut headers: Vec<(String, HeaderValue)> = Vec::new();
    for (name, value) in &request.headers {
        let name = name.to_ascii_lowercase();
        headers.retain(|(n, _)| *n != name);
        headers.push((name, value.clone()));
    }
    if !headers.iter().any(|(n, _)| n == "user-agent") {
        headers.push(("user-agent".to_owned(), HeaderValue::from(user_agent)));
    }
    headers
}

/// Reads the CA file (blocking).
fn read_ca_file(path: &std::path::Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| {
        let p = path.to_string_lossy();
        AppError::new(
            ErrorCode::Io,
            Message::new("error.http.caFile", "Could not read the CA file {path}.")
                .with_param("path", p.as_ref()),
        )
        .with_path(p.as_ref())
        .with_cause(&e)
    })
}

/// The agent of `options`; `ca_pem` is the content of `options.ca_file` when it is set.
fn build_agent(options: &OsHttpClientOptions, ca_pem: Option<&[u8]>) -> Result<ureq::Agent> {
    let roots = match ca_pem {
        None => ureq::tls::RootCerts::PlatformVerifier,
        Some(pem) => {
            let certs: Vec<ureq::tls::Certificate<'static>> = ureq::tls::parse_pem(pem)
                .filter_map(|item| match item {
                    Ok(ureq::tls::PemItem::Certificate(cert)) => Some(cert),
                    _ => None,
                })
                .collect();
            ureq::tls::RootCerts::new_with_certs(&certs)
        }
    };
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(roots)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    let tunnel = match &options.proxy {
        None => None,
        Some(raw) => {
            // The proxy URL may carry credentials: errors name its redacted form.
            let invalid = || invalid_url(&gitaverse_kernel::redact(raw));
            let parsed = parse_http_url(raw, None).map_err(|_| invalid())?;
            if parsed.scheme() != "http" {
                return Err(invalid());
            }
            Some(Tunnel::new(&parsed).ok_or_else(invalid)?)
        }
    };
    // ureq's own proxy stays off (also the environment's, as in TypeScript): `Tunnel` does the
    // `CONNECT` itself so that it can send percent-decoded credentials.
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .user_agent(ureq::config::AutoHeaderValue::None)
        .accept(ureq::config::AutoHeaderValue::None)
        .tls_config(tls)
        .build();
    Ok(match tunnel {
        None => ureq::Agent::new_with_config(config),
        Some(tunnel) => tunnel.agent(config),
    })
}

/// One request with its redirects, run on a `blocking` thread.
struct Exchange {
    agent: ureq::Agent,
    original_url: String,
    url: Url,
    method: HttpMethod,
    body: Option<HttpBody>,
    headers: Vec<(String, HeaderValue)>,
    follow: bool,
    limit: Option<u64>,
    /// The whole exchange's deadline (for ureq's own timeout errors).
    deadline: Duration,
    /// Set when the caller gave up: the body read stops at the next chunk.
    stop: Arc<AtomicBool>,
}

fn network_error(url: &str, e: &ureq::Error, deadline: Duration) -> AppError {
    if matches!(e, ureq::Error::Timeout(_)) {
        return AppError::timeout(deadline);
    }
    let mut error = io_error("error.http.network", "The request to {url} failed.", url);
    if let ureq::Error::Io(io) = e
        && let Some(errno) = errno_name(io)
    {
        error = error.with_detail("errno", errno);
    }
    error.with_cause(e)
}

impl Exchange {
    fn run(mut self, remaining: &(dyn Fn() -> Duration + Send + Sync)) -> Result<HttpResponse> {
        for redirects in 0.. {
            let mut builder = ureq::http::Request::builder()
                .method(self.method.as_str())
                .uri(self.url.as_str());
            for (name, value) in &self.headers {
                let value = match value {
                    HeaderValue::Plain(text) => text.as_str(),
                    HeaderValue::Secret(secret) => secret.expose(),
                };
                builder = builder.header(name.as_str(), value);
            }
            let timeout = Some(remaining());
            let sent = match self.body.as_ref() {
                None => builder.body(()).map(|r| {
                    let r = self
                        .agent
                        .configure_request(r)
                        .timeout_global(timeout)
                        .build();
                    self.agent.run(r)
                }),
                Some(body) => builder.body(body.as_bytes().to_vec()).map(|r| {
                    let r = self
                        .agent
                        .configure_request(r)
                        .timeout_global(timeout)
                        .build();
                    self.agent.run(r)
                }),
            };
            let response =
                sent.map_err(|_| invalid_url(&self.original_url))?
                    .map_err(|e| match e {
                        ureq::Error::BadUri(_) | ureq::Error::Http(_) => {
                            invalid_url(&self.original_url)
                        }
                        other => network_error(&self.original_url, &other, self.deadline),
                    })?;
            let status = response.status().as_u16();
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            if self.follow
                && REDIRECT_STATUSES.contains(&status)
                && let Some(location) = location
            {
                drop(response);
                if redirects >= MAX_REDIRECTS {
                    return Err(io_error(
                        "error.http.redirects",
                        "Too many redirects from {url}.",
                        &self.original_url,
                    ));
                }
                let next = parse_http_url(&location, Some(&self.url))?;
                if status == 303
                    || ((status == 301 || status == 302) && self.method == HttpMethod::Post)
                {
                    if self.method != HttpMethod::Head {
                        self.method = HttpMethod::Get;
                    }
                    self.body = None;
                    self.headers
                        .retain(|(n, _)| n != "content-type" && n != "content-length");
                }
                if next.origin() != self.url.origin() {
                    self.headers
                        .retain(|(n, _)| !CREDENTIAL_HEADERS.contains(&n.as_str()));
                }
                self.url = next;
                continue;
            }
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
            let body = self.read_body(response)?;
            return Ok(HttpResponse {
                status,
                headers,
                body,
                url: self.url.to_string(),
            });
        }
        Err(io_error(
            "error.http.redirects",
            "Too many redirects from {url}.",
            &self.original_url,
        ))
    }

    fn read_body(&self, response: ureq::http::Response<ureq::Body>) -> Result<Vec<u8>> {
        let too_large = || {
            io_error(
                "error.http.tooLarge",
                "The response from {url} exceeds the size limit.",
                self.url.as_str(),
            )
        };
        // ureq fails a read once `limit` bytes were read, even at the end of the body, so read
        // one byte more than allowed and compare.
        let limit = self.limit.map_or(u64::MAX, |l| l.saturating_add(1));
        let mut reader = response
            .into_body()
            .into_with_config()
            .limit(limit)
            .reader();
        let mut out = Vec::new();
        let mut chunk = vec![0u8; READ_CHUNK];
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return Err(AppError::cancelled());
            }
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    out.extend_from_slice(chunk.get(..n).unwrap_or_default());
                    if self
                        .limit
                        .is_some_and(|max| u64::try_from(out.len()).map_or(true, |len| len > max))
                    {
                        return Err(too_large());
                    }
                }
                Err(e) => {
                    let inner = e
                        .get_ref()
                        .and_then(|inner| inner.downcast_ref::<ureq::Error>());
                    match inner {
                        Some(ureq::Error::BodyExceedsLimit(_)) => return Err(too_large()),
                        Some(ureq::Error::Timeout(_)) => {
                            return Err(AppError::timeout(self.deadline));
                        }
                        _ => {}
                    }
                    if e.kind() == std::io::ErrorKind::TimedOut {
                        return Err(AppError::timeout(self.deadline));
                    }
                    let mut error = io_error(
                        "error.http.network",
                        "The request to {url} failed.",
                        &self.original_url,
                    );
                    if let Some(errno) = errno_name(&e) {
                        error = error.with_detail("errno", errno);
                    }
                    return Err(error.with_cause(&e));
                }
            }
        }
        Ok(out)
    }
}

impl HttpClientPort for OsHttpClient {
    /// # Errors
    ///
    /// `InvalidArgument` for a malformed or non-HTTP URL (also a redirect target or the proxy
    /// URL), `Timeout`, `Cancelled`, `Io` for network failures (`retryable`), too many
    /// redirects, a body above `max_response_bytes`, an unreadable CA file or a disposed client.
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(self.send(request, opts))
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
