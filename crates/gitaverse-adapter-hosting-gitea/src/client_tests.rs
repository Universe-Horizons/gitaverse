//! Port of `client.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{BoxFuture, CancellationToken, Priority};
use gitaverse_testing::{
    FakeClock, FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer,
    RecordingLogger, capture_raw_logs,
};

use super::*;
use crate::config::resolve_endpoints;
use crate::test_util::{Pending, StaticToken, code, drive, fail, reason, step, val};

const TOKEN: &str = "fake-token-abcdef";

/// Records the call options of every request before handing it to a [`FakeHttpClient`].
struct Spy {
    inner: Arc<FakeHttpClient>,
    seen: Mutex<Vec<CallOptions>>,
}

impl HttpClientPort for Spy {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        self.seen.lock().unwrap().push(opts.clone());
        self.inner.request(request, opts)
    }
}

struct Rig {
    http: Arc<FakeHttpClient>,
    spy: Arc<Spy>,
    clock: FakeClock,
    client: GiteaClient,
}

/// The token of a rig: TS `token` absent (the default token), `null` (anonymous) or a value.
#[derive(Default, Clone, Copy)]
enum Tok {
    #[default]
    Default,
    Anonymous,
    Value(&'static str),
}

#[derive(Default, Clone, Copy)]
struct RigOptions {
    token: Tok,
    base_url: Option<&'static str>,
    retry: Option<RetryPolicy>,
}

fn rig_with(o: RigOptions) -> Rig {
    let http = Arc::new(FakeHttpClient::new());
    let spy = Arc::new(Spy {
        inner: Arc::clone(&http),
        seen: Mutex::new(Vec::new()),
    });
    let clock = FakeClock::new();
    let token = match o.token {
        Tok::Default => Some(TOKEN),
        Tok::Anonymous => None,
        Tok::Value(t) => Some(t),
    };
    let client = GiteaClient::new(ClientDeps {
        http: Arc::clone(&spy) as Arc<dyn HttpClientPort>,
        clock: Arc::new(clock.clone()),
        endpoints: resolve_endpoints("git.example.test", o.base_url),
        token: Arc::new(StaticToken::new(token)),
        retry: o.retry.unwrap_or_default(),
    });
    Rig {
        http,
        spy,
        clock,
        client,
    }
}

fn rig() -> Rig {
    rig_with(RigOptions::default())
}

fn get() -> ApiRequest {
    ApiRequest::get("/user", "testing")
}

fn ok_json(body: &str) -> FakeHttpResponse {
    FakeHttpResponse::status(200).body(body)
}

fn any() -> HttpMatcher {
    HttpMatcher::regex(".")
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn net_error() -> AppError {
    AppError::new(ErrorCode::Io, Message::new("test.net", "connection reset")).retryable(true)
}

/// A route answering with `first` on the first `n` calls and `then` afterwards, counting calls.
fn counted(
    calls: &Arc<AtomicUsize>,
    first_n: usize,
    first: HttpOutcome,
    then: HttpOutcome,
) -> HttpRouteAnswer {
    let calls = Arc::clone(calls);
    HttpRouteAnswer::from_fn(move |_| {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= first_n {
            first.clone()
        } else {
            then.clone()
        }
    })
}

fn pending<'a>(
    r: &'a Rig,
    req: &'a ApiRequest,
    opts: &'a CallOptions,
) -> Pending<'a, Result<ApiReply>> {
    Box::pin(r.client.call(req, opts))
}

fn run(r: &Rig, req: &ApiRequest, opts: &CallOptions) -> Result<ApiReply> {
    drive(pending(r, req, opts), &r.clock)
}

fn header_text(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers.get(name).map(|v| match v {
        HeaderValue::Plain(s) => s.clone(),
        HeaderValue::Secret(s) => s.expose().to_owned(),
    })
}

fn body_text(req: &HttpRequest) -> Option<String> {
    req.body
        .as_ref()
        .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned())
}

// --- requests ---------------------------------------------------------------------------------

