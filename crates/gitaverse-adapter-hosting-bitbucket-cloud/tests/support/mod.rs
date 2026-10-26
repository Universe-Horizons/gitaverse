//! Test fixtures of the integration tests: port of `__fixtures__/connect.ts`,
//! `__fixtures__/helpers.ts` and `__fixtures__/fake-bitbucket.ts`.

#![allow(
    dead_code,
    unreachable_pub,
    unused_imports,
    reason = "each test target uses a different subset of the shared fixtures"
)]

pub mod clock;
pub mod fake_bitbucket;

use std::fmt::Debug;
use std::future::Future;
use std::sync::Arc;

use gitaverse_adapter_hosting_bitbucket_cloud::BitbucketCloudFactory;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{
    ClockPort, HostedRepoId, HostingProviderPort, HttpClientPort, ProviderContext, ProviderFactory,
    TokenSource,
};
use gitaverse_testing::{FakeHttpClient, HttpMatcher, HttpRouteAnswer};

pub use clock::{InstantClock, RealClock, run};
pub use fake_bitbucket::{
    FakeBitbucket, FakeRequest, FakeUser, TokenKind, World, ann, bob, btoa, error, full_sha,
    json_response, token,
};

/// The value of an `Ok`, or a panic naming the error (TS `val`).
pub fn val<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("expected Ok, got {:?}: {}", e.code(), e.message().fallback),
    }
}

/// The error of an `Err` (TS `bad`).
pub fn bad<T: Debug>(r: Result<T>) -> AppError {
    match r {
        Ok(v) => panic!("expected Err, got Ok({v:?})"),
        Err(e) => e,
    }
}

/// `"ok"` or the error code name (TS `code`).
pub fn code<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.code().as_str().to_owned(),
    }
}

/// `acme/app` on bitbucket.org (TS `repo`).
pub fn repo() -> HostedRepoId {
    HostedRepoId {
        host: "bitbucket.org".into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

/// A repository id on bitbucket.org.
pub fn repo_id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "bitbucket.org".into(),
        owner: owner.into(),
        name: name.into(),
    }
}

/// A detail as text.
pub fn detail_str<'a>(e: &'a AppError, key: &str) -> Option<&'a str> {
    e.details()
        .get(key)
        .and_then(gitaverse_kernel::DetailValue::as_str)
}

/// A detail as an integer.
pub fn detail_i64(e: &AppError, key: &str) -> Option<i64> {
    e.details()
        .get(key)
        .and_then(gitaverse_kernel::DetailValue::as_i64)
}

/// A detail as a boolean.
pub fn detail_bool(e: &AppError, key: &str) -> Option<bool> {
    e.details()
        .get(key)
        .and_then(gitaverse_kernel::DetailValue::as_bool)
}

/// A fixed token (TS `token: () => Promise.resolve(ok(tok))`).
#[derive(Debug, Clone)]
pub struct StaticToken(pub Option<Secret>);

impl TokenSource for StaticToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

/// A token lookup that fails (TS `connectWithTokenError`).
#[derive(Debug, Clone, Copy)]
pub struct FailingToken;

impl TokenSource for FailingToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::AuthFailed,
            Message::new("x", "token gone"),
        ))))
    }
}

/// Options of [`connect_with`].
#[derive(Debug, Clone, Default)]
pub struct ConnectOptions {
    pub base_url: Option<String>,
    pub host: Option<String>,
}

/// The adapter wired to a `FakeBitbucket` through `FakeHttpClient` (TS `Connection`).
pub struct Connection {
    pub provider: Arc<dyn HostingProviderPort>,
    pub http: Arc<FakeHttpClient>,
    pub clock: InstantClock,
}

impl Connection {
    /// Drives `fut` on this connection's clock.
    pub fn run<F: Future>(&self, fut: F) -> F::Output {
        run(&self.clock, fut)
    }
}

/// A provider for `ctx` built by the factory.
pub fn create(
    http: Arc<dyn HttpClientPort>,
    clock: Arc<dyn ClockPort>,
    token: Arc<dyn TokenSource>,
    options: &ConnectOptions,
) -> Arc<dyn HostingProviderPort> {
    BitbucketCloudFactory::new().create(ProviderContext {
        http,
        clock,
        host: options
            .host
            .clone()
            .unwrap_or_else(|| "bitbucket.org".into()),
        base_url: options.base_url.clone(),
        token,
    })
}

fn routed(world: &FakeBitbucket) -> Arc<FakeHttpClient> {
    let http = Arc::new(FakeHttpClient::new());
    let w = world.clone();
    http.route(
        HttpMatcher::predicate(|_| true),
        HttpRouteAnswer::from_fn(move |req| w.respond(req).into()),
    );
    http
}

fn connect_token(
    world: &FakeBitbucket,
    token: Arc<dyn TokenSource>,
    options: &ConnectOptions,
) -> Connection {
    let http = routed(world);
    let clock = InstantClock::new();
    let provider = create(
        Arc::clone(&http) as Arc<dyn HttpClientPort>,
        Arc::new(clock.clone()),
        token,
        options,
    );
    Connection {
        provider,
        http,
        clock,
    }
}

/// Connects as ann with her app password (TS `connect(world)`).
pub fn connect(world: &FakeBitbucket) -> Connection {
    connect_as(world, Some(token(&ann(), TokenKind::App)))
}

/// Connects with `tok` (`None`: anonymous).
pub fn connect_as(world: &FakeBitbucket, tok: Option<Secret>) -> Connection {
    connect_with(world, tok, &ConnectOptions::default())
}

/// Connects with `tok` and options.
pub fn connect_with(
    world: &FakeBitbucket,
    tok: Option<Secret>,
    options: &ConnectOptions,
) -> Connection {
    connect_token(world, Arc::new(StaticToken(tok)), options)
}

/// A connection whose token lookup fails (TS `connectWithTokenError`).
pub fn connect_with_token_error(world: &FakeBitbucket) -> Connection {
    connect_token(world, Arc::new(FailingToken), &ConnectOptions::default())
}
