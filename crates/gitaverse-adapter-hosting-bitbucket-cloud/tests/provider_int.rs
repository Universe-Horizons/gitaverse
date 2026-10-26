//! Port of `provider.int.test.ts`: the adapter over real HTTP, a loopback server speaking the
//! imitation API on 127.0.0.1 and the plain-HTTP `TestHttpClient` (TS `UndiciHttpClient`).
//! Every test that opens sockets is `#[ignore = "real-git"]` (the marker of tests that touch
//! real OS resources); only the guard on the contract case list runs by default.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, RecordedRequest, Reply, TestHttpClient,
};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, Result, Secret};
use gitaverse_ports::{
    ClockPort, HeaderValue, HostedDiffSide, HostedPrHead, HostedPrQuery, HostedPrSpec,
    HostedReviewComment, HostedReviewEvent, HostedReviewSpec, HostingProviderPort, HttpBody,
    HttpClientPort, HttpMethod, HttpRequest, HttpResponse,
};
use gitaverse_testing::contracts::hosting_provider::{self as suite, HostingContractSubject};
use support::*;

/// A handler that may answer before the imitation does.
type Intercept = Box<dyn Fn(&RecordedRequest) -> Option<Reply> + Send + Sync>;

/// A loopback server serving a `FakeBitbucket` (TS `Live`).
struct Live {
    server: Arc<LoopbackServer>,
    base: String,
    delay_ms: Arc<AtomicU64>,
}

impl Live {
    fn seen(&self) -> Vec<RecordedRequest> {
        self.server.requests()
    }

    fn set_delay(&self, ms: u64) {
        self.delay_ms.store(ms, Ordering::SeqCst);
    }
}

fn http_method(token: &str) -> HttpMethod {
    match token {
        "HEAD" => HttpMethod::Head,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "PATCH" => HttpMethod::Patch,
        "DELETE" => HttpMethod::Delete,
        _ => HttpMethod::Get,
    }
}

/// Starts a server for `world`; `intercept` answers first when it returns `Some` (TS `serve`).
fn serve_with(world: &FakeBitbucket, intercept: Option<Intercept>) -> Live {
    let delay_ms = Arc::new(AtomicU64::new(0));
    let delay = Arc::clone(&delay_ms);
    let w = world.clone();
    let server = LoopbackServer::start(move |req| {
        if let Some(reply) = intercept.as_ref().and_then(|f| f(req)) {
            return reply;
        }
        let host = req.header("host").unwrap_or("127.0.0.1").to_owned();
        let mut out = HttpRequest::new(
            http_method(&req.method),
            format!("http://{host}{}", req.target),
        );
        for (k, v) in &req.headers {
            out.headers.insert(k.clone(), HeaderValue::Plain(v.clone()));
        }
        if !req.body.is_empty() {
            out.body = Some(HttpBody::Text(req.body_text()));
        }
        let r = w.respond(&out);
        let mut res = LoopbackResponse::new(r.status).body(&r.body);
        for (k, v) in &r.headers {
            res = res.header(k, v);
        }
        let ms = delay.load(Ordering::SeqCst);
        if ms > 0 {
            thread::sleep(Duration::from_millis(ms));
        }
        Reply::Respond(res)
    })
    .expect("loopback server");
    let base = format!("{}/2.0", server.base_url());
    world.world().api_base.clone_from(&base);
    Live {
        server: Arc::new(server),
        base,
        delay_ms,
    }
}

fn serve(world: &FakeBitbucket) -> Live {
    serve_with(world, None)
}

/// `TestHttpClient` that keeps its servers alive as long as the provider holds it (TS closed the
/// servers in `afterEach`; a contract subject has no dispose hook).
struct Bound {
    inner: TestHttpClient,
    _servers: Vec<Arc<LoopbackServer>>,
}

impl HttpClientPort for Bound {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        self.inner.request(request, opts)
    }
}

fn client_on(
    live: Option<&Live>,
    base: &str,
    tok: Option<Secret>,
    clock: Arc<dyn ClockPort>,
) -> Arc<dyn HostingProviderPort> {
    let http = Bound {
        inner: TestHttpClient::new(),
        _servers: live.map(|l| Arc::clone(&l.server)).into_iter().collect(),
    };
    create(
        Arc::new(http),
        clock,
        Arc::new(StaticToken(tok)),
        &ConnectOptions {
            base_url: Some(base.to_owned()),
            ..ConnectOptions::default()
        },
    )
}

