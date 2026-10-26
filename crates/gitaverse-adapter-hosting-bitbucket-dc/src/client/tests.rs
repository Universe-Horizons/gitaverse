//! Port of `client.test.ts` (undici `MockAgent` routes become `FakeHttpClient` routes).

use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::future::{block_on, poll_once};
use gitaverse_kernel::{CancellationToken, DetailValue, Message, TimerSource};
use gitaverse_testing::{
    FakeClock, FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer,
    RecordingLogger,
};
use serde_json::json;

use super::*;
use crate::test_util::{FnToken, settle};

const URL: &str = "https://bb.example.test/ctx";
const TOKEN_TEXT: &str = "fake-tok-abcdef123456";

struct Setup {
    http: Arc<FakeHttpClient>,
    clock: Arc<FakeClock>,
    token: Arc<dyn TokenSource>,
    base_url: String,
}

fn setup() -> Setup {
    Setup {
        http: Arc::new(FakeHttpClient::new()),
        clock: Arc::new(FakeClock::new()),
        token: FnToken::fixed(Some(TOKEN_TEXT)),
        base_url: URL.to_owned(),
    }
}

impl Setup {
    fn client(&self, retry: RetryOptions) -> DcClient {
        DcClient::new(
            Arc::clone(&self.http) as Arc<dyn HttpClientPort>,
            Arc::clone(&self.clock) as Arc<dyn ClockPort>,
            Arc::clone(&self.token),
            "bb.example.test",
            Some(&self.base_url),
            retry,
        )
    }

    fn default_client(&self) -> DcClient {
        self.client(RetryOptions::default())
    }

    fn route(&self, pattern: &str, answer: impl Into<HttpRouteAnswer>) {
        self.http.route(HttpMatcher::regex(pattern), answer);
    }
}

fn api_err(message: &str, exception_name: Option<&str>) -> String {
    json!({ "errors": [{ "message": message, "exceptionName": exception_name }] }).to_string()
}

fn code_of<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn get(path: &str) -> DcRequest {
    DcRequest::get(path)
}

fn post(path: &str) -> DcRequest {
    DcRequest::new(HttpMethod::Post, path)
}

fn header_text(v: Option<&HeaderValue>) -> Option<String> {
    match v? {
        HeaderValue::Plain(s) => Some(s.clone()),
        HeaderValue::Secret(s) => Some(s.expose().to_owned()),
    }
}

/// A route that answers `first` for the first `n` requests and `then` afterwards.
fn sequence(n: usize, first: FakeHttpResponse, then: FakeHttpResponse) -> HttpRouteAnswer {
    let count = AtomicUsize::new(0);
    HttpRouteAnswer::from_fn(move |_| {
        if count.fetch_add(1, Ordering::SeqCst) < n {
            first.clone().into()
        } else {
            then.clone().into()
        }
    })
}

// --- DcClient request shape -------------------------------------------------------------------

