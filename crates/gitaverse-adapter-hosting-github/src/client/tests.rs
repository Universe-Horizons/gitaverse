//! Port of `client.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use std::future::Future;
use std::pin::Pin;

use futures_lite::future::{block_on, poll_once};
use gitaverse_kernel::{CancellationToken, Priority};
use gitaverse_testing::{FakeClock, RecordingLogger};
use serde_json::json;

use gitaverse_kernel::DetailValue;

use super::*;
use crate::config::resolve_endpoints;

#[path = "../../tests/support/scripted.rs"]
mod scripted;

use scripted::{FnToken, ScriptedHttp, Step, body_text, header, json, moved};

const TOKEN: &str = "ghp_FAKEclienttoken0000000000000000001";

struct Made {
    http: Arc<ScriptedHttp>,
    clock: FakeClock,
    client: GithubClient,
}

#[derive(Default)]
struct Opts<'a> {
    /// `None`: the default token; `Some(None)`: anonymous.
    #[expect(
        clippy::option_option,
        reason = "TS distinguishes an absent token (the default) from `null` (anonymous)"
    )]
    token: Option<Option<&'a str>>,
    fallback: Option<Step>,
    base: Option<&'a str>,
    host: Option<&'a str>,
}

fn make_with(steps: Vec<Step>, o: Opts<'_>) -> Made {
    let http = Arc::new(ScriptedHttp::with_fallback(steps, o.fallback));
    let clock = FakeClock::new();
    let token = o.token.unwrap_or(Some(TOKEN));
    let client = GithubClient::new(
        Arc::clone(&http) as Arc<dyn HttpClientPort>,
        Arc::new(clock.clone()),
        resolve_endpoints(o.host.unwrap_or("github.com"), o.base),
        Arc::new(FnToken::fixed(token)),
        RetryPolicy::default(),
    );
    Made {
        http,
        clock,
        client,
    }
}

fn make(steps: Vec<Step>) -> Made {
    make_with(steps, Opts::default())
}

