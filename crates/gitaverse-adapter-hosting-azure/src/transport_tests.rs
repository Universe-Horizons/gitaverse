//! Port of `transport.test.ts`: authorization headers, request shape, error mapping, retry with
//! backoff and redirects.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_lite::future::{block_on, poll_once};
use gitaverse_hosting_common::web::base64;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, MessageParam, Result,
    Secret,
};
use gitaverse_ports::{ClockPort, HeaderValue, HttpBody, HttpMethod, TokenSource};
use gitaverse_testing::{
    FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer, RecordingLogger,
};
use proptest::prelude::*;
use serde_json::{Value, json};

use crate::errors::AzureFailure;
use crate::test_clock::{HangingClock, ImmediateClock};
use crate::transport::{
    AzureReply, AzureRequest, AzureTransport, RetryPolicy, authorization, is_jwt,
};

const URL: &str = "https://dev.azure.com/acme/_apis/thing";

fn retry() -> RetryPolicy {
    RetryPolicy {
        max_retries: 3,
        base_delay: Duration::from_millis(100),
        max_delay: Duration::from_millis(1000),
        max_retry_after: Duration::from_millis(5000),
    }
}

fn no_retries() -> RetryPolicy {
    RetryPolicy {
        max_retries: 0,
        ..retry()
    }
}

enum Tok {
    Fixed(Option<String>),
    Fails,
}

impl TokenSource for Tok {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        let out = match self {
            Self::Fixed(t) => Ok(t.as_deref().map(Secret::new)),
            Self::Fails => Err(AppError::new(
                ErrorCode::AuthFailed,
                Message::new("k", "token gone"),
            )),
        };
        Box::pin(std::future::ready(out))
    }
}

struct Setup {
    http: Arc<FakeHttpClient>,
    clock: Arc<ImmediateClock>,
    transport: AzureTransport,
}

fn setup_with(
    token: Tok,
    policy: RetryPolicy,
    clock: Arc<dyn ClockPort>,
) -> (Arc<FakeHttpClient>, AzureTransport) {
    let http = Arc::new(FakeHttpClient::new());
    let transport = AzureTransport {
        http: Arc::clone(&http) as Arc<dyn gitaverse_ports::HttpClientPort>,
        clock,
        token: Arc::new(token),
        retry: policy,
    };
    (http, transport)
}

fn setup_policy(policy: RetryPolicy) -> Setup {
    let clock = Arc::new(ImmediateClock::default());
    let (http, transport) = setup_with(
        Tok::Fixed(Some("fake-pat".into())),
        policy,
        Arc::clone(&clock) as Arc<dyn ClockPort>,
    );
    Setup {
        http,
        clock,
        transport,
    }
}

fn setup() -> Setup {
    setup_policy(retry())
}

fn json_res(status: u16, body: &Value) -> FakeHttpResponse {
    FakeHttpResponse::status(status).body(body.to_string())
}

fn any() -> HttpMatcher {
    HttpMatcher::predicate(|_| true)
}

fn req(method: HttpMethod) -> AzureRequest {
    AzureRequest::new(method, URL)
}

fn send(s: &Setup, r: &AzureRequest) -> Result<AzureReply> {
    block_on(s.transport.request(r, &CallOptions::default()))
}

fn code<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

fn detail_str<T>(r: &Result<T>, key: &str) -> Option<String> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get(key))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

fn detail_int<T>(r: &Result<T>, key: &str) -> Option<i64> {
    r.as_ref()
        .err()
        .and_then(|e| e.details().get(key))
        .and_then(gitaverse_kernel::DetailValue::as_i64)
}

fn message_param<T>(r: &Result<T>) -> String {
    match r.as_ref().err().and_then(|e| e.message().param("message")) {
        Some(MessageParam::Text(s)) => s.clone(),
        _ => String::new(),
    }
}

fn header(r: &gitaverse_ports::HttpRequest, name: &str) -> Option<String> {
    r.headers.get(name).map(|v| match v {
        HeaderValue::Plain(s) => s.clone(),
        HeaderValue::Secret(s) => s.expose().to_owned(),
    })
}