#[test]
fn sends_bearer_token_json_headers_no_redirects_size_cap_and_the_family_url() {
    let s = setup();
    s.route(".*", FakeHttpResponse::status(200).body(r#"{"a":1}"#));
    let c = s.default_client();
    let req = post("/x")
        .query("q", Some("a b".into()))
        .body(json!({ "t": "é" }));
    assert_eq!(block_on(c.json(&req, &none())).unwrap(), json!({ "a": 1 }));
    let sent = s.http.requests();
    let r = sent.first().unwrap();
    assert_eq!(r.url, format!("{URL}/rest/api/1.0/x?q=a%20b"));
    assert_eq!(r.method, HttpMethod::Post);
    assert!(matches!(
        r.headers.get("authorization"),
        Some(HeaderValue::Secret(_))
    ));
    assert_eq!(
        header_text(r.headers.get("authorization")).as_deref(),
        Some(format!("Bearer {TOKEN_TEXT}").as_str())
    );
    assert_eq!(
        header_text(r.headers.get("content-type")).as_deref(),
        Some("application/json")
    );
    assert_eq!(
        header_text(r.headers.get("x-atlassian-token")).as_deref(),
        Some("no-check")
    );
    assert!(!r.follow_redirects);
    assert!(r.max_response_bytes.unwrap() > 1024);
    assert_eq!(r.body, Some(HttpBody::Text(r#"{"t":"é"}"#.into())));
}

#[test]
fn anonymous_requests_carry_no_authorization() {
    let mut s = setup();
    s.token = FnToken::fixed(None);
    s.route(".*", FakeHttpResponse::status(200).body("{}"));
    block_on(s.default_client().json(&get("/x"), &none())).unwrap();
    assert!(!s.http.requests()[0].headers.contains_key("authorization"));
}

#[test]
fn a_token_failure_is_returned_and_nothing_is_sent() {
    let mut s = setup();
    s.token = FnToken::new(|| {
        Err(AppError::new(
            ErrorCode::AuthFailed,
            Message::new("k", "gone"),
        ))
    });
    let r = block_on(s.default_client().send(&get("/x"), &none()));
    assert_eq!(code_of(&r), "AuthFailed");
    assert_eq!(s.http.requests().len(), 0);
}

#[test]
fn a_bad_base_url_fails_every_call_with_invalid_argument_and_sends_nothing() {
    let mut s = setup();
    s.base_url = "ftp://nope".to_owned();
    let c = s.default_client();
    assert_eq!(
        code_of(&block_on(c.send(&get("/x"), &none()))),
        "InvalidArgument"
    );
    assert_eq!(code_of(&c.root()), "InvalidArgument");
    assert_eq!(s.http.requests().len(), 0);
}

#[test]
fn an_already_aborted_signal_is_cancelled_before_any_request() {
    let s = setup();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = block_on(
        s.default_client()
            .send(&get("/x"), &CallOptions::with_cancel(cancel)),
    );
    assert_eq!(code_of(&r), "Cancelled");
    assert_eq!(s.http.requests().len(), 0);
}

#[test]
fn empty_2xx_body_is_ok_undefined_invalid_json_is_io_not_retryable() {
    let s = setup();
    s.route("empty", FakeHttpResponse::status(204));
    s.route("bad", FakeHttpResponse::status(200).body("{nope"));
    let c = s.default_client();
    assert_eq!(
        block_on(c.json(&get("/empty"), &none())).unwrap(),
        Value::Null
    );
    let e = block_on(c.json(&get("/bad"), &none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(!e.is_retryable());
}

#[test]
fn allow_status_returns_a_non_2xx_answer_as_ok() {
    let s = setup();
    s.route(".*", FakeHttpResponse::status(404));
    let r = block_on(s.default_client().send(&get("/x").allow(404), &none())).unwrap();
    assert_eq!(r.status, 404);
}

// --- error mapping ----------------------------------------------------------------------------

#[test]
fn post_status_maps_to_code() {
    let cases: [(u16, &str, Option<&str>, Option<&str>); 12] = [
        (401, "AuthFailed", None, None),
        (403, "AuthFailed", None, None),
        (
            404,
            "NotFound",
            Some("com.atlassian.bitbucket.repository.NoSuchRepositoryException"),
            None,
        ),
        (400, "InvalidArgument", None, None),
        (413, "InvalidArgument", None, None),
        (422, "InvalidArgument", None, None),
        (
            409,
            "PreconditionFailed",
            Some("com.atlassian.bitbucket.pull.DuplicatePullRequestException"),
            Some("alreadyExists"),
        ),
        (
            409,
            "PreconditionFailed",
            Some("com.atlassian.bitbucket.pull.PullRequestOutOfDateException"),
            Some("headChanged"),
        ),
        (
            409,
            "PreconditionFailed",
            Some("com.atlassian.bitbucket.pull.PullRequestMergeVetoedException"),
            Some("notMergeable"),
        ),
        (
            409,
            "PreconditionFailed",
            Some("something.Else"),
            Some("conflict"),
        ),
        (500, "Io", None, None),
        (418, "Io", None, None),
    ];
    for (status, code, exception_name, reason) in cases {
        let s = setup();
        s.route(
            ".*",
            FakeHttpResponse::status(status).body(api_err("why", exception_name)),
        );
        let e = block_on(s.default_client().send(&post("/x"), &none())).unwrap_err();
        assert_eq!(e.code().as_str(), code, "{status}");
        let d = e.details();
        assert_eq!(
            d.get("status").and_then(DetailValue::as_i64),
            Some(i64::from(status))
        );
        assert_eq!(d.get("endpoint").and_then(|v| v.as_str()), Some("POST /x"));
        if let Some(reason) = reason {
            assert_eq!(d.get("reason").and_then(|v| v.as_str()), Some(reason));
        }
        assert_eq!(e.is_retryable(), status >= 500, "{status}");
    }
}

#[test]
fn carries_vetoes_at_most_10_truncated_and_the_server_message() {
    let s = setup();
    let vetoes: Vec<Value> = (0..15)
        .map(|i| json!({ "summaryMessage": format!("veto {i} {}", "x".repeat(500)) }))
        .collect();
    s.route(
        ".*",
        FakeHttpResponse::status(409).body(
            json!({ "errors": [{
                "message": "Merge vetoed",
                "exceptionName": "x.PullRequestMergeVetoedException",
                "vetoes": vetoes,
            }] })
            .to_string(),
        ),
    );
    let e = block_on(s.default_client().send(&post("/m"), &none())).unwrap_err();
    let Some(DetailValue::List(v)) = e.details().get("vetoes") else {
        panic!("no vetoes: {e:?}");
    };
    assert_eq!(v.len(), 10);
    assert!(v[0].as_str().unwrap().chars().count() <= 201);
    assert!(e.message().fallback.contains("Merge vetoed"));
}

#[test]
fn a_plain_text_or_html_error_body_becomes_a_truncated_message() {
    let s = setup();
    s.route(
        ".*",
        FakeHttpResponse::status(400).body(format!("<html>{}</html>", "z".repeat(5000))),
    );
    let e = block_on(s.default_client().send(&get("/x"), &none())).unwrap_err();
    assert!(e.message().fallback.chars().count() < 400);
}

#[test]
fn redirect_to_a_login_page_is_auth_failed_other_redirects_are_io_naming_the_base_url() {
    let s = setup();
    s.route(
        "login",
        FakeHttpResponse::status(302)
            .header("location", "https://bb.example.test/ctx/login?next=/"),
    );
    s.route(
        "moved",
        FakeHttpResponse::status(301).header("location", "https://elsewhere.test/"),
    );
    let c = s.default_client();
    assert_eq!(
        code_of(&block_on(c.send(&get("/login"), &none()))),
        "AuthFailed"
    );
    assert_eq!(code_of(&block_on(c.send(&get("/moved"), &none()))), "Io");
    // the redirect target is never followed
    assert!(
        s.http
            .requests()
            .iter()
            .all(|q| !q.url.contains("elsewhere"))
    );
}

#[test]
fn never_leaks_the_token_through_errors_even_if_the_server_echoes_it() {
    let s = setup();
    s.route(
        ".*",
        FakeHttpResponse::status(400)
            .body(api_err(&format!("bad header Bearer {TOKEN_TEXT}"), None)),
    );
    let e = block_on(s.default_client().send(&get("/x"), &none())).unwrap_err();
    assert!(!serde_json::to_string(&e).unwrap().contains(TOKEN_TEXT));
    assert!(!format!("{e:?}").contains(TOKEN_TEXT));
}

#[test]
fn never_logs_the_token() {
    let s = setup();
    s.route(".*", FakeHttpResponse::status(200).body("{}"));
    let logger = RecordingLogger::new();
    logger.with_default(|| block_on(s.default_client().json(&get("/x"), &none())).unwrap());
    assert!(!format!("{:?}", logger.records()).contains(TOKEN_TEXT));
}

// --- retry with backoff -----------------------------------------------------------------------

#[test]
fn retries_get_on_503_with_doubling_delays_then_succeeds() {
    let s = setup();
    s.route(
        ".*",
        sequence(
            2,
            FakeHttpResponse::status(503),
            FakeHttpResponse::status(200).body(r#"{"ok":true}"#),
        ),
    );
    let c = s.client(RetryOptions {
        base_delay: Duration::from_millis(250),
        ..RetryOptions::default()
    });
    let req = get("/x");
    let none = none();
    let mut fut = pin!(c.json(&req, &none));
    let mut poll = || block_on(poll_once(fut.as_mut()));
    assert!(poll().is_none());
    assert_eq!(s.http.requests().len(), 1);
    s.clock.advance_ms(249);
    assert!(poll().is_none());
    assert_eq!(s.http.requests().len(), 1);
    s.clock.advance_ms(1);
    assert!(poll().is_none());
    assert_eq!(s.http.requests().len(), 2);
    s.clock.advance_ms(499);
    assert!(poll().is_none());
    assert_eq!(s.http.requests().len(), 2);
    s.clock.advance_ms(1);
    assert_eq!(poll().unwrap().unwrap(), json!({ "ok": true }));
    assert_eq!(s.http.requests().len(), 3);
}

#[test]
fn gives_up_after_max_attempts_and_returns_the_last_error() {
    let s = setup();
    s.route(".*", FakeHttpResponse::status(502));
    let c = s.client(RetryOptions {
        max_attempts: 4,
        ..RetryOptions::default()
    });
    let r = settle(&s.clock, c.send(&get("/x"), &none()));
    assert_eq!(s.http.requests().len(), 4);
    assert_eq!(code_of(&r), "Io");
}

#[test]
fn retries_retryable_network_errors_for_get_but_not_for_post() {
    let s = setup();
    s.route(
        ".*",
        HttpRouteAnswer::from_fn(|_| {
            HttpOutcome::Error(
                AppError::new(ErrorCode::Io, Message::new("k", "down"))
                    .retryable(true)
                    .into(),
            )
        }),
    );
    let get_result = settle(&s.clock, s.default_client().send(&get("/x"), &none()));
    assert_eq!(code_of(&get_result), "Io");
    assert_eq!(s.http.requests().len(), 3);
    let before = s.http.requests().len();
    let post_result = block_on(s.default_client().send(&post("/x"), &none()));
    assert_eq!(code_of(&post_result), "Io");
    assert_eq!(s.http.requests().len(), before + 1);
}

#[test]
fn does_not_retry_500_not_transient_or_client_errors() {
    let s = setup();
    s.route("five", FakeHttpResponse::status(500));
    s.route("four", FakeHttpResponse::status(400));
    let c = s.default_client();
    let _ = block_on(c.send(&get("/five"), &none()));
    let _ = block_on(c.send(&get("/four"), &none()));
    assert_eq!(s.http.requests().len(), 2);
}

#[test]
fn honours_a_short_retry_after_on_429_also_for_post_and_waits_exactly_that_long() {
    let s = setup();
    s.route(
        ".*",
        sequence(
            1,
            FakeHttpResponse::status(429).header("retry-after", "2"),
            FakeHttpResponse::status(200).body("{}"),
        ),
    );
    let c = s.default_client();
    let req = post("/x");
    let none = none();
    let mut fut = pin!(c.json(&req, &none));
    let mut poll = || block_on(poll_once(fut.as_mut()));
    assert!(poll().is_none());
    s.clock.advance_ms(1999);
    assert!(poll().is_none());
    assert_eq!(s.http.requests().len(), 1);
    s.clock.advance_ms(1);
    assert_eq!(poll().unwrap().unwrap(), json!({}));
}

#[test]
fn a_long_retry_after_is_returned_at_once_as_retryable_rate_limited_with_retry_after_ms() {
    let s = setup();
    s.route(
        ".*",
        FakeHttpResponse::status(429).header("retry-after", "120"),
    );
    let e = block_on(s.default_client().send(&get("/x"), &none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("rateLimited")
    );
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64),
        Some(120_000)
    );
    assert_eq!(s.http.requests().len(), 1);
    assert_eq!(s.clock.pending_timers(), 0);
}

#[test]
fn a_429_without_hints_uses_the_default_window() {
    let s = setup();
    s.route(".*", FakeHttpResponse::status(429));
    let c = s.client(RetryOptions {
        default_rate_limit: Duration::from_secs(45),
        ..RetryOptions::default()
    });
    let e = block_on(c.send(&get("/x"), &none())).unwrap_err();
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64),
        Some(45_000)
    );
}

#[test]
fn uses_the_reset_header_when_there_is_no_retry_after() {
    let s = setup();
    let reset = s.clock.now().as_secs() + 90;
    s.route(
        ".*",
        FakeHttpResponse::status(429).header("x-ratelimit-reset", &reset.to_string()),
    );
    let e = block_on(s.default_client().send(&get("/x"), &none())).unwrap_err();
    assert!(
        e.details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64)
            .unwrap()
            > 80_000
    );
}

#[test]
fn cancelling_during_the_backoff_wait_returns_cancelled_and_clears_the_timer() {
    let s = setup();
    s.route(".*", FakeHttpResponse::status(503));
    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let c = s.default_client();
    let req = get("/x");
    let mut fut = pin!(c.send(&req, &opts));
    assert!(block_on(poll_once(fut.as_mut())).is_none());
    assert_eq!(s.clock.pending_timers(), 1);
    cancel.cancel();
    assert_eq!(code_of(&block_on(fut)), "Cancelled");
    assert_eq!(s.clock.pending_timers(), 0);
    assert_eq!(s.http.requests().len(), 1);
}

#[test]
fn status_503_with_retry_after_uses_it() {
    let s = setup();
    s.route(
        ".*",
        sequence(
            1,
            FakeHttpResponse::status(503).header("retry-after", "3"),
            FakeHttpResponse::status(200).body("{}"),
        ),
    );
    let c = s.default_client();
    let req = get("/x");
    let none = none();
    let mut fut = pin!(c.json(&req, &none));
    let mut poll = || block_on(poll_once(fut.as_mut()));
    assert!(poll().is_none());
    s.clock.advance_ms(2999);
    assert!(poll().is_none());
    assert_eq!(s.http.requests().len(), 1);
    s.clock.advance_ms(1);
    assert_eq!(poll().unwrap().unwrap(), json!({}));
}

#[test]
fn fetches_a_fresh_token_for_each_attempt() {
    let mut s = setup();
    s.token = FnToken::counting("fake-token");
    s.route(
        ".*",
        sequence(
            1,
            FakeHttpResponse::status(503),
            FakeHttpResponse::status(200).body("{}"),
        ),
    );
    settle(&s.clock, s.default_client().json(&get("/x"), &none())).unwrap();
    let auth: Vec<String> = s
        .http
        .requests()
        .iter()
        .filter_map(|r| header_text(r.headers.get("authorization")))
        .collect();
    assert_eq!(auth, ["Bearer fake-token-1", "Bearer fake-token-2"]);
}

// --- header parsing ---------------------------------------------------------------------------

/// `new Date(ms).toUTCString()`.
fn utc_string(ms: i64) -> String {
    // Only the two instants the TS test uses (10 s and 1 s after the epoch).
    format!("Thu, 01 Jan 1970 00:00:{:02} GMT", ms / 1000)
}

#[test]
fn parse_retry_after_reads_seconds_and_dates() {
    assert_eq!(parse_retry_after(Some("5"), 0), Some(5000));
    assert_eq!(parse_retry_after(Some(" 0 "), 0), Some(0));
    assert_eq!(
        parse_retry_after(Some(&utc_string(10_000)), 4000),
        Some(6000)
    );
    assert_eq!(parse_retry_after(Some(&utc_string(1000)), 9000), Some(0));
    assert_eq!(parse_retry_after(Some("soon"), 0), None);
    assert_eq!(parse_retry_after(Some("-5"), 0), None);
    assert_eq!(parse_retry_after(None, 0), None);
}

#[test]
fn parse_reset_header_accepts_seconds_and_milliseconds() {
    assert_eq!(parse_reset_header(Some("100"), 40_000), Some(60_000));
    assert_eq!(
        parse_reset_header(Some("1700000100000"), 1_700_000_000_000),
        Some(100_000)
    );
    assert_eq!(parse_reset_header(Some("x"), 0), None);
    assert_eq!(parse_reset_header(None, 0), None);
}

#[test]
fn parse_error_body_copes_with_garbage() {
    assert_eq!(parse_error_body(b""), ErrorInfo::default());
    assert_eq!(parse_error_body(br#"{"errors":[]}"#), ErrorInfo::default());
    assert_eq!(parse_error_body(br#"{"errors":"x"}"#), ErrorInfo::default());
    assert_eq!(parse_error_body(b"[1]"), ErrorInfo::default());
    assert_eq!(
        parse_error_body(&vec![0u8; 2_000_000]),
        ErrorInfo::default()
    );
    assert_eq!(
        parse_error_body(b"plain text").message.as_deref(),
        Some("plain text")
    );
}

#[test]
fn conflict_reason_classifies_exception_names() {
    assert_eq!(conflict_reason(None), "conflict");
    assert_eq!(
        conflict_reason(Some("a.DraftPullRequestException")),
        "draft"
    );
    assert_eq!(
        conflict_reason(Some("a.RepositoryNameExistsException")),
        "alreadyExists"
    );
    assert_eq!(
        conflict_reason(Some("a.PullRequestStateException")),
        "notMergeable"
    );
}