/// A provider on `live` as ann (app password) with an `InstantClock` (TS `client`).
fn client(live: &Live, clock: &InstantClock) -> Arc<dyn HostingProviderPort> {
    client_on(
        Some(live),
        &live.base,
        Some(token(&ann(), TokenKind::App)),
        Arc::new(clock.clone()),
    )
}

fn seeded() -> FakeBitbucket {
    let w = FakeBitbucket::new();
    w.add_repo("acme", "app");
    w.add_pull("acme/app");
    w.add_pull_with("acme/app", serde_json::json!({ "state": "DECLINED" }));
    w.add_issue("acme/app");
    w
}

fn none() -> CallOptions {
    CallOptions::default()
}

// ---------------------------------------------------------------------------------------------
// The shared contract over real sockets (each subject gets its own servers).
// ---------------------------------------------------------------------------------------------

fn http_subject() -> HostingContractSubject {
    let w = seeded();
    let live = serve(&w);
    let limited_world = FakeBitbucket::new();
    limited_world.world().rate_limit = 1000;
    let limited = serve(&limited_world);
    let clock = || -> Arc<dyn ClockPort> { Arc::new(InstantClock::new()) };
    HostingContractSubject {
        provider: client_on(
            Some(&live),
            &live.base,
            Some(token(&ann(), TokenKind::App)),
            clock(),
        ),
        anonymous: Some(client_on(Some(&live), &live.base, None, clock())),
        bad_token: Some(client_on(
            Some(&live),
            &live.base,
            Some(Secret::new("ann:wrong")),
            clock(),
        )),
        rate_limited: Some(client_on(
            Some(&limited),
            &limited.base,
            Some(token(&ann(), TokenKind::App)),
            clock(),
        )),
        host: "bitbucket.org".into(),
        login: "ann".into(),
        repo: repo(),
        missing_repo: repo_id("acme", "missing"),
        open_pr: 1,
        open_issue: 1,
        mutable: true,
        issues: suite::IssueSupport::Supported,
    }
}

/// Binds every case of the shared suite with the real-OS marker. The binding macro of
/// `gitaverse-testing` emits plain `#[test]`s, which would open sockets in `cargo test`;
/// [`the_http_binding_covers_every_contract_case`] keeps this list in step with the suite.
macro_rules! http_contract {
    ($($case:ident),+ $(,)?) => {
        const HTTP_CASES: &[&str] = &[$(stringify!($case)),+];
        mod bitbucket_cloud_over_http {
            $(
                #[test]
                #[ignore = "real-git"]
                fn $case() {
                    super::block_on(super::suite::$case(super::http_subject()));
                }
            )+
        }
    };
}

http_contract!(
    has_an_id_and_matches_its_own_host,
    current_user_returns_the_authenticated_login,
    a_refused_token_is_auth_failed_anonymous_current_user_is_auth_failed,
    repo_maps_the_repository_a_missing_one_is_not_found,
    lists_open_pull_requests_including_the_known_one_all_open,
    paginates_with_an_opaque_cursor_pages_do_not_overlap,
    gets_a_pull_request_with_both_sides_a_missing_number_is_not_found,
    returns_the_unified_diff_of_a_pull_request,
    lists_and_gets_issues,
    reports_ci_status_with_a_known_state,
    lists_pr_templates_possibly_none,
    a_cancelled_token_is_cancelled,
    rate_limits_are_retryable_io_with_reason_and_retry_after_ms,
    creates_a_pull_request_and_refuses_a_duplicate_mutable,
    merges_with_a_head_guard_mutable,
    creates_and_updates_an_issue_mutable,
);

#[test]
fn the_http_binding_covers_every_contract_case() {
    assert_eq!(HTTP_CASES, suite::CASES);
}