fn get(path: &str) -> ApiRequest {
    ApiRequest::get(path, "testing")
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn code<T>(r: &Result<T>) -> Option<ErrorCode> {
    r.as_ref().err().map(AppError::code)
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

fn poll<T>(f: &mut Pending<'_, T>) -> Option<T> {
    block_on(poll_once(f))
}

/// Runs `f` to completion, firing the fake clock's timers while it waits.
fn drive<T>(mut f: Pending<'_, T>, clock: &FakeClock) -> T {
    loop {
        if let Some(v) = poll(&mut f) {
            return v;
        }
        assert!(
            clock.run_next(),
            "the call is stalled without a pending timer"
        );
    }
}

fn post(path: &str, body: Value) -> ApiRequest {
    ApiRequest::new(HttpMethod::Post, path, "t").json(body)
}

// ---- request construction --------------------------------------------------------------------

#[test]
fn sends_versioned_json_headers_and_the_token_as_a_secret_bearer_header() {
    let m = make(vec![json(200, &json!({}), &[])]);
    assert!(block_on(m.client.call(&get("/user"), &none())).is_ok());
    let req = &m.http.requests()[0];
    assert_eq!(req.url, "https://api.github.com/user");
    assert_eq!(
        header(req, "accept").as_deref(),
        Some("application/vnd.github+json")
    );
    assert_eq!(
        header(req, "x-github-api-version").as_deref(),
        Some("2022-11-28")
    );
    assert!(header(req, "user-agent").unwrap().contains("gitaverse"));
    assert!(matches!(
        req.headers.get("authorization"),
        Some(HeaderValue::Secret(s)) if s.expose() == format!("Bearer {TOKEN}")
    ));
    assert_eq!(req.body, None);
    assert!(!req.follow_redirects);
    assert!(req.max_response_bytes.unwrap() > 1_000_000);
}

#[test]
fn post_sends_a_json_body_with_a_content_type_get_never_sends_one() {
    let m = make(vec![json(201, &json!({}), &[]), json(200, &json!({}), &[])]);
    block_on(
        m.client
            .call(&post("/x", json!({ "a": "é\u{1F680}" })), &none()),
    )
    .unwrap();
    let get_with_body = ApiRequest::get("/x", "t").json(json!({ "ignored": true }));
    block_on(m.client.call(&get_with_body, &none())).unwrap();
    let requests = m.http.requests();
    assert_eq!(
        body_text(&requests[0]).as_deref(),
        Some("{\"a\":\"é\u{1F680}\"}")
    );
    assert!(
        header(&requests[0], "content-type")
            .unwrap()
            .contains("application/json")
    );
    assert_eq!(requests[1].body, None);
}

#[test]
fn encodes_query_parameters_and_skips_undefined_ones() {
    let m = make(vec![json(200, &json!([]), &[])]);
    // TS also passes `skip: undefined`, which a Rust query list simply leaves out.
    let req = get("/s").query(vec![
        ("q", "a b&c=d".to_owned()),
        ("n", 3.to_string()),
        ("f", false.to_string()),
    ]);
    block_on(m.client.call(&req, &none())).unwrap();
    assert_eq!(
        m.http.requests()[0].url,
        "https://api.github.com/s?q=a+b%26c%3Dd&n=3&f=false"
    );
}

#[test]
fn anonymous_requests_carry_no_authorization_header() {
    let m = make_with(
        vec![json(200, &json!({}), &[])],
        Opts {
            token: Some(None),
            ..Opts::default()
        },
    );
    block_on(m.client.call(&get("/x"), &none())).unwrap();
    assert!(!m.http.requests()[0].headers.contains_key("authorization"));
}

#[test]
fn require_auth_without_a_token_fails_before_the_network() {
    let m = make_with(
        Vec::new(),
        Opts {
            token: Some(None),
            ..Opts::default()
        },
    );
    let r = block_on(m.client.call(&get("/user").auth(), &none()));
    assert_eq!(code(&r), Some(ErrorCode::AuthFailed));
    assert!(m.http.requests().is_empty());
}

#[test]
fn refuses_malformed_token_without_echoing_it() {
    let long = "x".repeat(5000);
    for token in [
        "abc\ndef",
        "abc def",
        "a\u{0}b",
        "a\u{2028}b",
        "gh\u{e9}token",
        "",
        long.as_str(),
    ] {
        let m = make_with(
            Vec::new(),
            Opts {
                token: Some(Some(token)),
                ..Opts::default()
            },
        );
        let r = block_on(m.client.call(&get("/x"), &none()));
        assert_eq!(code(&r), Some(ErrorCode::AuthFailed), "{token:?}");
        assert!(m.http.requests().is_empty());
        if !token.is_empty() && token.len() < 100 {
            let text = serde_json::to_string(&r.unwrap_err()).unwrap();
            assert!(!text.contains(token), "{token:?}");
        }
    }
}

#[test]
fn propagates_a_token_source_failure() {
    let http = Arc::new(ScriptedHttp::new(Vec::new()));
    let client = GithubClient::new(
        Arc::clone(&http) as Arc<dyn HttpClientPort>,
        Arc::new(FakeClock::new()),
        resolve_endpoints("github.com", None),
        Arc::new(FnToken::new(|| {
            Err(AppError::new(
                ErrorCode::AuthFailed,
                Message::new("k", "gone"),
            ))
        })),
        RetryPolicy::default(),
    );
    assert_eq!(
        code(&block_on(client.call(&get("/x"), &none()))),
        Some(ErrorCode::AuthFailed)
    );
    assert!(http.requests().is_empty());
}

#[test]
fn calls_the_token_source_per_request_so_refreshed_tokens_are_used() {
    let http = Arc::new(ScriptedHttp::with_fallback(
        Vec::new(),
        Some(json(200, &json!({}), &[])),
    ));
    let n = std::sync::atomic::AtomicUsize::new(0);
    let client = GithubClient::new(
        Arc::clone(&http) as Arc<dyn HttpClientPort>,
        Arc::new(FakeClock::new()),
        resolve_endpoints("github.com", None),
        Arc::new(FnToken::new(move || {
            let i = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(Secret::new(format!(
                "ghp_FAKErefresh{i}aaaaaaaaaaaaaaaa"
            ))))
        })),
        RetryPolicy::default(),
    );
    block_on(client.call(&get("/x"), &none())).unwrap();
    block_on(client.call(&get("/x"), &none())).unwrap();
    let requests = http.requests();
    assert_ne!(
        header(&requests[0], "authorization"),
        header(&requests[1], "authorization")
    );
}

#[test]
fn an_invalid_configuration_fails_every_call_as_invalid_argument_without_network() {
    let m = make_with(
        Vec::new(),
        Opts {
            base: Some("ftp://nope"),
            ..Opts::default()
        },
    );
    assert_eq!(
        code(&block_on(m.client.call(&get("/x"), &none()))),
        Some(ErrorCode::InvalidArgument)
    );
    assert!(m.client.graphql_url().is_err());
    assert!(m.http.requests().is_empty());
}

#[test]
fn refuses_a_url_outside_the_api_origin_and_malformed_paths() {
    let m = make(Vec::new());
    let at = |url: &str| ApiRequest {
        url: Some(url.to_owned()),
        path: None,
        ..ApiRequest::new(HttpMethod::Post, "", "t")
    };
    for req in [
        at("https://evil.example/graphql"),
        at("https://api.github.com.evil.example/x"),
        ApiRequest::get("no-slash", "t"),
        ApiRequest {
            path: None,
            ..ApiRequest::get("", "t")
        },
    ] {
        assert_eq!(
            code(&block_on(m.client.call(&req, &none()))),
            Some(ErrorCode::InvalidArgument)
        );
    }
    assert!(m.http.requests().is_empty());
}

#[test]
fn a_pre_aborted_signal_is_cancelled_and_a_timeout_signal_timeout_without_network() {
    let m = make(Vec::new());
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        code(&block_on(
            m.client
                .call(&get("/x"), &CallOptions::with_cancel(cancelled))
        )),
        Some(ErrorCode::Cancelled)
    );
    let timed_out = CancellationToken::new();
    timed_out.cancel_with(AppError::timeout(Duration::from_millis(5)));
    assert_eq!(
        code(&block_on(
            m.client
                .call(&get("/x"), &CallOptions::with_cancel(timed_out))
        )),
        Some(ErrorCode::Timeout)
    );
    assert!(m.http.requests().is_empty());
}