fn basic(token: &str) -> String {
    format!("Basic {}", base64(format!(":{token}").as_bytes()))
}

#[test]
fn sends_a_pat_as_basic_with_an_empty_user_name() {
    assert_eq!(authorization("abc").expose(), basic("abc"));
}

#[test]
fn sends_a_jwt_as_bearer() {
    let jwt = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln";
    assert!(is_jwt(jwt));
    assert_eq!(authorization(jwt).expose(), format!("Bearer {jwt}"));
}

#[test]
fn is_not_a_jwt() {
    for t in ["abc", "eyJabc", "eyJa.b", "a.b.c", "", "eyJ a.b.c"] {
        assert!(!is_jwt(t), "{t:?}");
    }
}

/// Standard base64 decoding (the test's `atob`).
fn unbase64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0_u32;
    let mut count = 0;
    let mut out = Vec::new();
    for b in text.bytes().filter(|b| *b != b'=') {
        let v = u32::try_from(ALPHABET.iter().position(|a| *a == b).unwrap()).unwrap();
        bits = (bits << 6) | v;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).unwrap());
        }
    }
    out
}

proptest! {
    #[test]
    fn encodes_non_ascii_tokens_as_utf8_decodes_back(t in ".+".prop_filter("not a JWT", |t| !is_jwt(t))) {
        let header = authorization(&t);
        let b64 = header.expose().strip_prefix("Basic ").unwrap();
        prop_assert_eq!(String::from_utf8(unbase64(b64)).unwrap(), format!(":{t}"));
    }
}

#[test]
fn adds_api_version_and_the_query_encoding_values_but_keeping_dollar_keys() {
    let s = setup();
    s.http.route(any(), json_res(200, &json!({})));
    // TS also passes `skip: undefined`, which is simply not added.
    let r = req(HttpMethod::Get)
        .query("$top", 5)
        .query("a b", "x&y")
        .query("flag", true);
    send(&s, &r).unwrap();
    assert_eq!(
        s.http.requests()[0].url,
        format!("{URL}?$top=5&a%20b=x%26y&flag=true&api-version=7.1")
    );
    send(&s, &req(HttpMethod::Get).api_version("7.1-preview.1")).unwrap();
    assert_eq!(
        s.http.requests()[1].url,
        format!("{URL}?api-version=7.1-preview.1")
    );
}

