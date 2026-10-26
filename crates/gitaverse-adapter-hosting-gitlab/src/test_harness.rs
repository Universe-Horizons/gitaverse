//! Test harness (port of `__fixtures__/harness.ts` and `__fixtures__/load.ts`): a GitLab
//! connection over `FakeHttpClient` routed by method and API path, recorded payloads read in
//! place from the TypeScript package, and small assertion helpers.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::{block_on, or};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, MessageParam, Priority, Result, Secret,
};
use gitaverse_ports::{
    HeaderValue, HostedRepoId, HostingProviderPort, HttpClientPort, HttpMethod, HttpRequest,
    HttpResponse, ProviderContext, ProviderFactory, TokenSource,
};
use gitaverse_testing::{
    FakeClock, FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpRouteAnswer,
};
use serde_json::Value;
use url::Url;

use crate::{GitlabProviderOptions, RetryPolicy, create_gitlab_provider};

pub(crate) const FAKE_TOKEN: &str = "glpat-FAKE-token-0000";

/// `acme/platform/app` on gitlab.com.
pub(crate) fn repo_id() -> HostedRepoId {
    HostedRepoId {
        host: "gitlab.com".to_owned(),
        owner: "acme/platform".to_owned(),
        name: "app".to_owned(),
    }
}

/// Path of [`repo_id`] below the API root.
pub(crate) const PROJECT_API: &str = "projects/acme%2Fplatform%2Fapp";

// --- payloads (TS `load.ts`) -------------------------------------------------------------------

fn package_src() -> PathBuf {
    gitaverse_test_support::ts_package_dir("adapter-hosting-gitlab").join("src")
}

/// The raw text of `__fixtures__/payloads/<name>.json`.
pub(crate) fn payload_text(name: &str) -> String {
    let path = package_src()
        .join("__fixtures__/payloads")
        .join(format!("{name}.json"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Parsed `__fixtures__/payloads/<name>.json` (a fresh copy per call).
pub(crate) fn payload(name: &str) -> Value {
    serde_json::from_str(&payload_text(name)).unwrap()
}

/// `payload(name)` with `fields` replaced (TS `{ ...obj(name), ...fields }`); a `Null` field
/// value is kept as JSON `null`, use [`without`] to drop a field.
pub(crate) fn with(name: &str, fields: &[(&str, Value)]) -> Value {
    let mut v = payload(name);
    let o = v.as_object_mut().unwrap();
    for (k, f) in fields {
        o.insert((*k).to_owned(), f.clone());
    }
    v
}

/// `value` without the object fields `keys` (TS `{ ...o, key: undefined }`).
pub(crate) fn without(mut value: Value, keys: &[&str]) -> Value {
    let o = value.as_object_mut().unwrap();
    for k in keys {
        o.remove(*k);
    }
    value
}

/// A golden file of `src/__golden__`.
pub(crate) fn golden_path(name: &str) -> PathBuf {
    gitaverse_test_support::golden::golden_dir("adapter-hosting-gitlab", "").join(name)
}

// --- responses ---------------------------------------------------------------------------------

/// A JSON answer.
pub(crate) fn json(status: u16, body: &Value) -> FakeHttpResponse {
    json_text(status, &body.to_string())
}

/// A JSON answer from raw text.
pub(crate) fn json_text(status: u16, body: &str) -> FakeHttpResponse {
    FakeHttpResponse::status(status)
        .header("content-type", "application/json")
        .body(body)
}

/// A retryable transport failure, as `HttpClientPort` reports network errors.
pub(crate) fn io_error() -> AppError {
    AppError::new(ErrorCode::Io, Message::new("test.io", "connection reset")).retryable(true)
}

// --- the connection ------------------------------------------------------------------------------

/// A token source from a function.
pub(crate) struct FnToken(pub(crate) Box<dyn Fn() -> Result<Option<Secret>> + Send + Sync>);

impl TokenSource for FnToken {
    fn token<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        let out = opts.cancel.check().and_then(|()| (self.0)());
        Box::pin(std::future::ready(out))
    }
}

/// What a request carried besides itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeenOptions {
    pub(crate) priority: Option<Priority>,
    pub(crate) correlation_id: Option<String>,
    pub(crate) timeout: Option<Duration>,
}

/// `FakeHttpClient` that also records the call options of each request.
pub(crate) struct RecordingHttp {
    pub(crate) fake: FakeHttpClient,
    pub(crate) options: Mutex<Vec<SeenOptions>>,
}

impl HttpClientPort for RecordingHttp {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        self.options.lock().unwrap().push(SeenOptions {
            priority: opts.priority,
            correlation_id: opts.correlation_id.clone(),
            timeout: opts.timeout,
        });
        self.fake.request(request, opts)
    }
}