// ---------------------------------------------------------------------------------------------
// over a real socket
// ---------------------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn sends_the_expected_credentials_and_headers() {
    let live = serve(&seeded());
    let clock = InstantClock::new();
    val(run(&clock, client(&live, &clock).current_user(&none())));
    let seen = live.seen();
    let req = &seen[0];
    assert_eq!(
        req.header("authorization"),
        Some(format!("Basic {}", btoa("ann:fake-app-password")).as_str())
    );
    assert_eq!(req.header("accept"), Some("application/json"));
    assert_eq!(req.header("user-agent"), Some("gitaverse"));
}

#[test]
#[ignore = "real-git"]
fn transfers_a_multi_megabyte_unicode_diff_intact() {
    let w = seeded();
    let text = format!(
        "diff --git a/ü b/ü\r\n{}",
        "+ünïcödé \u{1F600}\r\n".repeat(300_000)
    );
    w.world().diff_text = text.clone();
    let live = serve(&w);
    let clock = InstantClock::new();
    let diff = val(run(
        &clock,
        client(&live, &clock)
            .pull_requests()
            .diff(&repo(), 1, &none()),
    ));
    assert_eq!(diff, text);
    assert!(diff.len() > 3_000_000);
}

#[test]
#[ignore = "real-git"]
fn a_rate_limit_travels_as_retry_after_over_the_wire() {
    let w = seeded();
    w.world().rate_limit = 5;
    w.world().retry_after = Some("90".into());
    let live = serve(&w);
    let clock = InstantClock::new();
    let e = bad(run(
        &clock,
        client(&live, &clock)
            .pull_requests()
            .list(&repo(), &HostedPrQuery::default(), &none()),
    ));
    assert_eq!(detail_str(&e, "reason"), Some("rateLimited"));
    assert_eq!(detail_i64(&e, "retryAfterMs"), Some(90_000));
    assert_eq!(live.seen().len(), 1);
}

#[test]
#[ignore = "real-git"]
fn retries_503_over_the_wire_and_then_succeeds() {
    let w = seeded();
    w.world().failures.extend([
        gitaverse_testing::FakeHttpResponse::status(503),
        gitaverse_testing::FakeHttpResponse::status(502),
    ]);
    let live = serve(&w);
    let clock = InstantClock::new();
    let user = val(run(&clock, client(&live, &clock).current_user(&none())));
    assert_eq!(user.login, "ann");
    assert_eq!(clock.waits(), [200, 800]);
    assert_eq!(live.seen().len(), 3);
}

#[test]
#[ignore = "real-git"]
fn connection_refused_is_a_retryable_io_error_retried_for_reads() {
    let base = {
        let live = serve(&seeded());
        live.base.clone()
    };
    let clock = InstantClock::new();
    let provider = client_on(
        None,
        &base,
        Some(token(&ann(), TokenKind::App)),
        Arc::new(clock.clone()),
    );
    let e = bad(run(&clock, provider.repo(&repo(), &none())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(clock.waits(), [200, 800]);
}

#[test]
#[ignore = "real-git"]
fn a_request_that_is_cancelled_in_flight_returns_cancelled_promptly() {
    // TS delays the answer by 2 s and bounds the call at 1.5 s. Here the server never answers,
    // so the call can only return through the cancellation: liveness without a wall-clock
    // assertion (coding standards §10).
    let live = serve_with(&seeded(), Some(Box::new(|_| Some(Reply::Hang))));
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        trigger.cancel();
    });
    let clock = InstantClock::new();
    let r = run(
        &clock,
        client(&live, &clock).repo(&repo(), &CallOptions::with_cancel(cancel)),
    );
    assert_eq!(code(&r), "Cancelled");
    canceller.join().unwrap();
    // A cancelled call is never retried.
    assert!(live.seen().len() <= 1);
}

#[test]
#[ignore = "real-git"]
fn a_timeout_surfaces_as_timeout() {
    let live = serve(&seeded());
    live.set_delay(1000);
    let clock = InstantClock::new();
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(50)),
        ..CallOptions::default()
    };
    assert_eq!(
        code(&run(&clock, client(&live, &clock).current_user(&opts))),
        "Timeout"
    );
}