#[test]
fn forwards_signal_priority_and_correlation_id_to_the_http_port() {
    let m = make(vec![json(200, &json!({}), &[])]);
    let token = CancellationToken::new();
    let opts = CallOptions {
        cancel: token.clone(),
        priority: Some(Priority::Visible),
        timeout: None,
        correlation_id: Some("c1".to_owned()),
    };
    block_on(m.client.call(&get("/x"), &opts)).unwrap();
    let seen = &m.http.options()[0];
    assert!(seen.cancel.same_as(&token));
    assert_eq!(seen.priority, Some(Priority::Visible));
    assert_eq!(seen.correlation_id.as_deref(), Some("c1"));
}

// ---- responses -------------------------------------------------------------------------------

#[test]
fn status_2xx_is_ok_with_headers_and_page_number_json_parses() {
    let m = make(vec![json(
        200,
        &json!([1, 2]),
        &[(
            "link",
            "<https://api.github.com/x?page=3>; rel=\"next\", <https://api.github.com/x?page=9>; rel=\"last\"",
        )],
    )]);
    let r = block_on(m.client.call(&get("/x"), &none())).unwrap();
    assert_eq!(r.next_page, Some(3));
    assert_eq!(GithubClient::json(&r, "t").unwrap(), json!([1, 2]));
}

#[test]
fn malformed_json_is_a_parse_error() {
    let m = make(vec![Step::status(200).body("<html>")]);
    let r = block_on(m.client.call(&get("/x"), &none())).unwrap();
    assert_eq!(
        code(&GithubClient::json(&r, "t")),
        Some(ErrorCode::ParseError)
    );
}

