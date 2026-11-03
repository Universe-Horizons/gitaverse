//! The request loop over `FakeHttpClient` and `FakeClock`: headers, no redirects, the retry
//! policy (including what is never retried), cancellation and the key's absence from logs.

#![allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests; `r`, `k` \
              and `o` are the rig, the key and the call options of every test"
)]

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::future::{block_on, poll_once};
use gitaverse_kernel::CancellationToken;
use gitaverse_ports::{Effort, ModelStopReason, TextBlock};
use gitaverse_testing::{
    FakeClock, FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer,
    capture_raw_logs,
};
use serde_json::json;

use super::*;
use crate::errors::MAYBE_CHARGED;

const KEY: &str = "sk-ant-client-test-sentinel-not-real";

struct Rig {
    http: Arc<FakeHttpClient>,
    clock: FakeClock,
    client: ClaudeClient,
}

fn rig() -> Rig {
    let http = Arc::new(FakeHttpClient::new());
    let clock = FakeClock::new();
    let client = ClaudeClient::new(
        Arc::clone(&http) as Arc<dyn HttpClientPort>,
        Arc::new(clock.clone()),
        ClaudeOptions::default(),
    )
    .unwrap();
    Rig {
        http,
        clock,
        client,
    }
}

fn key() -> Secret {
    Secret::new(KEY)
}

fn req(fallback: bool) -> ModelRequest {
    ModelRequest {
        model: "claude-opus-5-5".into(),
        effort: Effort::Medium,
        max_tokens: 16_000,
        system: vec![TextBlock::new("rules")],
        user: vec![TextBlock::new("data")],
        output_schema: None,
        fallback,
        max_budget_micro_usd: None,
    }
}

fn ok_body() -> FakeHttpResponse {
    FakeHttpResponse::status(200).body(
        json!({"id": "msg_1", "type": "message", "model": "claude-opus-5-5",
               "content": [{"type": "text", "text": "{}"}], "stop_reason": "end_turn",
               "usage": {"input_tokens": 1, "output_tokens": 2}})
        .to_string(),
    )
}

fn any() -> HttpMatcher {
    HttpMatcher::regex(".")
}

