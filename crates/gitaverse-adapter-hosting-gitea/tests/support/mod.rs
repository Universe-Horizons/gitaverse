//! Test wiring of the integration tests (port of `__fixtures__/harness.ts`,
//! `__fixtures__/helpers.ts` and `__fixtures__/contract-world.ts`): the in-memory Gitea behind a
//! `FakeHttpClient`, the provider with a fake clock, and the contract world.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    reason = "test fixture code"
)]

pub mod fake_gitea;

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;

use futures_lite::future::{block_on, poll_once};
use gitaverse_adapter_hosting_gitea::{GiteaProvider, GiteaProviderOptions};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, DetailValue, Result, Secret};
use gitaverse_ports::{
    ClockPort, HostedPrHead, HostedPrSpec, HostedRepoId, HttpClientPort, HttpRequest,
    ProviderContext, TokenSource,
};
use gitaverse_testing::{
    FakeClock, FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer,
    RecordingLogger,
};
use serde_json::Value;
use tracing::subscriber::DefaultGuard;

use fake_gitea::{FakeGitea, FakeResponse, FakeStatus, IssueSpec, PullSpec, RepoOptions};

pub const HOST: &str = "git.example.test";
pub const GOOD_TOKEN: &str = "fake-gitea-token-0001";
pub const BOB_TOKEN: &str = "fake-gitea-token-0002";

/// A token source with a fixed answer.
pub struct StaticToken(Option<Secret>);

impl StaticToken {
    pub fn new(token: Option<&str>) -> Self {
        Self(token.map(Secret::new))
    }
}

impl TokenSource for StaticToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

/// The server's answer as a `FakeHttpClient` outcome.
pub fn outcome(r: FakeResponse) -> HttpOutcome {
    let mut res = FakeHttpResponse::status(r.status).body(r.body);
    for (k, v) in r.headers {
        res = res.header(&k, &v);
    }
    HttpOutcome::Response(res)
}

/// A `FakeHttpClient` answering every request from `world`.
pub fn world_http(world: &Arc<FakeGitea>) -> Arc<FakeHttpClient> {
    let http = Arc::new(FakeHttpClient::new());
    let w = Arc::clone(world);
    http.route(
        HttpMatcher::predicate(|_| true),
        HttpRouteAnswer::from_fn(move |req| outcome(w.handle(req))),
    );
    http
}

/// A provider for `host` over `http`.
pub fn provider(
    http: Arc<dyn HttpClientPort>,
    clock: &FakeClock,
    host: &str,
    token: Option<&str>,
    base_url: Option<&str>,
) -> GiteaProvider {
    GiteaProvider::new(
        ProviderContext {
            http,
            clock: Arc::new(clock.clone()) as Arc<dyn ClockPort>,
            host: host.to_owned(),
            base_url: base_url.map(str::to_owned),
            token: Arc::new(StaticToken::new(token)),
        },
        GiteaProviderOptions::default(),
    )
}

/// TS `Rig`: a world with users `ann` (the token owner) and `bob`, a recording logger installed
/// on this thread, and a provider.
pub struct Rig {
    pub world: Arc<FakeGitea>,
    pub http: Arc<FakeHttpClient>,
    pub clock: FakeClock,
    pub logger: RecordingLogger,
    pub provider: GiteaProvider,
    _guard: DefaultGuard,
    _second: tracing::Dispatch,
}

impl Rig {
    /// A provider with `token` (and `base_url`) on the same world, HTTP client and clock.
    pub fn connect(&self, token: Option<&str>, base_url: Option<&str>) -> GiteaProvider {
        provider(
            Arc::clone(&self.http) as Arc<dyn HttpClientPort>,
            &self.clock,
            HOST,
            token,
            base_url,
        )
    }

    /// Runs `fut` to its end on the fake clock.
    pub fn run<F: Future>(&self, fut: F) -> F::Output {
        drive(fut, &self.clock)
    }

    /// Every request the provider sent.
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.http.requests()
    }
}

/// TS `makeRig()`.
pub fn make_rig() -> Rig {
    make_rig_with(None, Some(GOOD_TOKEN))
}

/// TS `makeRig({ baseUrl, token })`.
pub fn make_rig_with(base_url: Option<&str>, token: Option<&str>) -> Rig {
    let origin = match base_url {
        None => format!("https://{HOST}"),
        Some(b) => {
            let u = url::Url::parse(b).unwrap();
            format!(
                "{}{}",
                u.origin().ascii_serialization(),
                u.path().trim_end_matches('/')
            )
        }
    };
    let world = Arc::new(FakeGitea::with_origin(HOST, &origin));
    world.add_user("ann", GOOD_TOKEN);
    world.add_user("bob", BOB_TOKEN);
    let http = world_http(&world);
    let clock = FakeClock::new();
    let logger = RecordingLogger::new();
    // With a single registered dispatcher, tracing-core caches a callsite's interest from the
    // default of whichever thread registers it first; a second registered dispatcher makes it
    // ask every dispatcher, so the recording logger never misses an event.
    let second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let guard = logger.install();
    let provider = provider(
        Arc::clone(&http) as Arc<dyn HttpClientPort>,
        &clock,
        HOST,
        token,
        base_url,
    );
    Rig {
        world,
        http,
        clock,
        logger,
        provider,
        _guard: guard,
        _second: second,
    }
}

