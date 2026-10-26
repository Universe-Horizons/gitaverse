//! Port of `local-server.int.test.ts`: integration over a real HTTP server on `127.0.0.1`
//! (ephemeral port) with a GHES-style `http://` base URL: redirects of renamed repositories,
//! refusal of cross-origin redirects (the token must never reach the other server), transient
//! failures with real backoff timers, request body and header integrity, and the shared
//! contract. Every test opens sockets, so each is `#[ignore = "real-git"]` (run with
//! `-- --include-ignored`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

mod support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_lite::future::block_on;
use gitaverse_adapter_hosting_github::GithubProviderFactory;
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, RecordedRequest, Reply, TestHttpClient,
};
use gitaverse_kernel::{
    BoxFuture, CallOptions, CancellationToken, ErrorCode, Release, Result, TimerSource,
};
use gitaverse_ports::{
    ClockPort, HostedIssueSpec, HostedRepoId, HostingProviderPort, HttpClientPort, HttpRequest,
    HttpResponse, ProviderContext, ProviderFactory,
};
use gitaverse_testing::contracts::hosting_provider;
use serde_json::{Value, json};
use support::scripted::FnToken;
use support::simulator::{GithubSimulator, SimOptions, SimRequest, TOKEN};
use support::{SubjectOptions, github_subject};
use url::Url;

/// The wall clock with thread timers (TS `realClock`).
struct RealClock {
    start: Instant,
}

impl TimerSource for RealClock {
    fn now(&self) -> Duration {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap()
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        let released = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&released);
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            if !flag.load(Ordering::SeqCst) {
                callback();
            }
        });
        Release::new(move || released.store(true, Ordering::SeqCst))
    }
}

impl ClockPort for RealClock {
    fn monotonic(&self) -> Duration {
        self.start.elapsed()
    }

    fn set_interval(&self, period: Duration, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        let released = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&released);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(period.max(Duration::from_millis(1)));
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                callback();
            }
        });
        Release::new(move || released.store(true, Ordering::SeqCst))
    }
}

/// The loopback test client that keeps its server alive as long as a provider uses it, and
/// refuses anything but `127.0.0.1` (TS `LoopbackHttp`).
struct LoopbackHttp {
    client: TestHttpClient,
    _server: Option<Arc<LoopbackServer>>,
}

impl LoopbackHttp {
    fn new(server: Option<Arc<LoopbackServer>>) -> Self {
        Self {
            client: TestHttpClient::new(),
            _server: server,
        }
    }
}

impl HttpClientPort for LoopbackHttp {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        let url = Url::parse(&request.url).unwrap();
        assert_eq!(
            url.host_str(),
            Some("127.0.0.1"),
            "test client refuses non-loopback {}",
            request.url
        );
        self.client.request(request, opts)
    }
}

fn connect(origin: &str, token: Option<&str>) -> Arc<dyn HostingProviderPort> {
    GithubProviderFactory::new().create(ProviderContext {
        http: Arc::new(LoopbackHttp::new(None)),
        clock: Arc::new(RealClock {
            start: Instant::now(),
        }),
        host: Url::parse(origin).unwrap().authority().to_owned(),
        base_url: Some(origin.to_owned()),
        token: Arc::new(FnToken::fixed(token)),
    })
}