#[test]
#[ignore = "real-git"]
fn timeout_ms_is_one_deadline_across_retries_on_a_real_clock() {
    let w = seeded();
    w.world().failures.extend([
        gitaverse_testing::FakeHttpResponse::status(503),
        gitaverse_testing::FakeHttpResponse::status(503),
    ]);
    let live = serve(&w);
    live.set_delay(150);
    let provider = client_on(
        Some(&live),
        &live.base,
        Some(token(&ann(), TokenKind::App)),
        Arc::new(RealClock::new()),
    );
    // Each request alone fits in 400 ms; the three attempts plus backoff (>= 1.4 s) do not.
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(400)),
        ..CallOptions::default()
    };
    assert_eq!(code(&block_on(provider.repo(&repo(), &opts))), "Timeout");
    // TS bounds the call at 1 s. Without a wall-clock assertion (coding standards §10): the
    // third attempt starts at >= 1.3 s, so a deadline that ends the call (not the last retry)
    // never lets it reach the server. A per-attempt timeout would answer 503 (Io), not Timeout.
    assert!(live.seen().len() < 3, "{} requests", live.seen().len());
}

#[test]
#[ignore = "real-git"]
fn follows_a_same_origin_redirect_and_never_sends_credentials_to_another_origin() {
    let evil_seen: Arc<Mutex<Vec<RecordedRequest>>> = Arc::default();
    let evil_log = Arc::clone(&evil_seen);
    let evil = serve_with(
        &FakeBitbucket::new(),
        Some(Box::new(move |req| {
            evil_log.lock().unwrap().push(req.clone());
            Some(Reply::Respond(LoopbackResponse::new(200).body("{}")))
        })),
    );
    let w = seeded();
    let steal = format!("{}/steal", evil.base);
    let live = serve_with(
        &w,
        Some(Box::new(move |req| {
            req.target
                .ends_with("/repositories/acme/app/pullrequests/1/diff")
                .then(|| Reply::Respond(LoopbackResponse::new(302).header("location", &steal)))
        })),
    );
    let clock = InstantClock::new();
    let e = bad(run(
        &clock,
        client(&live, &clock)
            .pull_requests()
            .diff(&repo(), 1, &none()),
    ));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(!e.is_retryable());
    assert_eq!(evil_seen.lock().unwrap().len(), 0);
    // ... while the legitimate same-origin redirect of the imitation works.
    let live2 = serve(&w);
    let diff = val(run(
        &clock,
        client(&live2, &clock)
            .pull_requests()
            .diff(&repo(), 1, &none()),
    ));
    assert!(diff.contains("diff --git"));
}

#[test]
#[ignore = "real-git"]
fn a_failed_write_is_not_repeated() {
    let w = seeded();
    w.world()
        .failures
        .push_back(gitaverse_testing::FakeHttpResponse::status(503));
    let live = serve(&w);
    let clock = InstantClock::new();
    let spec = HostedPrSpec {
        title: "T".into(),
        head: HostedPrHead {
            branch: "x".into(),
            repo: None,
        },
        base: "main".into(),
        ..HostedPrSpec::default()
    };
    let r = run(
        &clock,
        client(&live, &clock)
            .pull_requests()
            .create(&repo(), &spec, &none()),
    );
    assert_eq!(code(&r), "Io");
    assert_eq!(live.seen().len(), 1);
}

#[test]
#[ignore = "real-git"]
fn a_full_review_flow_comment_approve_works_end_to_end() {
    let w = seeded();
    let live = serve(&w);
    let clock = InstantClock::new();
    let provider = client_on(
        Some(&live),
        &live.base,
        Some(token(&ann(), TokenKind::Oauth)),
        Arc::new(clock.clone()),
    );
    let spec = HostedReviewSpec {
        event: HostedReviewEvent::Approve,
        body: "ship it".into(),
        comments: vec![HostedReviewComment {
            path: "a.ts".into(),
            line: 2,
            side: HostedDiffSide::Right,
            body: "nit".into(),
            suggestion: Some("x".into()),
        }],
    };
    let review = val(run(
        &clock,
        provider.pull_requests().review(&repo(), 1, &spec, &none()),
    ));
    assert_eq!(review.state, HostedReviewEvent::Approve);
    assert_eq!(w.world().comments.get("acme/app#1").map(Vec::len), Some(2));
}