/// Polls `fut` to its end, firing the clock's timers whenever it waits.
pub fn drive<F: Future>(fut: F, clock: &FakeClock) -> F::Output {
    let mut fut = pin!(fut);
    loop {
        if let Some(v) = block_on(poll_once(fut.as_mut())) {
            return v;
        }
        assert!(clock.run_next(), "the future waits but no timer is pending");
    }
}

pub fn none() -> CallOptions {
    CallOptions::default()
}

pub fn repo_id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: HOST.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

/// `acme/app`.
pub fn app() -> HostedRepoId {
    repo_id("acme", "app")
}

/// TS `prSpec`.
pub fn pr_spec() -> HostedPrSpec {
    HostedPrSpec {
        title: "Add things".to_owned(),
        body: "Body".to_owned(),
        head: HostedPrHead {
            branch: "topic".to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        draft: false,
        reviewers: Vec::new(),
        assignees: Vec::new(),
        labels: Vec::new(),
    }
}

/// The error code of a result, `"ok"` for `Ok` (TS `code`).
pub fn code<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

/// The `reason` detail of an error (TS `reason`).
pub fn reason<T>(r: &Result<T>) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get("reason"))
        .and_then(DetailValue::as_str)
        .map(str::to_owned)
}

/// TS `val`.
pub fn val<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("expected Ok, got {:?}: {}", e.code(), e.message().fallback))
}

/// TS `fail`.
pub fn fail<T>(r: Result<T>) -> AppError {
    match r {
        Ok(_) => panic!("expected Err, got Ok"),
        Err(e) => e,
    }
}

/// The JSON body of a request (TS `bodyOf`).
pub fn body_of(req: &HttpRequest) -> Value {
    let body = req.body.as_ref().expect("request has a body");
    serde_json::from_slice(body.as_bytes()).expect("JSON body")
}

/// A header as text (secrets exposed).
pub fn header(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers.get(name).map(|v| match v {
        gitaverse_ports::HeaderValue::Plain(s) => s.clone(),
        gitaverse_ports::HeaderValue::Secret(s) => s.expose().to_owned(),
    })
}

/// The path of a request URL.
pub fn path_of(req: &HttpRequest) -> String {
    url::Url::parse(&req.url).unwrap().path().to_owned()
}

/// A query parameter of a request URL.
pub fn query_of(req: &HttpRequest, key: &str) -> Option<String> {
    url::Url::parse(&req.url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// TS `ContractWorld`.
pub struct ContractWorld {
    pub world: Arc<FakeGitea>,
    pub limited: Arc<FakeGitea>,
    pub repo: HostedRepoId,
    pub missing_repo: HostedRepoId,
    pub open_pr: u64,
    pub open_issue: u64,
}

/// TS `contractWorld()` for the server at `origin` serving `host`.
pub fn contract_world_at(host: &str, origin: &str) -> ContractWorld {
    let world = Arc::new(FakeGitea::with_origin(host, origin));
    world.add_user("ann", GOOD_TOKEN);
    world.add_user("bob", BOB_TOKEN);
    let repo = world.add_repo("acme", "app", RepoOptions::default());
    world.add_branch(&repo, "contract-branch");
    let pr = world.add_pull(
        &repo,
        PullSpec::number(1)
            .title("Open one")
            .head("feature")
            .user("bob"),
    );
    world.add_pull(
        &repo,
        PullSpec::number(2).title("Closed one").closed().head("old"),
    );
    world.with_repo(&repo, |r| {
        r.statuses.insert(
            pr.head.sha.clone(),
            vec![FakeStatus::new("ci/build", "success")],
        );
    });
    world.add_issue(&repo, IssueSpec::number(3).title("An issue"));
    let limited = Arc::new(FakeGitea::with_origin(host, origin));
    limited.add_user("ann", GOOD_TOKEN);
    limited.add_repo("acme", "app", RepoOptions::default());
    limited.set_rate_limit_next(60);
    let id = |name: &str| HostedRepoId {
        host: host.to_owned(),
        owner: "acme".to_owned(),
        name: name.to_owned(),
    };
    ContractWorld {
        world,
        limited,
        repo: id("app"),
        missing_repo: id("missing"),
        open_pr: 1,
        open_issue: 3,
    }
}

/// TS `contractWorld()`.
pub fn contract_world() -> ContractWorld {
    contract_world_at(HOST, &format!("https://{HOST}"))
}