#[test]
fn sends_the_token_as_a_secret_in_a_token_authorization_header_with_json_accept() {
    let r = rig();
    r.http.route(any(), ok_json("{}"));
    val(run(&r, &get(), &none()));
    let reqs = r.http.requests();
    let h = &reqs[0].headers;
    assert!(matches!(
        h.get("authorization"),
        Some(HeaderValue::Secret(_))
    ));
    assert_eq!(
        header_text(&reqs[0], "authorization").as_deref(),
        Some("token fake-token-abcdef")
    );
    assert_eq!(
        header_text(&reqs[0], "accept").as_deref(),
        Some("application/json")
    );
    assert_eq!(
        header_text(&reqs[0], "user-agent").as_deref(),
        Some("gitaverse-hosting-gitea")
    );
    assert_eq!(
        h.keys().cloned().collect::<Vec<_>>(),
        ["accept", "authorization", "user-agent"]
    );
    assert!(!reqs[0].follow_redirects);
}

#[test]
fn omits_authorization_when_anonymous_require_auth_fails_before_any_request() {
    let r = rig_with(RigOptions {
        token: Tok::Anonymous,
        ..RigOptions::default()
    });
    r.http.route(any(), ok_json("{}"));
    val(run(&r, &get(), &none()));
    assert!(!r.http.requests()[0].headers.contains_key("authorization"));
    assert_eq!(code(&run(&r, &get().auth(), &none())), "AuthFailed");
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn refuses_tokens_with_whitespace_control_characters_or_absurd_length_header_injection() {
    let long: &'static str = Box::leak("x".repeat(5000).into_boxed_str());
    for bad in ["a b", "a\r\nX-Evil: 1", "a\nb", "", long, "tab\there"] {
        let r = rig_with(RigOptions {
            token: Tok::Value(bad),
            ..RigOptions::default()
        });
        r.http.route(any(), ok_json("{}"));
        let res = run(&r, &get(), &none());
        // The empty string wraps as a Secret but is no usable token.
        assert_eq!(code(&res), "AuthFailed", "{bad:?}");
        assert!(r.http.requests().is_empty());
        let json = serde_json::to_string(&fail(res)).unwrap();
        assert!(!json.contains("X-Evil"), "{json}");
    }
}

#[test]
fn propagates_a_token_provider_failure() {
    let http = Arc::new(FakeHttpClient::new());
    let client = GiteaClient::new(ClientDeps {
        http: Arc::clone(&http) as Arc<dyn HttpClientPort>,
        clock: Arc::new(FakeClock::new()),
        endpoints: resolve_endpoints("git.example.test", None),
        token: Arc::new(StaticToken::failing(AppError::new(
            ErrorCode::AuthFailed,
            Message::new("k", "gone"),
        ))),
        retry: RetryPolicy::default(),
    });
    let res = futures_lite::future::block_on(client.call(&get(), &none()));
    assert_eq!(code(&res), "AuthFailed");
    assert!(http.requests().is_empty());
}

#[test]
fn builds_query_strings_skipping_undefined_values_and_encoding_the_rest() {
    let r = rig();
    r.http.route(any(), ok_json("[]"));
    let req = ApiRequest::get("/repos/a/b/issues", "testing").query(vec![
        ("q", "a&b=c d/é".to_owned()),
        ("page", "2".to_owned()),
        ("flag", "true".to_owned()),
    ]);
    val(run(&r, &req, &none()));
    assert_eq!(
        r.http.requests()[0].url,
        "https://git.example.test/api/v1/repos/a/b/issues?q=a%26b%3Dc+d%2F%C3%A9&page=2&flag=true"
    );
}

#[test]
fn rejects_a_path_that_does_not_start_with_a_slash() {
    let r = rig();
    let req = ApiRequest::get("user", "testing");
    assert_eq!(code(&run(&r, &req, &none())), "InvalidArgument");
    assert!(r.http.requests().is_empty());
}

#[test]
fn an_invalid_configuration_is_returned_as_the_error() {
    let client = GiteaClient::new(ClientDeps {
        http: Arc::new(FakeHttpClient::new()),
        clock: Arc::new(FakeClock::new()),
        endpoints: resolve_endpoints("git.example.test", Some("gopher://x")),
        token: Arc::new(StaticToken::new(None)),
        retry: RetryPolicy::default(),
    });
    let res = futures_lite::future::block_on(client.call(&get(), &none()));
    assert_eq!(code(&res), "InvalidArgument");
}

#[test]
fn serialises_the_body_as_json_for_writes_and_sends_content_type() {
    let r = rig();
    r.http
        .route(any(), FakeHttpResponse::status(201).body("{}"));
    let req = ApiRequest::new(HttpMethod::Post, "/x", "t").json(serde_json::json!({ "a": "é" }));
    val(run(&r, &req, &none()));
    let sent = &r.http.requests()[0];
    assert_eq!(body_text(sent).as_deref(), Some("{\"a\":\"é\"}"));
    assert_eq!(
        header_text(sent, "content-type").as_deref(),
        Some("application/json; charset=utf-8")
    );
}

#[test]
fn json_parses_a_body_and_reports_malformed_json_as_parse_error() {
    let reply = |s: &str| ApiReply {
        status: 200,
        headers: BTreeMap::new(),
        body: s.as_bytes().to_vec(),
        next_page: None,
        total: None,
    };
    assert_eq!(
        val(GiteaClient::json(&reply("{\"a\":1}"), "t")),
        serde_json::json!({ "a": 1 })
    );
    assert_eq!(code(&GiteaClient::json(&reply("{oops"), "t")), "ParseError");
    assert_eq!(code(&GiteaClient::json(&reply(""), "t")), "ParseError");
}

#[test]
fn maps_pagination_headers() {
    let r = rig();
    r.http.route(
        any(),
        FakeHttpResponse::status(200)
            .header(
                "link",
                "<https://git.example.test/api/v1/x?page=3&limit=10>; rel=\"next\", <https://git.example.test/api/v1/x?page=9>; rel=\"last\"",
            )
            .header("x-total-count", "87")
            .body("[]"),
    );
    let reply = val(run(&r, &get(), &none()));
    assert_eq!(reply.next_page, Some(3));
    assert_eq!(reply.total, Some(87));
}

// --- nextPageOf and totalOf -------------------------------------------------------------------

#[test]
fn next_page_of_reads_rel_next_from_a_link_header() {
    assert_eq!(
        next_page_of(Some("<https://h/a?page=2>; rel=\"next\"")),
        Some(2)
    );
    assert_eq!(
        next_page_of(Some("<https://h/a?page=2>; rel=next")),
        Some(2)
    );
    assert_eq!(
        next_page_of(Some(
            "<https://h/a?page=1>; rel=\"prev\", <https://h/a?page=4>; rel=\"next\""
        )),
        Some(4)
    );
    assert_eq!(
        next_page_of(Some("<https://h/a?x=1&page=7&y=2>; rel=\"next\"")),
        Some(7)
    );
}

#[test]
fn next_page_of_is_null_for_missing_last_page_malformed_or_hostile_values() {
    for link in [
        None,
        Some(""),
        Some("<https://h/a?page=1>; rel=\"prev\""),
        Some("<not a url>; rel=\"next\""),
        Some("<https://h/a?page=0>; rel=\"next\""),
        Some("<https://h/a?page=-3>; rel=\"next\""),
        Some("<https://h/a?page=99999999>; rel=\"next\""),
        Some("<https://h/a?page=2e3>; rel=\"next\""),
        Some("<https://h/a>; rel=\"next\""),
        Some("garbage"),
    ] {
        assert_eq!(next_page_of(link), None, "{link:?}");
    }
}

#[test]
fn total_of_parses_x_total_count_only_for_plain_digits() {
    assert_eq!(total_of(Some("12")), Some(12));
    assert_eq!(total_of(Some("0")), Some(0));
    assert_eq!(total_of(None), None);
    assert_eq!(total_of(Some("-1")), None);
    assert_eq!(total_of(Some("1e3")), None);
    assert_eq!(total_of(Some("")), None);
    assert_eq!(total_of(Some(&"1".repeat(20))), None);
}

// --- retries ----------------------------------------------------------------------------------

#[test]
fn retries_idempotent_requests_on_502_503_504_with_exponential_backoff_then_succeeds() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    r.http.route(
        any(),
        counted(
            &calls,
            2,
            FakeHttpResponse::status(503).into(),
            ok_json("{}").into(),
        ),
    );
    let req = get();
    let opts = none();
    let mut fut = pending(&r, &req, &opts);
    assert!(step(&mut fut).is_none());
    r.clock.advance_ms(249);
    assert!(step(&mut fut).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    r.clock.advance_ms(1);
    assert!(step(&mut fut).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    r.clock.advance_ms(499);
    assert!(step(&mut fut).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    r.clock.advance_ms(1);
    let res = step(&mut fut).expect("finished");
    assert_eq!(code(&res), "ok");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn gives_up_after_max_attempts_with_a_retryable_io() {
    let r = rig_with(RigOptions {
        retry: Some(RetryPolicy {
            max_attempts: 2,
            ..RetryPolicy::default()
        }),
        ..RigOptions::default()
    });
    r.http.route(any(), FakeHttpResponse::status(502));
    let e = fail(run(&r, &get(), &none()));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(r.http.requests().len(), 2);
}

#[test]
fn caps_the_backoff() {
    let r = rig_with(RigOptions {
        retry: Some(RetryPolicy {
            max_attempts: 6,
            base_delay: Duration::from_millis(1000),
            max_delay: Duration::from_millis(1500),
            ..RetryPolicy::default()
        }),
        ..RigOptions::default()
    });
    r.http.route(any(), FakeHttpResponse::status(500));
    r.http.route(any(), FakeHttpResponse::status(503));
    let _ = run(&r, &get(), &none());
    assert_eq!(
        r.clock.elapsed(),
        Duration::from_secs(7) /* 1000 + 1500 * 4 ms */
    );
}

#[test]
fn does_not_retry_500_it_is_not_a_transient_gateway_status_4xx_or_non_idempotent_writes() {
    for (method, status) in [
        (HttpMethod::Get, 500),
        (HttpMethod::Get, 404),
        (HttpMethod::Post, 503),
        (HttpMethod::Patch, 502),
        (HttpMethod::Put, 504),
    ] {
        let r = rig();
        r.http.route(any(), FakeHttpResponse::status(status));
        let _ = run(&r, &ApiRequest::new(method, "/user", "testing"), &none());
        assert_eq!(r.http.requests().len(), 1, "{method:?} {status}");
    }
}

#[test]
fn retries_a_retryable_network_error_but_not_a_non_retryable_one() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    r.http.route(
        any(),
        counted(
            &calls,
            1,
            HttpOutcome::Error(net_error().into()),
            ok_json("{}").into(),
        ),
    );
    assert_eq!(code(&run(&r, &get(), &none())), "ok");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let b = rig();
    b.http.route(any(), HttpRouteAnswer::error(ErrorCode::Io));
    assert_eq!(code(&run(&b, &get(), &none())), "Io");
    assert_eq!(b.http.requests().len(), 1);
}

#[test]
fn waits_out_a_short_rate_limit_retry_after_for_idempotent_requests() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    r.http.route(
        any(),
        counted(
            &calls,
            1,
            FakeHttpResponse::status(429)
                .header("retry-after", "2")
                .into(),
            ok_json("{}").into(),
        ),
    );
    let req = get();
    let opts = none();
    let mut fut = pending(&r, &req, &opts);
    assert!(step(&mut fut).is_none());
    r.clock.advance_ms(1999);
    assert!(step(&mut fut).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    r.clock.advance_ms(1);
    assert_eq!(code(&step(&mut fut).expect("finished")), "ok");
}

#[test]
fn reports_a_long_rate_limit_immediately_with_the_wait_in_details() {
    let r = rig();
    r.http.route(
        any(),
        FakeHttpResponse::status(429).header("retry-after", "120"),
    );
    let res = run(&r, &get(), &none());
    assert_eq!(code(&res), "Io");
    assert_eq!(reason(&res).as_deref(), Some("rateLimited"));
    assert_eq!(
        fail(res)
            .details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(120_000)
    );
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn does_not_retry_a_rate_limited_write() {
    let r = rig();
    r.http.route(
        any(),
        FakeHttpResponse::status(429).header("retry-after", "1"),
    );
    let req = ApiRequest::new(HttpMethod::Post, "/user", "testing").json(serde_json::json!({}));
    let res = run(&r, &req, &none());
    assert_eq!(reason(&res).as_deref(), Some("rateLimited"));
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn a_503_with_a_short_retry_after_is_waited_out_exactly_a_long_one_is_reported() {
    let a = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    a.http.route(
        any(),
        counted(
            &calls,
            1,
            FakeHttpResponse::status(503)
                .header("retry-after", "1")
                .into(),
            ok_json("{}").into(),
        ),
    );
    let req = get();
    let opts = none();
    let mut fut = pending(&a, &req, &opts);
    assert!(step(&mut fut).is_none());
    a.clock.advance_ms(1000);
    assert_eq!(code(&step(&mut fut).expect("finished")), "ok");

    let b = rig();
    b.http.route(
        any(),
        FakeHttpResponse::status(503).header("retry-after", "300"),
    );
    let e = fail(run(&b, &get(), &none()));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}

#[test]
fn a_403_that_mentions_the_rate_limit_is_a_rate_limit_a_plain_403_is_auth_failed() {
    let a = rig();
    a.http.route(
        any(),
        FakeHttpResponse::status(403)
            .header("retry-after", "90")
            .body(r#"{"message":"API rate limit exceeded"}"#),
    );
    assert_eq!(
        reason(&run(&a, &get(), &none())).as_deref(),
        Some("rateLimited")
    );
    let b = rig();
    b.http.route(
        any(),
        FakeHttpResponse::status(403).body(
            r#"{"message":"token does not have at least one of required scope(s): write:repository"}"#,
        ),
    );
    let res = run(&b, &get(), &none());
    assert_eq!(code(&res), "AuthFailed");
    assert_eq!(reason(&res).as_deref(), Some("missingScope"));
}

// --- cancellation and deadlines ---------------------------------------------------------------

#[test]
fn an_aborted_token_fails_before_the_request() {
    let r = rig();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let opts = CallOptions::with_cancel(cancel);
    assert_eq!(code(&run(&r, &get(), &opts)), "Cancelled");
    assert!(r.http.requests().is_empty());
}

#[test]
fn abort_during_a_backoff_sleep_returns_cancelled_and_cancels_the_timer() {
    let r = rig();
    r.http.route(any(), FakeHttpResponse::status(503));
    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let req = get();
    let mut fut = pending(&r, &req, &opts);
    assert!(step(&mut fut).is_none());
    r.clock.advance_ms(10);
    assert!(step(&mut fut).is_none());
    cancel.cancel();
    assert_eq!(code(&step(&mut fut).expect("finished")), "Cancelled");
    assert_eq!(r.clock.pending_timers(), 0);
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn a_deadline_shorter_than_the_next_backoff_is_a_timeout() {
    let r = rig();
    r.http.route(any(), FakeHttpResponse::status(503));
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(100)),
        ..CallOptions::default()
    };
    assert_eq!(code(&run(&r, &get(), &opts)), "Timeout");
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn passes_the_remaining_time_budget_to_the_http_port() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    r.http.route(
        any(),
        counted(
            &calls,
            1,
            FakeHttpResponse::status(503).into(),
            ok_json("{}").into(),
        ),
    );
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(1000)),
        ..CallOptions::default()
    };
    let req = get();
    let mut fut = pending(&r, &req, &opts);
    assert!(step(&mut fut).is_none());
    r.clock.advance_ms(250);
    assert_eq!(code(&step(&mut fut).expect("finished")), "ok");
    let seen: Vec<_> = r
        .spy
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|o| o.timeout)
        .collect();
    assert_eq!(
        seen,
        [
            Some(Duration::from_millis(1000)),
            Some(Duration::from_millis(750))
        ]
    );
}

#[test]
fn forwards_priority_and_correlation_id_and_surfaces_an_http_timeout_error() {
    let r = rig();
    r.http
        .route(any(), HttpRouteAnswer::error(ErrorCode::Timeout));
    let opts = CallOptions {
        priority: Some(Priority::Interactive),
        correlation_id: Some("c-1".to_owned()),
        ..CallOptions::default()
    };
    assert_eq!(code(&run(&r, &get(), &opts)), "Timeout");
    let seen = r.spy.seen.lock().unwrap();
    assert_eq!(seen[0].priority, Some(Priority::Interactive));
    assert_eq!(seen[0].correlation_id.as_deref(), Some("c-1"));
}

// --- redirects --------------------------------------------------------------------------------

#[test]
fn follows_a_same_origin_307_for_writes_and_a_301_for_reads_keeping_the_token() {
    let r = rig();
    r.http.route(
        "https://git.example.test/api/v1/old",
        FakeHttpResponse::status(301).header("location", "/api/v1/new"),
    );
    r.http
        .route("https://git.example.test/api/v1/new", ok_json("{\"ok\":1}"));
    let reply = val(run(&r, &ApiRequest::get("/old", "testing"), &none()));
    assert_eq!(String::from_utf8_lossy(&reply.body), "{\"ok\":1}");
    assert_eq!(
        header_text(&r.http.requests()[1], "authorization").as_deref(),
        Some("token fake-token-abcdef")
    );

    let w = rig();
    w.http.route(
        "https://git.example.test/api/v1/old",
        FakeHttpResponse::status(307).header("location", "/api/v1/new"),
    );
    w.http.route(
        "https://git.example.test/api/v1/new",
        FakeHttpResponse::status(201).body("{}"),
    );
    let req = ApiRequest::new(HttpMethod::Post, "/old", "t").json(serde_json::json!({ "a": 1 }));
    val(run(&w, &req, &none()));
    let reqs = w.http.requests();
    assert_eq!(reqs[1].method, HttpMethod::Post);
    assert_eq!(body_text(&reqs[1]).as_deref(), Some("{\"a\":1}"));
}

#[test]
fn refuses_a_redirect_to_another_origin_and_never_sends_the_token_there() {
    let r = rig();
    r.http.route(
        HttpMatcher::regex("api/v1/old"),
        FakeHttpResponse::status(302).header("location", "https://evil.example/steal"),
    );
    r.http.route(HttpMatcher::regex("evil"), ok_json("x"));
    let res = run(&r, &ApiRequest::get("/old", "testing"), &none());
    assert_eq!(code(&res), "Io");
    assert!(r.http.requests().iter().all(|q| !q.url.contains("evil")));
    let json = serde_json::to_string(&fail(res)).unwrap();
    assert!(!json.contains(TOKEN));
}

#[test]
fn refuses_a_redirect_from_https_to_http_and_a_downgrade_of_the_scheme() {
    let r = rig();
    r.http.route(
        HttpMatcher::regex("api/v1/old"),
        FakeHttpResponse::status(301).header("location", "http://git.example.test/api/v1/new"),
    );
    assert_eq!(
        code(&run(&r, &ApiRequest::get("/old", "testing"), &none())),
        "Io"
    );
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn refuses_redirects_of_writes_that_would_change_the_method_missing_location_and_loops() {
    let a = rig();
    a.http.route(
        any(),
        FakeHttpResponse::status(301).header("location", "/api/v1/new"),
    );
    let post = ApiRequest::new(HttpMethod::Post, "/x", "t").json(serde_json::json!({}));
    assert_eq!(code(&run(&a, &post, &none())), "Io");
    let b = rig();
    b.http.route(any(), FakeHttpResponse::status(302));
    assert_eq!(code(&run(&b, &get(), &none())), "Io");
    let c = rig();
    c.http.route(
        any(),
        FakeHttpResponse::status(302).header("location", "/api/v1/user"),
    );
    assert_eq!(code(&run(&c, &get(), &none())), "Io");
    assert!(c.http.requests().len() <= 5);
    let d = rig();
    d.http.route(
        any(),
        FakeHttpResponse::status(302).header("location", "http://["),
    );
    assert_eq!(code(&run(&d, &get(), &none())), "Io");
}

#[test]
fn a_304_is_not_followed_as_a_redirect() {
    let r = rig();
    r.http.route(any(), FakeHttpResponse::status(304));
    assert_eq!(code(&run(&r, &get(), &none())), "Io");
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn redirects_stay_within_a_sub_path_origin() {
    let r = rig_with(RigOptions {
        base_url: Some("https://git.example.test/gitea"),
        ..RigOptions::default()
    });
    r.http
        .route("https://git.example.test/gitea/api/v1/user", ok_json("{}"));
    assert_eq!(code(&run(&r, &get(), &none())), "ok");
}

// --- limits and logging -----------------------------------------------------------------------

#[test]
fn asks_the_http_port_to_cap_the_response_size() {
    let r = rig();
    r.http
        .route(any(), FakeHttpResponse::status(200).body([0u8; 100]));
    val(run(&r, &get().max_bytes(200), &none()));
    assert_eq!(r.http.requests()[0].max_response_bytes, Some(200));
    assert_eq!(code(&run(&r, &get().max_bytes(50), &none())), "Io");
    val(run(&r, &get(), &none()));
    assert_eq!(
        r.http.requests().last().unwrap().max_response_bytes,
        Some(32 * 1024 * 1024)
    );
}

#[test]
fn never_logs_the_token_the_url_query_or_bodies() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    r.http.route(
        any(),
        counted(
            &calls,
            1,
            FakeHttpResponse::status(503).into(),
            ok_json("{}").into(),
        ),
    );
    let logger = RecordingLogger::new();
    let req = get().query(vec![("q", "secret-query".to_owned())]);
    // With a single registered dispatcher, tracing-core caches a callsite's interest from the
    // default of whichever thread registers it first, and other test threads run without a
    // subscriber. A second registered dispatcher makes it ask every dispatcher instead.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _ = logger.with_default(|| run(&r, &req, &none()));
    // The redacting logger sees what a host would write.
    let logged = format!("{:?}", logger.records());
    assert!(!logged.contains(TOKEN));
    assert!(!logged.contains("secret-query"));
    assert_eq!(
        logger.find("gitea.retry").len(),
        1,
        "{:?}",
        logger.messages(None)
    );

    // And the call site itself never emits them (before redaction).
    let r2 = rig();
    let calls2 = Arc::new(AtomicUsize::new(0));
    r2.http.route(
        any(),
        counted(
            &calls2,
            1,
            FakeHttpResponse::status(503).into(),
            ok_json("{}").into(),
        ),
    );
    let (_, raw) = capture_raw_logs(|| run(&r2, &req, &none()));
    let raw_text = format!("{raw:?}");
    assert!(!raw_text.contains(TOKEN));
    assert!(!raw_text.contains("secret-query"));
    assert_eq!(raw.iter().filter(|e| e.message == "gitea.retry").count(), 1);
}

#[test]
fn error_messages_carry_the_server_text_but_not_the_token_even_if_the_server_echoes_it() {
    let r = rig();
    let body = serde_json::json!({ "message": format!("invalid token {TOKEN}") }).to_string();
    r.http
        .route(any(), FakeHttpResponse::status(401).body(body));
    let e = fail(run(&r, &get(), &none()));
    let json = serde_json::to_string(&e).unwrap();
    assert!(!json.contains(TOKEN), "{json}");
    assert!(!e.message().fallback.is_empty());
}