#[test]
fn non_2xx_maps_through_the_default_mapper_map_error_takes_precedence_and_may_fall_through() {
    let a = make(vec![json(404, &json!({ "message": "Not Found" }), &[])]);
    assert_eq!(
        code(&block_on(a.client.call(&get("/x"), &none()))),
        Some(ErrorCode::NotFound)
    );
    let b = make(vec![json(404, &json!({}), &[])]);
    let custom = get("/x").map_error(|_, _| {
        Some(AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new("k", "f"),
        ))
    });
    assert_eq!(
        code(&block_on(b.client.call(&custom, &none()))),
        Some(ErrorCode::PreconditionFailed)
    );
    let c = make(vec![json(404, &json!({}), &[])]);
    let fall_through = get("/x").map_error(|_, _| None);
    assert_eq!(
        code(&block_on(c.client.call(&fall_through, &none()))),
        Some(ErrorCode::NotFound)
    );
}

#[test]
fn error_messages_and_logs_never_contain_the_token_even_when_the_server_reflects_it() {
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    let m = make(vec![json(
        401,
        &json!({ "message": format!("Bad credentials: {TOKEN}") }),
        &[],
    )]);
    let r = block_on(m.client.call(&get("/x"), &none()));
    assert!(
        !serde_json::to_string(&r.unwrap_err())
            .unwrap()
            .contains(TOKEN)
    );
    assert!(!format!("{:?}", logger.records()).contains(TOKEN));
}

// ---- retry with backoff ----------------------------------------------------------------------

#[test]
fn retries_a_get_on_502_after_250_ms_then_500_ms_and_succeeds() {
    let m = make(vec![
        json(502, &json!({}), &[]),
        json(503, &json!({}), &[]),
        json(200, &json!({ "ok": 1 }), &[]),
    ]);
    let req = get("/x");
    let opts = none();
    let mut p: Pending<'_, _> = Box::pin(m.client.call(&req, &opts));
    assert!(poll(&mut p).is_none());
    assert_eq!(m.http.requests().len(), 1);
    m.clock.advance_ms(249);
    assert!(poll(&mut p).is_none());
    assert_eq!(m.http.requests().len(), 1);
    m.clock.advance_ms(1);
    assert!(poll(&mut p).is_none());
    assert_eq!(m.http.requests().len(), 2);
    m.clock.advance_ms(499);
    assert!(poll(&mut p).is_none());
    assert_eq!(m.http.requests().len(), 2);
    m.clock.advance_ms(1);
    assert!(poll(&mut p).unwrap().is_ok());
    assert_eq!(m.http.requests().len(), 3);
}

#[test]
fn gives_up_after_max_attempts_and_returns_the_last_server_error() {
    let m = make_with(
        Vec::new(),
        Opts {
            fallback: Some(json(503, &json!({}), &[])),
            ..Opts::default()
        },
    );
    let (req, opts) = (get("/x"), none());
    let r = drive(Box::pin(m.client.call(&req, &opts)), &m.clock);
    assert_eq!(code(&r), Some(ErrorCode::Io));
    assert!(r.unwrap_err().is_retryable());
    assert_eq!(m.http.requests().len(), 3);
}

#[test]
fn retries_network_failures_of_idempotent_requests() {
    let m = make(vec![
        Step::Fail(scripted::Failure::Io),
        json(200, &json!({}), &[]),
    ]);
    let (req, opts) = (get("/x"), none());
    assert!(drive(Box::pin(m.client.call(&req, &opts)), &m.clock).is_ok());
    assert_eq!(m.http.requests().len(), 2);
}

#[test]
fn never_retries_non_idempotent_requests_on_5xx_or_network_errors() {
    let a = make(vec![json(502, &json!({}), &[])]);
    assert_eq!(
        code(&block_on(a.client.call(&post("/x", json!({})), &none()))),
        Some(ErrorCode::Io)
    );
    assert_eq!(a.http.requests().len(), 1);
    let b = make(vec![Step::Fail(scripted::Failure::Io)]);
    let put = ApiRequest::new(HttpMethod::Put, "/x", "t");
    assert_eq!(
        code(&block_on(b.client.call(&put, &none()))),
        Some(ErrorCode::Io)
    );
    assert_eq!(b.http.requests().len(), 1);
}

#[test]
fn an_idempotent_post_graphql_is_retried_when_flagged() {
    let m = make(vec![json(502, &json!({}), &[]), json(200, &json!({}), &[])]);
    let req = ApiRequest {
        idempotent: Some(true),
        ..post("/x", json!({}))
    };
    let opts = none();
    assert!(drive(Box::pin(m.client.call(&req, &opts)), &m.clock).is_ok());
    assert_eq!(m.http.requests().len(), 2);
}