/// Options of [`harness_with`].
pub(crate) struct Opts {
    /// The token (`None`: anonymous).
    pub(crate) token: Option<String>,
    pub(crate) host: String,
    pub(crate) base_url: Option<String>,
    pub(crate) retry: RetryPolicy,
    /// Replaces `token` when set.
    pub(crate) token_source: Option<Arc<dyn TokenSource>>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            token: Some(FAKE_TOKEN.to_owned()),
            host: "gitlab.com".to_owned(),
            base_url: None,
            retry: RetryPolicy {
                base_delay: Duration::from_millis(100),
                ..RetryPolicy::default()
            },
            token_source: None,
        }
    }
}

pub(crate) struct Harness {
    pub(crate) provider: Arc<dyn HostingProviderPort>,
    pub(crate) http: Arc<RecordingHttp>,
    pub(crate) clock: FakeClock,
}

pub(crate) fn harness() -> Harness {
    harness_with(Opts::default())
}

pub(crate) fn harness_with(opts: Opts) -> Harness {
    let http = Arc::new(RecordingHttp {
        fake: FakeHttpClient::new(),
        options: Mutex::new(Vec::new()),
    });
    let clock = FakeClock::new();
    let token: Arc<dyn TokenSource> = opts.token_source.unwrap_or_else(|| {
        let token = opts.token.clone();
        Arc::new(FnToken(Box::new(move || {
            Ok(token.as_deref().map(Secret::new))
        })))
    });
    let factory = create_gitlab_provider(GitlabProviderOptions { retry: opts.retry });
    let provider = factory.create(ProviderContext {
        http: Arc::clone(&http) as Arc<dyn HttpClientPort>,
        clock: Arc::new(clock.clone()),
        host: opts.host,
        base_url: opts.base_url,
        token,
    });
    Harness {
        provider,
        http,
        clock,
    }
}

fn api_path(url: &str) -> String {
    let parsed = Url::parse(url).unwrap();
    let full = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_owned(),
    };
    match full.find("/api/v4/") {
        Some(i) => full[i + "/api/v4/".len()..].to_owned(),
        None => full,
    }
}

impl Harness {
    /// Routes `METHOD <path below /api/v4>` (exact path, query ignored).
    pub(crate) fn route(&self, method: HttpMethod, path: &str, answer: impl Into<HttpRouteAnswer>) {
        let suffix = format!("/api/v4/{path}");
        self.http.fake.route(
            HttpMatcher::predicate(move |req| {
                req.method == method && Url::parse(&req.url).unwrap().path().ends_with(&suffix)
            }),
            answer,
        );
    }

    /// Routes any request whose URL matches `pattern` (TS `h.http.route(/re/, ...)`).
    pub(crate) fn route_regex(&self, pattern: &str, answer: impl Into<HttpRouteAnswer>) {
        self.http.fake.route(HttpMatcher::regex(pattern), answer);
    }

    /// Every request.
    pub(crate) fn requests(&self) -> Vec<HttpRequest> {
        self.http.fake.requests()
    }

    /// Requests received, as `METHOD path?query` below the API root.
    pub(crate) fn seen(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|r| format!("{} {}", r.method.as_str(), api_path(&r.url)))
            .collect()
    }

    /// The query of request `i` as pairs.
    pub(crate) fn query_of(&self, i: usize) -> BTreeMap<String, String> {
        let url = Url::parse(&self.requests()[i].url).unwrap();
        url.query_pairs().into_owned().collect()
    }

    /// The parsed JSON body of the most recent request (`{}` without a body).
    pub(crate) fn last_body(&self) -> Value {
        body_of(self.requests().last().unwrap())
    }

    /// Headers of the most recent request, secrets exposed.
    pub(crate) fn last_headers(&self) -> BTreeMap<String, String> {
        headers_of(self.requests().last().unwrap())
    }
}