#[test]
fn sends_credentials_as_a_secret_header_json_bodies_with_their_content_type_and_never_follows_redirects_itself()
 {
    let s = setup();
    s.http.route(any(), json_res(200, &json!({})));
    let mut r = req(HttpMethod::Post).json(json!({ "a": 1 }));
    r.content_type = Some("application/json-patch+json");
    send(&s, &r).unwrap();
    let sent = &s.http.requests()[0];
    assert!(matches!(
        sent.headers.get("authorization"),
        Some(HeaderValue::Secret(_))
    ));
    assert_eq!(header(sent, "authorization"), Some(basic("fake-pat")));
    assert_eq!(
        header(sent, "content-type").as_deref(),
        Some("application/json-patch+json")
    );
    assert_eq!(sent.body, Some(HttpBody::Text(r#"{"a":1}"#.into())));
    assert!(!sent.follow_redirects);
    assert!(sent.max_response_bytes.is_some_and(|m| m > 0));
}

#[test]
fn is_anonymous_without_a_token_no_authorization_header() {
    let clock = Arc::new(ImmediateClock::default());
    let (http, transport) = setup_with(Tok::Fixed(None), retry(), clock);
    http.route(any(), json_res(200, &json!({})));
    assert!(block_on(transport.request(&req(HttpMethod::Get), &CallOptions::default())).is_ok());
    assert!(!http.requests()[0].headers.contains_key("authorization"));
}

#[test]
fn propagates_a_token_failure_without_sending_anything() {
    let clock = Arc::new(ImmediateClock::default());
    let (http, transport) = setup_with(Tok::Fails, retry(), clock);
    let r = block_on(transport.request(&req(HttpMethod::Get), &CallOptions::default()));
    assert_eq!(code(&r), "AuthFailed");
    assert!(http.requests().is_empty());
}

#[test]
fn exposes_text_and_json_of_a_reply_empty_and_malformed_bodies_give_none() {
    let s = setup();
    s.http.route(
        "https://dev.azure.com/acme/_apis/thing?api-version=7.1",
        FakeHttpResponse::status(200).body(r#"{"a":1}"#),
    );
    let r = send(&s, &req(HttpMethod::Get)).unwrap();
    assert_eq!(r.json(), Some(json!({ "a": 1 })));
    assert_eq!(r.text(), r#"{"a":1}"#);
    s.http.route(any(), FakeHttpResponse::status(204));
    assert_eq!(send(&s, &req(HttpMethod::Delete)).unwrap().json(), None);
    s.http
        .route(any(), FakeHttpResponse::status(200).body("{bad"));
    assert_eq!(send(&s, &req(HttpMethod::Get)).unwrap().json(), None);
}

#[test]
fn returns_accept_statuses_as_ok() {
    let s = setup();
    s.http
        .route(any(), json_res(404, &json!({ "message": "nope" })));
    let mut r = req(HttpMethod::Get);
    r.accept_statuses = vec![404];
    assert_eq!(send(&s, &r).unwrap().status, 404);
}

#[test]
fn returns_an_already_aborted_call_as_cancelled_without_sending() {
    let s = setup();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = block_on(
        s.transport
            .request(&req(HttpMethod::Get), &CallOptions::with_cancel(cancel)),
    );
    assert_eq!(code(&r), "Cancelled");
    assert!(s.http.requests().is_empty());
}

#[test]
fn keeps_a_timeout_reason() {
    let s = setup();
    let cancel = CancellationToken::new();
    cancel.cancel_with(AppError::timeout(Duration::from_millis(50)));
    let r = block_on(
        s.transport
            .request(&req(HttpMethod::Get), &CallOptions::with_cancel(cancel)),
    );
    assert_eq!(code(&r), "Timeout");
}

#[test]
fn maps_statuses_to_codes() {
    for (status, message, expected) in [
        (401, "TF400813: not authorized", "AuthFailed"),
        (403, "forbidden", "AuthFailed"),
        (404, "missing", "NotFound"),
        (410, "gone", "NotFound"),
        (400, "bad input", "InvalidArgument"),
        (422, "bad input", "InvalidArgument"),
        (409, "conflict", "PreconditionFailed"),
        (412, "stale", "PreconditionFailed"),
        (418, "teapot", "Io"),
        (500, "boom", "Io"),
    ] {
        let s = setup_policy(no_retries());
        s.http
            .route(any(), json_res(status, &json!({ "message": message })));
        let r = send(&s, &req(HttpMethod::Post));
        assert_eq!(code(&r), expected, "{status}");
        assert_eq!(detail_int(&r, "status"), Some(i64::from(status)));
    }
}

#[test]
fn marks_5xx_retryable_and_4xx_not() {
    let s = setup_policy(no_retries());
    s.http
        .route(any(), json_res(503, &json!({ "message": "down" })));
    assert!(send(&s, &req(HttpMethod::Post)).unwrap_err().is_retryable());
    s.http
        .route(any(), json_res(400, &json!({ "message": "x" })));
    assert!(!send(&s, &req(HttpMethod::Post)).unwrap_err().is_retryable());
}

#[test]
fn classifies_not_found_exceptions_regardless_of_status_and_reads_the_tfs_header() {
    let s = setup();
    s.http.route(
        any(),
        json_res(
            400,
            &json!({ "message": "no project", "typeKey": "ProjectDoesNotExistWithNameException" }),
        ),
    );
    assert_eq!(code(&send(&s, &req(HttpMethod::Get))), "NotFound");
    s.http.route(
        any(),
        FakeHttpResponse::status(403)
            .header(
                "x-tfs-serviceerror",
                "TF401027%3A%20You%20need%20permission",
            )
            .header("content-type", "text/plain"),
    );
    let b = send(&s, &req(HttpMethod::Get));
    assert!(message_param(&b).contains("TF401027: You need permission"));
}

#[test]
fn clips_and_de_htmls_error_messages_and_keeps_them_redacted() {
    let s = setup_policy(no_retries());
    s.http.route(
        any(),
        json_res(
            400,
            &json!({ "message": format!("{} fake-pat", "x".repeat(2000)) }),
        ),
    );
    let r = send(&s, &req(HttpMethod::Post));
    assert!(message_param(&r).chars().count() <= 400);
    s.http.route(
        any(),
        FakeHttpResponse::status(500).body("<html><body>Server Error</body></html>"),
    );
    assert_eq!(message_param(&send(&s, &req(HttpMethod::Post))), "HTTP 500");
}

#[test]
fn never_leaks_the_token_into_errors_logs_or_headers_of_errors() {
    let s = setup();
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    s.http.route(
        any(),
        json_res(401, &json!({ "message": "token fake-pat rejected" })),
    );
    let r = send(&s, &req(HttpMethod::Get));
    let text = format!(
        "{}{}",
        serde_json::to_string(&r.err()).unwrap(),
        serde_json::to_string(&logger.records()).unwrap()
    );
    assert!(!text.contains("fake-pat"));
    assert!(!text.contains(&base64(b":fake-pat")));
}

#[test]
fn treats_the_203_sign_in_page_and_sign_in_redirects_as_auth_failed_without_retrying() {
    let s = setup();
    s.http.route(
        any(),
        FakeHttpResponse::status(203)
            .header("content-type", "text/html")
            .body("<html>Sign in</html>"),
    );
    assert_eq!(code(&send(&s, &req(HttpMethod::Get))), "AuthFailed");
    s.http.route(
        any(),
        FakeHttpResponse::status(302).header(
            "location",
            "https://x.vssps.visualstudio.com/_signin?realm=dev.azure.com",
        ),
    );
    assert_eq!(code(&send(&s, &req(HttpMethod::Get))), "AuthFailed");
    assert_eq!(s.http.requests().len(), 2);
}

#[test]
fn applies_operation_specific_mapping_first() {
    let s = setup();
    s.http
        .route(any(), json_res(409, &json!({ "message": "moved" })));
    let mut r = req(HttpMethod::Patch);
    r.on_error = Some(Box::new(|f: &AzureFailure| {
        Some(
            AppError::new(
                ErrorCode::PreconditionFailed,
                Message::new("x", f.message.clone()),
            )
            .with_detail("reason", "headChanged"),
        )
    }));
    assert_eq!(
        detail_str(&send(&s, &r), "reason").as_deref(),
        Some("headChanged")
    );
}

#[test]
fn recognises_already_exists_conflicts() {
    let s = setup();
    s.http.route(
        any(),
        json_res(
            409,
            &json!({ "message": "dup", "typeKey": "GitPullRequestExistsException" }),
        ),
    );
    assert_eq!(
        detail_str(&send(&s, &req(HttpMethod::Post)), "reason").as_deref(),
        Some("alreadyExists")
    );
}

/// A route answering the `n`-th request (1-based) with `answer(n)`.
fn counted(f: impl Fn(usize) -> HttpOutcome + Send + Sync + 'static) -> HttpRouteAnswer {
    let n = AtomicUsize::new(0);
    HttpRouteAnswer::from_fn(move |_| f(n.fetch_add(1, Ordering::SeqCst) + 1))
}

#[test]
fn retries_idempotent_requests_on_503_with_exponential_delays_and_succeeds() {
    let s = setup();
    s.http.route(
        any(),
        counted(|n| {
            if n < 4 {
                json_res(503, &json!({ "message": "busy" })).into()
            } else {
                json_res(200, &json!({ "done": true })).into()
            }
        }),
    );
    assert!(send(&s, &req(HttpMethod::Get)).is_ok());
    assert_eq!(s.http.requests().len(), 4);
    assert_eq!(s.clock.delays(), [100, 200, 400]);
}

#[test]
fn caps_the_backoff_delay() {
    let s = setup_policy(RetryPolicy {
        max_retries: 5,
        base_delay: Duration::from_millis(300),
        max_delay: Duration::from_millis(500),
        max_retry_after: Duration::from_millis(1000),
    });
    s.http
        .route(any(), json_res(503, &json!({ "message": "busy" })));
    let _ = send(&s, &req(HttpMethod::Get));
    assert_eq!(s.clock.delays(), [300, 500, 500, 500, 500]);
}

#[test]
fn gives_up_after_max_retries_and_returns_the_last_error() {
    let s = setup();
    s.http
        .route(any(), json_res(502, &json!({ "message": "bad gateway" })));
    let r = send(&s, &req(HttpMethod::Get));
    assert_eq!(s.http.requests().len(), 4);
    assert_eq!(code(&r), "Io");
    assert!(r.unwrap_err().is_retryable());
}

#[test]
fn retries_500_only_for_get() {
    let s = setup();
    s.http
        .route(any(), json_res(500, &json!({ "message": "boom" })));
    let _ = send(&s, &req(HttpMethod::Get));
    assert_eq!(s.http.requests().len(), 4);
    let _ = send(&s, &req(HttpMethod::Put));
    assert_eq!(s.http.requests().len(), 5);
}

#[test]
fn does_not_repeat_post_and_patch_after_5xx_unless_marked_idempotent() {
    let s = setup();
    s.http
        .route(any(), json_res(503, &json!({ "message": "busy" })));
    let _ = send(&s, &req(HttpMethod::Post));
    let _ = send(&s, &req(HttpMethod::Patch));
    assert_eq!(s.http.requests().len(), 2);
    let _ = send(&s, &req(HttpMethod::Post).idempotent(true));
    assert_eq!(s.http.requests().len(), 6);
}

#[test]
fn retries_network_errors_of_idempotent_requests_only() {
    let s = setup();
    let failures = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&failures);
    s.http.route(
        any(),
        HttpRouteAnswer::from_fn(move |_| {
            if seen.fetch_add(1, Ordering::SeqCst) + 1 < 3 {
                HttpOutcome::Error(
                    AppError::new(ErrorCode::Io, Message::new("k", "reset"))
                        .retryable(true)
                        .into(),
                )
            } else {
                json_res(200, &json!({})).into()
            }
        }),
    );
    assert!(send(&s, &req(HttpMethod::Get)).is_ok());
    assert_eq!(s.http.requests().len(), 3);
    failures.store(0, Ordering::SeqCst);
    assert!(send(&s, &req(HttpMethod::Post)).is_err());
    assert_eq!(s.http.requests().len(), 4);
}

#[test]
fn waits_for_retry_after_on_429_for_any_method_then_succeeds() {
    let s = setup();
    s.http.route(
        any(),
        counted(|n| {
            if n < 2 {
                json_res(429, &json!({ "message": "slow down" }))
                    .header("retry-after", "2")
                    .into()
            } else {
                json_res(200, &json!({})).into()
            }
        }),
    );
    assert!(send(&s, &req(HttpMethod::Post)).is_ok());
    assert_eq!(s.clock.delays(), [2000]);
}

#[test]
fn uses_backoff_when_429_has_no_retry_after() {
    let s = setup();
    s.http.route(
        any(),
        counted(|n| {
            if n < 2 {
                json_res(429, &json!({})).into()
            } else {
                json_res(200, &json!({})).into()
            }
        }),
    );
    let _ = send(&s, &req(HttpMethod::Get));
    assert_eq!(s.clock.delays(), [100]);
}

#[test]
fn returns_a_rate_limit_error_at_once_when_retry_after_exceeds_the_cap() {
    let s = setup();
    s.http.route(
        any(),
        json_res(429, &json!({ "message": "slow" })).header("retry-after", "60"),
    );
    let r = send(&s, &req(HttpMethod::Get));
    assert_eq!(s.http.requests().len(), 1);
    assert!(s.clock.delays().is_empty());
    assert_eq!(code(&r), "Io");
    assert!(r.as_ref().unwrap_err().is_retryable());
    assert_eq!(detail_str(&r, "reason").as_deref(), Some("rateLimited"));
    assert_eq!(detail_int(&r, "retryAfterMs"), Some(60_000));
}

#[test]
fn reports_a_rate_limit_after_exhausting_retries() {
    let s = setup();
    s.http
        .route(any(), json_res(429, &json!({})).header("retry-after", "1"));
    let r = send(&s, &req(HttpMethod::Get));
    assert_eq!(s.http.requests().len(), 4);
    assert_eq!(detail_str(&r, "reason").as_deref(), Some("rateLimited"));
}

#[test]
fn treats_403_with_retry_after_as_a_rate_limit_and_plain_403_as_auth_failed() {
    let s = setup_policy(no_retries());
    s.http.route(
        any(),
        json_res(403, &json!({ "message": "throttled" })).header("retry-after", "3"),
    );
    assert_eq!(
        detail_str(&send(&s, &req(HttpMethod::Get)), "reason").as_deref(),
        Some("rateLimited")
    );
    s.http
        .route(any(), json_res(403, &json!({ "message": "denied" })));
    assert_eq!(code(&send(&s, &req(HttpMethod::Get))), "AuthFailed");
}

#[test]
fn reads_x_ratelimit_delay_when_retry_after_is_absent() {
    let s = setup_policy(no_retries());
    s.http.route(
        any(),
        json_res(429, &json!({})).header("x-ratelimit-delay", "1.5"),
    );
    assert_eq!(
        detail_int(&send(&s, &req(HttpMethod::Get)), "retryAfterMs"),
        Some(1500)
    );
}

#[test]
fn stops_waiting_when_cancelled_during_a_backoff() {
    let clock = Arc::new(HangingClock::default());
    let (http, transport) = setup_with(
        Tok::Fixed(Some("fake-pat".into())),
        retry(),
        Arc::clone(&clock) as Arc<dyn ClockPort>,
    );
    http.route(any(), json_res(503, &json!({ "message": "busy" })));
    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let request = req(HttpMethod::Get);
    let mut call = Box::pin(transport.request(&request, &opts));
    assert!(block_on(poll_once(&mut call)).is_none());
    assert_eq!(clock.delays(), [100]);
    cancel.cancel();
    assert_eq!(code(&block_on(call)), "Cancelled");
    assert_eq!(http.requests().len(), 1);
}

#[test]
fn does_not_retry_client_errors() {
    let s = setup();
    s.http.route(any(), json_res(404, &json!({})));
    let _ = send(&s, &req(HttpMethod::Get));
    assert_eq!(s.http.requests().len(), 1);
}

#[test]
fn follows_same_host_redirects_with_the_credential_and_stops_after_three_hops() {
    let s = setup();
    s.http.route(
        format!("{URL}?api-version=7.1").as_str(),
        FakeHttpResponse::status(301).header("location", "/acme/_apis/other"),
    );
    s.http.route(
        HttpMatcher::regex("_apis/other"),
        FakeHttpResponse::status(200).body("{}"),
    );
    assert!(send(&s, &req(HttpMethod::Get)).is_ok());
    assert!(s.http.requests()[1].headers.contains_key("authorization"));
    let looping = setup();
    looping.http.route(
        any(),
        FakeHttpResponse::status(302).header("location", "/again"),
    );
    assert_eq!(code(&send(&looping, &req(HttpMethod::Get))), "Io");
    assert_eq!(looping.http.requests().len(), 4);
}

#[test]
fn refuses_redirects_to_another_host_so_the_credential_never_leaves() {
    let s = setup();
    s.http.route(
        any(),
        FakeHttpResponse::status(302).header("location", "https://evil.example.com/steal"),
    );
    assert_eq!(code(&send(&s, &req(HttpMethod::Get))), "Io");
    assert_eq!(s.http.requests().len(), 1);
}

#[test]
fn returns_a_redirect_without_location_as_the_response_mapped_as_error() {
    let s = setup();
    s.http.route(any(), FakeHttpResponse::status(302));
    assert!(send(&s, &req(HttpMethod::Get)).is_err());
}