#[test]
fn does_not_retry_4xx_timeouts_or_cancellations() {
    for step in [
        json(400, &json!({}), &[]),
        json(404, &json!({}), &[]),
        Step::Fail(scripted::Failure::Timeout),
        Step::Fail(scripted::Failure::Cancelled),
    ] {
        let m = make(vec![step]);
        assert!(block_on(m.client.call(&get("/x"), &none())).is_err());
        assert_eq!(m.http.requests().len(), 1);
    }
}

#[test]
fn waits_out_a_short_rate_limit_retry_after_1_s_for_get() {
    let m = make(vec![
        json(429, &json!({}), &[("retry-after", "1")]),
        json(200, &json!({}), &[]),
    ]);
    let (req, opts) = (get("/x"), none());
    let mut p: Pending<'_, _> = Box::pin(m.client.call(&req, &opts));
    assert!(poll(&mut p).is_none());
    m.clock.advance_ms(999);
    assert!(poll(&mut p).is_none());
    assert_eq!(m.http.requests().len(), 1);
    m.clock.advance_ms(1);
    assert!(poll(&mut p).unwrap().is_ok());
}

#[test]
fn reports_a_long_rate_limit_immediately_with_retry_after_ms_and_no_sleeping() {
    let m = make(vec![json(
        403,
        &json!({ "message": "API rate limit exceeded" }),
        &[("x-ratelimit-remaining", "0"), ("retry-after", "30")],
    )]);
    let e = block_on(m.client.call(&get("/x"), &none())).unwrap_err();
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("rateLimited")
    );
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64),
        Some(30_000)
    );
    assert_eq!(m.http.requests().len(), 1);
    assert_eq!(m.clock.pending_timers(), 0);
}

#[test]
fn a_rate_limited_write_is_reported_never_repeated() {
    let m = make(vec![json(429, &json!({}), &[("retry-after", "1")])]);
    let r = block_on(m.client.call(&post("/x", json!({})), &none()));
    assert_eq!(code(&r), Some(ErrorCode::Io));
    assert_eq!(m.http.requests().len(), 1);
}

#[test]
fn status_503_with_a_long_retry_after_is_not_waited_for() {
    let m = make(vec![json(503, &json!({}), &[("retry-after", "120")])]);
    assert_eq!(
        code(&block_on(m.client.call(&get("/x"), &none()))),
        Some(ErrorCode::Io)
    );
    assert_eq!(m.http.requests().len(), 1);
}

#[test]
fn status_503_with_a_short_retry_after_waits_that_long_instead_of_the_backoff() {
    let m = make(vec![
        json(503, &json!({}), &[("retry-after", "1")]),
        json(200, &json!({}), &[]),
    ]);
    let (req, opts) = (get("/x"), none());
    let mut p: Pending<'_, _> = Box::pin(m.client.call(&req, &opts));
    assert!(poll(&mut p).is_none());
    m.clock.advance_ms(500);
    assert!(poll(&mut p).is_none());
    assert_eq!(m.http.requests().len(), 1);
    m.clock.advance_ms(500);
    assert!(poll(&mut p).unwrap().is_ok());
}

#[test]
fn cancelling_during_a_backoff_wait_ends_the_call_with_cancelled_and_clears_the_timer() {
    let m = make_with(
        vec![json(502, &json!({}), &[])],
        Opts {
            fallback: Some(json(200, &json!({}), &[])),
            ..Opts::default()
        },
    );
    let token = CancellationToken::new();
    let (req, opts) = (get("/x"), CallOptions::with_cancel(token.clone()));
    let mut p: Pending<'_, _> = Box::pin(m.client.call(&req, &opts));
    assert!(poll(&mut p).is_none());
    m.clock.advance_ms(10);
    token.cancel();
    assert_eq!(code(&poll(&mut p).unwrap()), Some(ErrorCode::Cancelled));
    drop(p);
    assert_eq!(m.clock.pending_timers(), 0);
    assert_eq!(m.http.requests().len(), 1);
}