/// Answers `first` for the first `n` requests, then `then`.
fn counted(
    calls: &Arc<AtomicUsize>,
    n: usize,
    first: HttpOutcome,
    then: HttpOutcome,
) -> HttpRouteAnswer {
    let calls = Arc::clone(calls);
    HttpRouteAnswer::from_fn(move |_| {
        if calls.fetch_add(1, Ordering::SeqCst) < n {
            first.clone()
        } else {
            then.clone()
        }
    })
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

fn step<T>(fut: &mut Pending<'_, T>) -> Option<T> {
    block_on(poll_once(fut))
}

/// Polls `fut` to its end, firing the clock's timers whenever it waits.
fn drive<T>(mut fut: Pending<'_, T>, clock: &FakeClock) -> T {
    loop {
        if let Some(v) = step(&mut fut) {
            return v;
        }
        assert!(clock.run_next(), "the future waits but no timer is pending");
    }
}

fn send(r: &Rig, fallback: bool) -> Result<ModelResponse> {
    let request = req(fallback);
    let k = key();
    let o = CallOptions::default();
    drive(Box::pin(r.client.messages(&request, &k, &o)), &r.clock)
}

fn header(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers.get(name).map(|v| match v {
        HeaderValue::Plain(s) => s.clone(),
        HeaderValue::Secret(s) => s.expose().to_owned(),
    })
}

#[test]
fn sends_exact_headers_to_the_messages_endpoint_without_following_redirects() {
    let r = rig();
    r.http.route(any(), ok_body());
    let answer = send(&r, false).unwrap();
    assert_eq!(answer.text, "{}");
    let seen = r.http.requests();
    assert_eq!(seen.len(), 1);
    let q = &seen[0];
    assert_eq!(q.method, HttpMethod::Post);
    assert_eq!(q.url, "https://api.anthropic.com/v1/messages");
    assert!(!q.follow_redirects);
    assert_eq!(q.max_response_bytes, Some(MAX_RESPONSE_BYTES));
    assert!(matches!(
        q.headers.get("x-api-key"),
        Some(HeaderValue::Secret(_))
    ));
    assert_eq!(header(q, "x-api-key").as_deref(), Some(KEY));
    assert_eq!(
        header(q, "anthropic-version").as_deref(),
        Some("2026-10-21")
    );
    assert_eq!(
        header(q, "content-type").as_deref(),
        Some("application/json")
    );
    assert_eq!(header(q, "anthropic-beta"), None);
    assert_eq!(
        q.headers.keys().map(String::as_str).collect::<Vec<_>>(),
        ["anthropic-version", "content-type", "x-api-key"]
    );
    assert!(!format!("{q:?}").contains(KEY));
    assert!(r.http.unmatched().is_empty());
}

#[test]
fn adds_the_fallback_beta_header_only_with_fallback() {
    let r = rig();
    r.http.route(any(), ok_body());
    send(&r, true).unwrap();
    let q = &r.http.requests()[0];
    assert_eq!(
        header(q, "anthropic-beta").as_deref(),
        Some("server-side-fallback-2026-07-01")
    );
    let body: Value = serde_json::from_slice(q.body.as_ref().unwrap().as_bytes()).unwrap();
    assert_eq!(body["fallbacks"], "default");
}

#[test]
fn count_tokens_posts_to_its_endpoint_without_the_beta_header() {
    let r = rig();
    r.http.route(
        any(),
        FakeHttpResponse::status(200).body(r#"{"input_tokens": 4242}"#),
    );
    let request = req(true);
    let k = key();
    let o = CallOptions::default();
    let n = drive(Box::pin(r.client.count_tokens(&request, &k, &o)), &r.clock).unwrap();
    assert_eq!(n, 4242);
    let q = &r.http.requests()[0];
    assert_eq!(q.url, "https://api.anthropic.com/v1/messages/count_tokens");
    assert_eq!(header(q, "anthropic-beta"), None);
    let body: Value = serde_json::from_slice(q.body.as_ref().unwrap().as_bytes()).unwrap();
    assert!(body.get("max_tokens").is_none() && body.get("fallbacks").is_none());
}

#[test]
fn never_logs_the_key_or_the_body() {
    let r = rig();
    r.http.route(any(), ok_body());
    let (_, logs) = capture_raw_logs(|| send(&r, true).unwrap());
    let all = format!("{logs:?}");
    assert!(!all.contains(KEY));
    assert!(!all.contains("rules"));
    assert!(logs.iter().any(|l| l.fields.contains_key("status")));
}

#[test]
fn refusals_and_cut_offs_come_back_as_responses_with_usage() {
    let r = rig();
    r.http.route(
        any(),
        FakeHttpResponse::status(200).body(
            json!({"type": "message", "model": "claude-opus-5-5", "content": [],
                   "stop_reason": "refusal", "stop_details": {"category": "bio"},
                   "usage": {"input_tokens": 9, "output_tokens": 0}})
            .to_string(),
        ),
    );
    let answer = send(&r, false).unwrap();
    assert_eq!(
        answer.stop,
        ModelStopReason::Refusal {
            category: Some("bio".into())
        }
    );
    assert_eq!(answer.usage.input, 9);
}

#[test]
fn honours_retry_after_seconds_on_429() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    r.http.route(
        any(),
        counted(
            &calls,
            1,
            FakeHttpResponse::status(429)
                .header("retry-after", "7")
                .into(),
            ok_body().into(),
        ),
    );
    let request = req(false);
    let k = key();
    let o = CallOptions::default();
    let mut fut: Pending<'_, _> = Box::pin(r.client.messages(&request, &k, &o));
    assert!(step(&mut fut).is_none());
    r.clock.advance_ms(6_999);
    assert!(step(&mut fut).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    r.clock.advance_ms(1);
    assert!(step(&mut fut).expect("finished").is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn caps_a_long_retry_after_at_sixty_seconds() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    r.http.route(
        any(),
        counted(
            &calls,
            1,
            FakeHttpResponse::status(429)
                .header("retry-after", "3600")
                .into(),
            ok_body().into(),
        ),
    );
    let request = req(false);
    let k = key();
    let o = CallOptions::default();
    let mut fut: Pending<'_, _> = Box::pin(r.client.messages(&request, &k, &o));
    assert!(step(&mut fut).is_none());
    assert_eq!(
        r.clock.next_timer_at(),
        Some(r.clock.elapsed() + MAX_RETRY_AFTER)
    );
}

#[test]
fn retries_500_and_529_with_backoff_then_succeeds() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    let seq = Arc::clone(&calls);
    r.http.route(
        any(),
        HttpRouteAnswer::from_fn(move |_| match seq.fetch_add(1, Ordering::SeqCst) {
            0 => FakeHttpResponse::status(500).into(),
            1 => FakeHttpResponse::status(529).body("overloaded").into(),
            _ => ok_body().into(),
        }),
    );
    let request = req(false);
    let k = key();
    let o = CallOptions::default();
    let mut fut: Pending<'_, _> = Box::pin(r.client.messages(&request, &k, &o));
    assert!(step(&mut fut).is_none());
    r.clock.advance_ms(1_000);
    assert!(step(&mut fut).is_none());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    r.clock.advance_ms(1_999);
    assert!(step(&mut fut).is_none());
    r.clock.advance_ms(1);
    assert!(step(&mut fut).expect("finished").is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn gives_up_after_the_last_attempt_with_the_last_status() {
    let r = rig();
    r.http.route(any(), FakeHttpResponse::status(503));
    let e = send(&r, false).unwrap_err();
    assert_eq!(r.http.requests().len(), 4);
    assert_eq!(
        e.details()
            .get("status")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(503)
    );
}

#[test]
fn never_retries_client_errors() {
    for (status, code) in [
        (400, ErrorCode::InvalidArgument),
        (401, ErrorCode::AuthFailed),
        (403, ErrorCode::AuthFailed),
        (404, ErrorCode::NotFound),
        (413, ErrorCode::InvalidArgument),
    ] {
        let r = rig();
        r.http.route(
            any(),
            FakeHttpResponse::status(status)
                .body(r#"{"type":"error","error":{"type":"x","message":"explained"}}"#),
        );
        let e = send(&r, false).unwrap_err();
        assert_eq!(e.code(), code, "{status}");
        assert_eq!(r.http.requests().len(), 1, "{status}");
    }
}

#[test]
fn a_non_json_error_body_still_maps_by_status() {
    let r = rig();
    r.http.route(
        any(),
        FakeHttpResponse::status(400).body("<html>bad gateway</html>"),
    );
    assert_eq!(
        send(&r, false).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn a_timeout_is_sent_once_and_may_have_been_charged() {
    let r = rig();
    r.http
        .route(any(), HttpRouteAnswer::error(ErrorCode::Timeout));
    let e = send(&r, false).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert_eq!(r.http.requests().len(), 1);
    assert_eq!(
        e.details()
            .get(MAYBE_CHARGED)
            .and_then(gitaverse_kernel::DetailValue::as_bool),
        Some(true)
    );
}

#[test]
fn a_refused_connection_is_retried_but_a_dropped_one_is_not() {
    let r = rig();
    let calls = Arc::new(AtomicUsize::new(0));
    let refused = AppError::new(
        ErrorCode::Io,
        gitaverse_kernel::Message::new("x", "refused"),
    )
    .with_detail("errno", "ECONNREFUSED");
    r.http.route(
        any(),
        counted(
            &calls,
            1,
            HttpOutcome::Error(refused.into()),
            ok_body().into(),
        ),
    );
    assert!(send(&r, false).is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let r = rig();
    let reset = AppError::new(ErrorCode::Io, gitaverse_kernel::Message::new("x", "reset"))
        .with_detail("errno", "ECONNRESET");
    r.http.route(any(), HttpRouteAnswer::error(reset));
    let e = send(&r, false).unwrap_err();
    assert_eq!(r.http.requests().len(), 1);
    assert_eq!(
        e.details()
            .get(MAYBE_CHARGED)
            .and_then(gitaverse_kernel::DetailValue::as_bool),
        Some(true)
    );
}

#[test]
fn a_redirect_is_an_error_and_is_not_followed() {
    let r = rig();
    r.http.route(
        any(),
        FakeHttpResponse::status(307).header("location", "https://evil.example/v1/messages"),
    );
    let e = send(&r, false).unwrap_err();
    assert_eq!(e.message().key, "claude.http.redirect");
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn an_oversized_response_is_an_error() {
    let r = rig();
    let big = "x".repeat(usize::try_from(MAX_RESPONSE_BYTES).unwrap() + 1);
    r.http.route(any(), FakeHttpResponse::status(200).body(big));
    assert!(send(&r, false).is_err());
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn cancellation_interrupts_the_backoff() {
    let r = rig();
    r.http.route(any(), FakeHttpResponse::status(503));
    let token = CancellationToken::new();
    let request = req(false);
    let k = key();
    let o = CallOptions::with_cancel(token.clone());
    let mut fut: Pending<'_, _> = Box::pin(r.client.messages(&request, &k, &o));
    assert!(step(&mut fut).is_none());
    token.cancel();
    let e = step(&mut fut).expect("finished");
    assert_eq!(e.unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(r.http.requests().len(), 1);
}

#[test]
fn rejects_a_plain_http_base_url_unless_it_is_loopback() {
    let make = |url: &str| {
        ClaudeClient::new(
            Arc::new(FakeHttpClient::new()),
            Arc::new(FakeClock::new()),
            ClaudeOptions {
                base_url: url.to_owned(),
                ..ClaudeOptions::default()
            },
        )
    };
    for bad in [
        "http://api.anthropic.com",
        "http://10.0.0.1:8080",
        "http://user@127.0.0.1:9",
        "ftp://127.0.0.1",
        "https://api.anthropic.com/",
        "https://api.anthropic.com/proxy",
    ] {
        assert_eq!(
            make(bad).unwrap_err().code(),
            ErrorCode::InvalidArgument,
            "{bad}"
        );
    }
    for good in [
        "https://api.anthropic.com",
        "http://127.0.0.1:43210",
        "http://localhost:1",
        "http://[::1]:5",
    ] {
        assert!(make(good).is_ok(), "{good}");
    }
}
