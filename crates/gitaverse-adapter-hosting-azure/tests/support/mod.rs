//! Shared support of the provider-level tests: the in-memory Azure DevOps (`fake_azure`, port
//! of `__fixtures__/fake-azure.ts`), the clocks and the harness (port of
//! `__fixtures__/harness.ts`).

#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    clippy::indexing_slicing,
    clippy::unused_self,
    reason = "shared by several test binaries, each using a part; helpers panic like assertions"
)]

pub mod fake_azure;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_adapter_hosting_azure::{
    AzureProvider, AzureProviderOptions, RetryPolicy, create_azure_provider,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result, Secret, TimerSource,
};
use gitaverse_ports::{
    ClockPort, HostedRepoId, HttpClientPort, HttpRequest, HttpResponse, ProviderContext,
    TokenSource,
};
use gitaverse_testing::{FakeHttpClient, HttpMatcher, HttpRouteAnswer, RecordingLogger};

#[allow(unused_imports, reason = "each test binary uses a part of the support")]
pub use fake_azure::{FAKE_TOKEN, FakeAzure, sha};

/// Timers fire at once (synchronously); every requested delay is recorded and advances `now`.
#[derive(Debug, Default)]
pub struct ImmediateClock {
    delays: Mutex<Vec<u64>>,
    now: Mutex<Duration>,
}

impl ImmediateClock {
    pub fn new() -> Self {
        Self {
            delays: Mutex::new(Vec::new()),
            now: Mutex::new(Duration::from_secs(1_700_000_000)),
        }
    }

    /// The requested delays in milliseconds.
    pub fn delays(&self) -> Vec<u64> {
        self.delays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl TimerSource for ImmediateClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        self.delays.lock().unwrap().push(ms(delay));
        *self.now.lock().unwrap() += delay;
        callback();
        Release::noop()
    }
}

impl ClockPort for ImmediateClock {
    fn monotonic(&self) -> Duration {
        self.now()
    }

    fn set_interval(&self, _period: Duration, _callback: Box<dyn Fn() + Send + Sync>) -> Release {
        Release::noop()
    }
}

/// Timers never fire: a backoff or poll wait lasts until the call is cancelled. The callbacks
/// are kept (not dropped), so a waiter sees a pending timer, not a dropped one.
#[derive(Default)]
pub struct HangingClock {
    delays: Mutex<Vec<u64>>,
    kept: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}

impl HangingClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn delays(&self) -> Vec<u64> {
        self.delays.lock().unwrap().clone()
    }
}

impl TimerSource for HangingClock {
    fn now(&self) -> Duration {
        Duration::from_secs(1_700_000_000)
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        self.delays.lock().unwrap().push(ms(delay));
        self.kept.lock().unwrap().push(callback);
        Release::noop()
    }
}

impl ClockPort for HangingClock {
    fn monotonic(&self) -> Duration {
        self.now()
    }

    fn set_interval(&self, _period: Duration, _callback: Box<dyn Fn() + Send + Sync>) -> Release {
        Release::noop()
    }
}

/// The retry policy of the tests (TS `fastRetry`).
pub fn fast_retry() -> RetryPolicy {
    RetryPolicy {
        max_retries: 3,
        base_delay: Duration::from_millis(100),
        max_delay: Duration::from_millis(1000),
        max_retry_after: Duration::from_millis(5000),
    }
}

/// `{ host: 'dev.azure.com', owner: 'acme/Web', name: 'app' }`.
pub fn repo() -> HostedRepoId {
    repo_named("app")
}

pub fn repo_named(name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "dev.azure.com".into(),
        owner: "acme/Web".into(),
        name: name.into(),
    }
}

/// A fixed token (`None`: anonymous).
pub struct StaticToken(pub Option<String>);

impl TokenSource for StaticToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(self.0.as_deref().map(Secret::new))))
    }
}

/// A stored token that vanished.
pub struct FailingToken;

impl TokenSource for FailingToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::AuthFailed,
            Message::new("k", "gone"),
        ))))
    }
}

/// Tokens handed out in order, then `last`.
pub struct SequenceToken(pub Mutex<VecDeque<String>>, pub String);

impl TokenSource for SequenceToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        let next = self.0.lock().unwrap().pop_front();
        let token = next.unwrap_or_else(|| self.1.clone());
        Box::pin(std::future::ready(Ok(Some(Secret::new(token)))))
    }
}

/// An HTTP client whose requests never complete until cancelled.
pub struct HangingHttp;

impl HttpClientPort for HangingHttp {
    fn request<'a>(
        &'a self,
        _request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        let cancelled = opts.cancel.cancelled();
        Box::pin(async move { Err(cancelled.await) })
    }
}

/// The clock of a harness.
#[derive(Clone)]
pub enum TestClock {
    Immediate(Arc<ImmediateClock>),
    Hanging(Arc<HangingClock>),
    Fake(Arc<gitaverse_testing::FakeClock>),
}

impl TestClock {
    pub fn port(&self) -> Arc<dyn ClockPort> {
        match self {
            Self::Immediate(c) => Arc::clone(c) as Arc<dyn ClockPort>,
            Self::Hanging(c) => Arc::clone(c) as Arc<dyn ClockPort>,
            Self::Fake(c) => Arc::clone(c) as Arc<dyn ClockPort>,
        }
    }
}

