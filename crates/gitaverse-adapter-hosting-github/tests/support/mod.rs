//! Test wiring of the integration tests (port of `__fixtures__/harness.ts` and
//! `__fixtures__/subject.ts`): the simulator behind an `HttpClientPort`, the provider factory
//! with a fake clock, and the contract subject.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]

pub mod scripted;
pub mod simulator;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use futures_lite::future::{block_on, poll_once};
use gitaverse_adapter_hosting_github::GithubProviderFactory;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    HeaderValue, HostedRepoId, HostingProviderPort, HttpClientPort, HttpRequest, HttpResponse,
    ProviderContext, ProviderFactory, TokenSource,
};
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use gitaverse_testing::{FakeClock, RecordingLogger};
use url::Url;

use scripted::FnToken;
use simulator::{BAD_TOKEN, GithubSimulator, LIMITED_TOKEN, SimRequest, TOKEN};

type Hook = dyn Fn(&HttpRequest) -> Option<AppError> + Send + Sync;

/// Serves requests from the simulator; honours cancellation and `max_response_bytes` (TS
/// `SimHttp`).
pub struct SimHttp {
    pub sim: Arc<GithubSimulator>,
    requests: Mutex<Vec<HttpRequest>>,
    hook: Mutex<Option<Box<Hook>>>,
}

impl SimHttp {
    pub fn new(sim: Arc<GithubSimulator>) -> Self {
        Self {
            sim,
            requests: Mutex::new(Vec::new()),
            hook: Mutex::new(None),
        }
    }

    /// Every request received.
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Fails requests for which `hook` returns an error (TS `http.hook`).
    pub fn set_hook(
        &self,
        hook: impl Fn(&HttpRequest) -> Option<AppError> + Send + Sync + 'static,
    ) {
        *self.hook.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
    }

    fn serve(&self, req: &HttpRequest, opts: &CallOptions) -> Result<HttpResponse> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(req.clone());
        if opts.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        if let Some(hook) = &*self.hook.lock().unwrap_or_else(PoisonError::into_inner)
            && let Some(e) = hook(req)
        {
            return Err(e);
        }
        let res = self.sim.handle(&sim_request(req));
        let body = res.body.into_bytes();
        if let Some(max) = req.max_response_bytes
            && body.len() as u64 > max
        {
            return Err(AppError::new(ErrorCode::Io, Message::new("x", "too big")).retryable(false));
        }
        Ok(HttpResponse {
            status: res.status,
            headers: res.headers.into_iter().collect(),
            body,
            url: req.url.clone(),
        })
    }
}

/// The simulator's view of a port request (header names lower case, secrets exposed).
pub fn sim_request(req: &HttpRequest) -> SimRequest {
    let headers: BTreeMap<String, String> = req
        .headers
        .iter()
        .map(|(k, v)| {
            let value = match v {
                HeaderValue::Plain(text) => text.clone(),
                HeaderValue::Secret(secret) => secret.expose().to_owned(),
            };
            (k.to_lowercase(), value)
        })
        .collect();
    SimRequest {
        method: req.method.as_str().to_owned(),
        url: Url::parse(&req.url).unwrap(),
        headers,
        body: req
            .body
            .as_ref()
            .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned()),
    }
}

impl HttpClientPort for SimHttp {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(std::future::ready(self.serve(request, opts)))
    }
}

/// TS `makeProvider` options.
#[derive(Default)]
pub struct ProviderOptions {
    pub host: Option<String>,
    pub base_url: Option<String>,
    /// `None`: [`TOKEN`]; `Some(None)`: anonymous.
    #[expect(
        clippy::option_option,
        reason = "TS distinguishes an absent token (the default) from `null` (anonymous)"
    )]
    pub token: Option<Option<String>>,
    pub token_source: Option<Arc<dyn TokenSource>>,
}

/// TS `Harness`.
pub struct Harness {
    pub provider: Arc<dyn HostingProviderPort>,
    pub clock: FakeClock,
}

/// TS `makeProvider`: a provider from the factory with a fake clock.
pub fn make_provider(http: Arc<dyn HttpClientPort>, opts: ProviderOptions) -> Harness {
    let clock = FakeClock::new();
    let token = opts.token.unwrap_or_else(|| Some(TOKEN.to_owned()));
    let source: Arc<dyn TokenSource> = opts
        .token_source
        .unwrap_or_else(|| Arc::new(FnToken::fixed(token.as_deref())));
    let provider = GithubProviderFactory::new().create(ProviderContext {
        http,
        clock: Arc::new(clock.clone()),
        host: opts.host.unwrap_or_else(|| "github.com".to_owned()),
        base_url: opts.base_url,
        token: source,
    });
    Harness { provider, clock }
}