#[test]
fn a_deadline_shorter_than_the_next_backoff_gives_timeout_instead_of_sleeping() {
    let m = make(vec![json(502, &json!({}), &[])]);
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(100)),
        ..none()
    };
    let r = block_on(m.client.call(&get("/x"), &opts));
    assert_eq!(code(&r), Some(ErrorCode::Timeout));
    assert_eq!(m.http.requests().len(), 1);
    assert_eq!(m.clock.pending_timers(), 0);
}

#[test]
fn passes_the_remaining_time_to_later_attempts() {
    let m = make(vec![json(502, &json!({}), &[]), json(200, &json!({}), &[])]);
    let req = get("/x");
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(1000)),
        ..none()
    };
    let mut p: Pending<'_, _> = Box::pin(m.client.call(&req, &opts));
    assert!(poll(&mut p).is_none());
    m.clock.advance_ms(250);
    assert!(poll(&mut p).unwrap().is_ok());
    let options = m.http.options();
    assert_eq!(options[0].timeout, Some(Duration::from_millis(1000)));
    assert_eq!(options[1].timeout, Some(Duration::from_millis(750)));
}

#[test]
fn a_spent_deadline_between_attempts_is_a_timeout() {
    let m = make(vec![
        Step::Fail(scripted::Failure::Io),
        Step::Fail(scripted::Failure::Io),
    ]);
    let req = get("/x");
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(400)),
        ..none()
    };
    let mut p: Pending<'_, _> = Box::pin(m.client.call(&req, &opts));
    assert!(poll(&mut p).is_none());
    m.clock.advance_ms(250);
    assert_eq!(code(&poll(&mut p).unwrap()), Some(ErrorCode::Timeout));
    assert_eq!(m.http.requests().len(), 2);
}

// ---- redirects -------------------------------------------------------------------------------

#[test]
fn follows_a_same_origin_301_for_get_renamed_repository() {
    let m = make(vec![
        moved(301, "https://api.github.com/repositories/42/pulls"),
        json(200, &json!([]), &[]),
    ]);
    assert!(block_on(m.client.call(&get("/repos/a/b/pulls"), &none())).is_ok());
    let requests = m.http.requests();
    assert_eq!(
        requests[1].url,
        "https://api.github.com/repositories/42/pulls"
    );
    assert_eq!(
        header(&requests[1], "authorization"),
        Some(format!("Bearer {TOKEN}"))
    );
}

#[test]
fn follows_relative_locations_and_keeps_the_method_and_body_on_307_308() {
    let m = make(vec![
        moved(307, "/repositories/42/issues"),
        json(201, &json!({}), &[]),
    ]);
    block_on(
        m.client
            .call(&post("/repos/a/b/issues", json!({ "t": 1 })), &none()),
    )
    .unwrap();
    let requests = m.http.requests();
    assert_eq!(
        requests[1].url,
        "https://api.github.com/repositories/42/issues"
    );
    assert_eq!(requests[1].method, HttpMethod::Post);
    assert_eq!(body_text(&requests[1]).as_deref(), Some("{\"t\":1}"));
}

#[test]
fn refuses_a_redirect_to_another_origin_and_never_sends_the_token_there() {
    let m = make_with(
        vec![moved(302, "https://evil.example/steal")],
        Opts {
            fallback: Some(json(200, &json!({}), &[])),
            ..Opts::default()
        },
    );
    let r = block_on(m.client.call(&get("/x"), &none()));
    assert_eq!(code(&r), Some(ErrorCode::Io));
    assert_eq!(m.http.requests().len(), 1);
}

#[test]
fn refuses_a_downgrade_to_http_and_a_lookalike_host() {
    for to in [
        "http://api.github.com/x",
        "https://api.github.com.evil.example/x",
        "https://api.github.com:444/x",
    ] {
        let m = make(vec![moved(301, to)]);
        assert_eq!(
            code(&block_on(m.client.call(&get("/x"), &none()))),
            Some(ErrorCode::Io),
            "{to}"
        );
        assert_eq!(m.http.requests().len(), 1);
    }
}