/// How [`Harness::make`] authenticates.
#[derive(Clone, Default)]
pub enum Token {
    /// [`FAKE_TOKEN`].
    #[default]
    Default,
    /// Anonymous.
    None,
    /// This token.
    Some(String),
}

/// Options of [`Harness::make`].
#[derive(Clone, Default)]
pub struct Make {
    pub token: Token,
    pub base_url: Option<String>,
    pub host: Option<String>,
    pub retry: Option<RetryPolicy>,
}

/// A provider wired to [`FakeAzure`] through `FakeHttpClient` and an immediate clock.
pub struct Harness {
    pub azure: FakeAzure,
    pub http: Arc<FakeHttpClient>,
    pub clock: TestClock,
    pub logger: RecordingLogger,
    pub provider: AzureProvider,
}

impl Harness {
    /// Delays requested through an immediate or hanging clock (empty for other clocks).
    pub fn delays(&self) -> Vec<u64> {
        match &self.clock {
            TestClock::Immediate(c) => c.delays(),
            TestClock::Hanging(c) => c.delays(),
            TestClock::Fake(_) => Vec::new(),
        }
    }

    /// A provider with another token, host or base URL.
    pub fn make(&self, o: Make) -> AzureProvider {
        let token: Arc<dyn TokenSource> = match o.token {
            Token::Default => Arc::new(StaticToken(Some(FAKE_TOKEN.into()))),
            Token::None => Arc::new(StaticToken(None)),
            Token::Some(t) => Arc::new(StaticToken(Some(t))),
        };
        self.make_with(token, o.host, o.base_url, o.retry)
    }

    /// A provider with a custom token source.
    pub fn make_with(
        &self,
        token: Arc<dyn TokenSource>,
        host: Option<String>,
        base_url: Option<String>,
        retry: Option<RetryPolicy>,
    ) -> AzureProvider {
        build(&self.http, &self.clock, token, host, base_url, retry)
    }

    pub fn anonymous(&self) -> AzureProvider {
        self.make(Make {
            token: Token::None,
            ..Make::default()
        })
    }

    pub fn with_token(&self, token: &str) -> AzureProvider {
        self.make(Make {
            token: Token::Some(token.into()),
            ..Make::default()
        })
    }

    /// Routes `https://tfs.example.com/tfs/...` (or another base) to the fake as if it were
    /// `https://dev.azure.com/...`.
    pub fn route_server(&self, base: &'static str) {
        let azure = self.azure.clone();
        self.http.route(
            HttpMatcher::predicate(move |r| r.url.starts_with(&format!("{base}/"))),
            HttpRouteAnswer::from_fn(move |r| {
                let mut req = r.clone();
                req.url = r.url.replacen(base, "https://dev.azure.com", 1);
                azure.handle(&req).into()
            }),
        );
    }
}

/// A harness with an immediate clock.
pub fn make_harness() -> Harness {
    make_harness_with(TestClock::Immediate(Arc::new(ImmediateClock::new())))
}

/// A harness with `clock`.
pub fn make_harness_with(clock: TestClock) -> Harness {
    let azure = FakeAzure::new();
    let http = Arc::new(FakeHttpClient::new());
    let handler = azure.clone();
    http.route(
        HttpMatcher::predicate(|_| true),
        HttpRouteAnswer::from_fn(move |req| handler.handle(req).into()),
    );
    let token = Arc::new(StaticToken(Some(FAKE_TOKEN.into())));
    let provider = build(&http, &clock, token, None, None, None);
    Harness {
        azure,
        http,
        clock,
        logger: RecordingLogger::new(),
        provider,
    }
}

fn build(
    http: &Arc<FakeHttpClient>,
    clock: &TestClock,
    token: Arc<dyn TokenSource>,
    host: Option<String>,
    base_url: Option<String>,
    retry: Option<RetryPolicy>,
) -> AzureProvider {
    let ctx = ProviderContext {
        http: Arc::clone(http) as Arc<dyn HttpClientPort>,
        clock: clock.port(),
        host: host.unwrap_or_else(|| "dev.azure.com".into()),
        base_url,
        token,
    };
    create_azure_provider(
        &ctx,
        AzureProviderOptions {
            retry: retry.unwrap_or_else(fast_retry),
        },
    )
}

/// The value of an `Ok` result; fails the test with the error otherwise (TS `must`).
pub fn must<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!(
            "expected Ok, got {}: {}",
            e.code().as_str(),
            e.message().fallback
        ),
    }
}

/// `"ok"` or the error code.
pub fn code<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

/// `details.reason` of an error.
pub fn reason<T>(r: &Result<T>) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get("reason"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

/// A detail of an error as JSON (for `toBe` comparisons).
pub fn detail<T>(r: &Result<T>, key: &str) -> serde_json::Value {
    match r {
        Ok(_) => serde_json::Value::Null,
        Err(e) => serde_json::to_value(e.details())
            .ok()
            .and_then(|d| d.get(key).cloned())
            .unwrap_or(serde_json::Value::Null),
    }
}

/// Default call options.
pub fn none() -> CallOptions {
    CallOptions::default()
}

/// Call options carrying `cancel`.
pub fn with_cancel(cancel: &gitaverse_kernel::CancellationToken) -> CallOptions {
    CallOptions::with_cancel(cancel.clone())
}