fn repo(origin: &str) -> HostedRepoId {
    HostedRepoId {
        host: Url::parse(origin).unwrap().authority().to_owned(),
        owner: "acme".to_owned(),
        name: "app".to_owned(),
    }
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn json_reply(status: u16, body: &Value) -> Reply {
    LoopbackResponse::new(status).json(body).into()
}

// ---- the shared contract over the loopback server ---------------------------------------------

/// TS `hostingProviderContract('loopback GHES', ...)`: the simulator served by a real server.
fn loopback_subject() -> hosting_provider::HostingContractSubject {
    let sim = Arc::new(GithubSimulator::new(SimOptions {
        api_prefix: "/api/v3".to_owned(),
        graphql_path: "/api/graphql".to_owned(),
        origin: "http://placeholder".to_owned(),
        web: "http://placeholder".to_owned(),
    }));
    let served = Arc::clone(&sim);
    let server = LoopbackServer::start(move |req: &RecordedRequest| {
        let out = served.handle(&SimRequest {
            method: req.method.clone(),
            url: Url::parse("http://x").unwrap().join(&req.target).unwrap(),
            headers: req.headers.clone(),
            body: (!req.body.is_empty()).then(|| req.body_text()),
        });
        let mut response = LoopbackResponse::new(out.status).body(out.body);
        for (k, v) in &out.headers {
            response = response.header(k, v);
        }
        response.into()
    })
    .unwrap();
    let host = server.host();
    let base_url = server.base_url().to_owned();
    let http: Arc<dyn HttpClientPort> = Arc::new(LoopbackHttp::new(Some(Arc::new(server))));
    github_subject(
        &http,
        &SubjectOptions {
            host,
            base_url: Some(base_url),
        },
    )
}

macro_rules! loopback_contract {
    ($($case:ident),+ $(,)?) => {
        /// The cases bound here, to check the list against the suite.
        const BOUND: &[&str] = &[$(stringify!($case)),+];
        $(
            #[test]
            #[ignore = "real-git"]
            fn $case() {
                block_on(hosting_provider::$case(loopback_subject()));
            }
        )+
    };
}

mod loopback_ghes_contract {
    use super::*;

    loopback_contract!(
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
    fn binds_every_case_of_the_suite() {
        assert_eq!(BOUND, hosting_provider::CASES);
    }
}

// ---- over a real local server (GHES-style http base URL) --------------------------------------

#[test]
#[ignore = "real-git"]
fn follows_a_same_origin_301_renamed_repository_and_keeps_the_token() {
    let origin: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
    let known = Arc::clone(&origin);
    let s = LoopbackServer::start(move |req| {
        if req.target == "/api/v3/repos/acme/app" {
            LoopbackResponse::new(301)
                .header("location", "/api/v3/repositories/42")
                .into()
        } else {
            let o = known.get().unwrap();
            json_reply(
                200,
                &json!({
                    "name": "app-new",
                    "full_name": "acme/app-new",
                    "owner": { "login": "acme" },
                    "html_url": format!("{o}/acme/app-new"),
                    "clone_url": format!("{o}/acme/app-new.git"),
                }),
            )
        }
    })
    .unwrap();
    origin.set(s.base_url().to_owned()).unwrap();
    let r = block_on(connect(s.base_url(), Some(TOKEN)).repo(&repo(s.base_url()), &none()));
    assert_eq!(r.unwrap().id.name, "app-new");
    let seen = s.requests();
    let targets: Vec<&str> = seen.iter().map(|x| x.target.as_str()).collect();
    assert_eq!(
        targets,
        ["/api/v3/repos/acme/app", "/api/v3/repositories/42"]
    );
    assert_eq!(
        seen[1].header("authorization"),
        Some(format!("Bearer {TOKEN}").as_str())
    );
}

#[test]
#[ignore = "real-git"]
fn never_sends_the_token_to_another_origin_on_a_cross_origin_redirect() {
    let other = LoopbackServer::start(|_| LoopbackResponse::new(200).body("{}").into()).unwrap();
    let steal = other.url("/steal");
    let s = LoopbackServer::start(move |_| {
        LoopbackResponse::new(302).header("location", &steal).into()
    })
    .unwrap();
    let r = block_on(connect(s.base_url(), Some(TOKEN)).current_user(&none()));
    assert!(r.is_err());
    assert!(other.requests().is_empty());
}

#[test]
#[ignore = "real-git"]
fn retries_a_transient_503_on_a_read_with_real_backoff_and_then_succeeds() {
    let n = AtomicUsize::new(0);
    let s = LoopbackServer::start(move |_| {
        if n.fetch_add(1, Ordering::SeqCst) == 0 {
            return LoopbackResponse::new(503).body("busy").into();
        }
        json_reply(200, &json!({ "login": "octocat" }))
    })
    .unwrap();
    let t0 = Instant::now();
    let r = block_on(connect(s.base_url(), Some(TOKEN)).current_user(&none()));
    assert_eq!(r.unwrap().login, "octocat");
    assert!(t0.elapsed() >= Duration::from_millis(240));
    assert_eq!(s.requests().len(), 2);
}

#[test]
#[ignore = "real-git"]
fn sends_exact_json_bodies_unicode_crlf_and_per_request_headers() {
    let s = LoopbackServer::start(|_| {
        json_reply(
            201,
            &json!({
                "number": 9,
                "title": "x",
                "html_url": "http://h/9",
                "state": "open",
                "user": { "login": "octocat" },
                "labels": [],
                "assignees": [],
            }),
        )
    })
    .unwrap();
    let r = block_on(connect(s.base_url(), Some(TOKEN)).issues().create(
        &repo(s.base_url()),
        &HostedIssueSpec {
            title: "Grüße \u{1F680}".to_owned(),
            body: "a\r\nb".to_owned(),
            labels: Vec::new(),
            assignees: Vec::new(),
        },
        &none(),
    ));
    assert!(r.is_ok());
    let seen = &s.requests()[0];
    assert_eq!(
        serde_json::from_slice::<Value>(&seen.body).unwrap(),
        json!({ "title": "Grüße \u{1F680}", "body": "a\r\nb", "labels": [], "assignees": [] })
    );
    assert!(
        seen.header("content-type")
            .unwrap()
            .starts_with("application/json")
    );
    assert_eq!(seen.header("x-github-api-version"), Some("2022-11-28"));
    assert_eq!(seen.method, "POST");
}

#[test]
#[ignore = "real-git"]
fn an_aborted_request_is_cancelled_and_the_connection_is_not_left_hanging() {
    let s = LoopbackServer::start(|_| Reply::Hang).unwrap();
    let token = CancellationToken::new();
    let canceller = token.clone();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        canceller.cancel();
    });
    let r =
        block_on(connect(s.base_url(), Some(TOKEN)).current_user(&CallOptions::with_cancel(token)));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    timer.join().unwrap();
}

#[test]
#[ignore = "real-git"]
fn a_connection_refused_is_a_retryable_io_error_after_the_bounded_retries() {
    let s = LoopbackServer::start(|_| Reply::Close).unwrap();
    let origin = s.base_url().to_owned();
    drop(s);
    let e = block_on(connect(&origin, Some(TOKEN)).current_user(&none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}