#[test]
fn refuses_redirects_without_a_location_loops_and_method_changing_redirects_of_writes() {
    let no_location = make(vec![Step::status(302)]);
    assert_eq!(
        code(&block_on(no_location.client.call(&get("/x"), &none()))),
        Some(ErrorCode::Io)
    );
    let looping = make_with(
        Vec::new(),
        Opts {
            fallback: Some(moved(301, "/again")),
            ..Opts::default()
        },
    );
    assert_eq!(
        code(&block_on(looping.client.call(&get("/x"), &none()))),
        Some(ErrorCode::Io)
    );
    assert!(looping.http.requests().len() <= 5);
    let write = make(vec![moved(301, "/other")]);
    assert_eq!(
        code(&block_on(
            write.client.call(&post("/x", json!({})), &none())
        )),
        Some(ErrorCode::Io)
    );
    assert_eq!(write.http.requests().len(), 1);
    let malformed = make(vec![moved(301, "http://[bad")]);
    assert_eq!(
        code(&block_on(malformed.client.call(&get("/x"), &none()))),
        Some(ErrorCode::Io)
    );
}

#[test]
fn a_redirect_does_not_consume_a_retry_attempt() {
    let m = make(vec![
        json(502, &json!({}), &[]),
        moved(301, "/r"),
        json(502, &json!({}), &[]),
        json(200, &json!({}), &[]),
    ]);
    let (req, opts) = (get("/x"), none());
    assert!(drive(Box::pin(m.client.call(&req, &opts)), &m.clock).is_ok());
    assert_eq!(m.http.requests().len(), 4);
}

// ---- GHES base URLs --------------------------------------------------------------------------

#[test]
fn uses_the_instance_rest_base_and_its_own_origin_for_redirects() {
    let m = make_with(
        vec![moved(301, "/api/v3/user2"), json(200, &json!({}), &[])],
        Opts {
            host: Some("ghe.example.com"),
            ..Opts::default()
        },
    );
    assert!(block_on(m.client.call(&get("/user"), &none())).is_ok());
    let requests = m.http.requests();
    assert_eq!(requests[0].url, "https://ghe.example.com/api/v3/user");
    assert_eq!(requests[1].url, "https://ghe.example.com/api/v3/user2");
}

// ---- nextPageOf ------------------------------------------------------------------------------

#[test]
fn next_page_of_link_gives_page() {
    for (link, expected) in [
        (None, None),
        (Some(""), None),
        (
            Some("<https://api.github.com/x?page=2>; rel=\"next\""),
            Some(2),
        ),
        (Some("<https://api.github.com/x?page=2>; rel=next"), Some(2)),
        (
            Some(
                "<https://api.github.com/x?per_page=5&page=11>; rel=\"next\", <https://api.github.com/x?page=20>; rel=\"last\"",
            ),
            Some(11),
        ),
        (
            Some(
                "<https://api.github.com/x?page=1>; rel=\"prev\", <https://api.github.com/x?page=9>; rel=\"last\"",
            ),
            None,
        ),
        (
            Some(
                "<https://api.github.com/x?page=1>; rel=\"first\", <https://api.github.com/x?page=3>; rel=\"next\"",
            ),
            Some(3),
        ),
        (Some("<https://api.github.com/x>; rel=\"next\""), None),
        (
            Some("<https://api.github.com/x?page=0>; rel=\"next\""),
            None,
        ),
        (
            Some("<https://api.github.com/x?page=abc>; rel=\"next\""),
            None,
        ),
        (
            Some("<https://api.github.com/x?page=99999999>; rel=\"next\""),
            None,
        ),
        (Some("<not a url>; rel=\"next\""), None),
        (Some("garbage"), None),
        (
            Some("<https://api.github.com/x?page=2>; rel=\"nextish\""),
            None,
        ),
    ] {
        assert_eq!(next_page_of(link), expected, "{link:?}");
    }
}

#[test]
fn ignores_the_url_host_cursors_are_page_numbers_only() {
    assert_eq!(
        next_page_of(Some("<https://evil.example/?page=4>; rel=\"next\"")),
        Some(4)
    );
}

#[test]
fn next_page_of_reads_space_separated_relations_and_case() {
    // Rust-only: RFC 8288 relation lists and the case-insensitive `rel=` of the TS regex.
    assert_eq!(
        next_page_of(Some("<https://api.github.com/x?page=5>; REL=\"last next\"")),
        Some(5)
    );
}