/// TS `setup()` of `provider.test.ts`.
pub struct Setup {
    pub provider: Arc<dyn HostingProviderPort>,
    pub clock: FakeClock,
    pub sim: Arc<GithubSimulator>,
    pub http: Arc<SimHttp>,
}

pub fn setup_with(sim: GithubSimulator, opts: ProviderOptions) -> Setup {
    let sim = Arc::new(sim);
    let http = Arc::new(SimHttp::new(Arc::clone(&sim)));
    let h = make_provider(Arc::clone(&http) as Arc<dyn HttpClientPort>, opts);
    Setup {
        provider: h.provider,
        clock: h.clock,
        sim,
        http,
    }
}

pub fn setup() -> Setup {
    setup_with(simulator::github_com_sim(), ProviderOptions::default())
}

/// Anonymous options.
pub fn anonymous() -> ProviderOptions {
    ProviderOptions {
        token: Some(None),
        ..ProviderOptions::default()
    }
}

/// Runs `f` to completion, firing the fake clock's timers while it waits (TS `settle`).
pub fn settle<T>(f: impl Future<Output = T>, clock: &FakeClock) -> T {
    let mut f = Box::pin(f);
    loop {
        if let Some(v) = block_on(poll_once(&mut f)) {
            return v;
        }
        assert!(
            clock.run_next(),
            "the call is stalled without a pending timer"
        );
    }
}

/// Options of [`github_subject`].
pub struct SubjectOptions {
    pub host: String,
    pub base_url: Option<String>,
}

/// TS `githubSubject`: the contract subject over `http` (which serves the simulator).
pub fn github_subject(
    http: &Arc<dyn HttpClientPort>,
    o: &SubjectOptions,
) -> HostingContractSubject {
    let make = |token: Option<&str>| {
        make_provider(
            Arc::clone(http),
            ProviderOptions {
                host: Some(o.host.clone()),
                base_url: o.base_url.clone(),
                token: Some(token.map(str::to_owned)),
                token_source: None,
            },
        )
        .provider
    };
    let repo = |name: &str| HostedRepoId {
        host: o.host.clone(),
        owner: "acme".to_owned(),
        name: name.to_owned(),
    };
    HostingContractSubject {
        provider: make(Some(TOKEN)),
        anonymous: Some(make(None)),
        bad_token: Some(make(Some(BAD_TOKEN))),
        rate_limited: Some(make(Some(LIMITED_TOKEN))),
        host: o.host.clone(),
        login: "octocat".to_owned(),
        repo: repo("app"),
        missing_repo: repo("does-not-exist"),
        open_pr: 7,
        open_issue: 1,
        mutable: true,
        issues: IssueSupport::Supported,
    }
}

/// A global subscriber that records nothing but keeps every callsite's interest at
/// "sometimes" and the global maximum level at `TRACE`. `tracing` caches callsite interest and
/// the maximum level process-wide; while parallel tests install and drop their thread-local
/// `RecordingLogger`s, a callsite first hit on another thread can otherwise be cached as
/// disabled and the event never reaches the logger under test.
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
pub fn record_logs() -> (RecordingLogger, tracing::subscriber::DefaultGuard) {
    static KEEPER: std::sync::Once = std::sync::Once::new();
    KEEPER.call_once(|| {
        // Another test binary helper may have set one already; either keeps the interest.
        drop(tracing::subscriber::set_global_default(KeepInterest));
    });
    let logger = RecordingLogger::new();
    let guard = logger.install();
    (logger, guard)
}

/// The TS repository id used across `provider.test.ts`.
pub fn repo() -> HostedRepoId {
    HostedRepoId {
        host: "github.com".to_owned(),
        owner: "acme".to_owned(),
        name: "app".to_owned(),
    }
}

/// The error of `r`, panicking on `Ok` (TS `errOf`).
pub fn err_of<T: std::fmt::Debug>(r: Result<T>) -> AppError {
    r.expect_err("expected Err")
}

/// The value of `r`, panicking with the error (TS `ok`).
pub fn ok<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("expected Ok, got {:?}: {}", e.code(), e.message().fallback))
}