/// The parsed JSON body of `req` (`{}` without a body).
pub(crate) fn body_of(req: &HttpRequest) -> Value {
    match &req.body {
        Some(b) => serde_json::from_slice(b.as_bytes()).unwrap(),
        None => Value::Object(serde_json::Map::new()),
    }
}

/// Header values of `req`, secrets exposed.
pub(crate) fn headers_of(req: &HttpRequest) -> BTreeMap<String, String> {
    req.headers
        .iter()
        .map(|(k, v)| {
            let text = match v {
                HeaderValue::Plain(t) => t.clone(),
                HeaderValue::Secret(s) => s.expose().to_owned(),
            };
            (k.clone(), text)
        })
        .collect()
}

// --- running -----------------------------------------------------------------------------------

/// Runs `fut` to completion (no clock involved).
pub(crate) fn run<T>(fut: impl Future<Output = T>) -> T {
    block_on(fut)
}

/// Runs `fut` while advancing `clock` by 1 s steps (at most 50, TS `settle`), so retries and
/// polls that wait on the clock complete.
pub(crate) fn settle<T>(clock: &FakeClock, fut: impl Future<Output = T>) -> T {
    block_on(or(fut, async {
        for _ in 0..50 {
            clock.advance_and_settle(Duration::from_secs(1)).await;
        }
        panic!("the operation did not settle after 50 s of fake time");
    }))
}

/// Runs `fut` and `script` together; returns `fut`'s output once both are done.
pub(crate) fn with_script<T>(fut: impl Future<Output = T>, script: impl Future<Output = ()>) -> T {
    block_on(futures_lite::future::zip(fut, script)).0
}

/// `"ok"` or the error code (TS `code`).
pub(crate) fn code<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

/// The value of an `Ok` (TS `value`).
pub(crate) fn value<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("expected Ok, got {:?}: {}", e.code(), e.message().fallback))
}

/// The error of an `Err` (TS `error`).
pub(crate) fn error<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    r.expect_err("expected Err, got Ok")
}

/// A text detail.
pub(crate) fn detail_str<'a>(e: &'a AppError, key: &str) -> Option<&'a str> {
    e.details().get(key).and_then(|v| v.as_str())
}

/// An integer detail.
pub(crate) fn detail_int(e: &AppError, key: &str) -> Option<i64> {
    e.details()
        .get(key)
        .and_then(gitaverse_kernel::DetailValue::as_i64)
}

/// A boolean detail.
pub(crate) fn detail_bool(e: &AppError, key: &str) -> Option<bool> {
    e.details()
        .get(key)
        .and_then(gitaverse_kernel::DetailValue::as_bool)
}

/// The message fallback with its placeholders filled in (what TS kept in `fallback`).
pub(crate) fn rendered(e: &AppError) -> String {
    let m = e.message();
    let mut text = m.fallback.to_string();
    for (name, param) in &m.params {
        let value = match param {
            MessageParam::Text(t) => t.clone(),
            MessageParam::Number(n) => n.to_string(),
        };
        text = text.replace(&format!("{{{name}}}"), &value);
    }
    text
}

// --- logs ----------------------------------------------------------------------------------------

/// A global subscriber that records nothing but keeps every callsite's interest at
/// "sometimes" and the global maximum level at `TRACE`. `tracing` caches callsite interest and
/// the maximum level process-wide; while parallel tests install and drop thread-local
/// `RecordingLogger`s, a callsite first hit on a thread without one can otherwise be cached as
/// disabled, and the event never reaches the logger under test.
struct KeepInterest;

impl tracing::Subscriber for KeepInterest {
    fn register_callsite(
        &self,
        _metadata: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }

    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        false
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, _event: &tracing::Event<'_>) {}

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// A `RecordingLogger` installed on this thread until the guard drops (TS harness `logger`).
pub(crate) fn record_logs() -> (
    gitaverse_testing::RecordingLogger,
    tracing::subscriber::DefaultGuard,
) {
    static KEEPER: std::sync::Once = std::sync::Once::new();
    KEEPER.call_once(|| {
        drop(tracing::subscriber::set_global_default(KeepInterest));
    });
    let logger = gitaverse_testing::RecordingLogger::new();
    let guard = logger.install();
    (logger, guard)
}
