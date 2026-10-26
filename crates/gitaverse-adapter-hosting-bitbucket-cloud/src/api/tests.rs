//! Port of `api.test.ts`.

#[path = "../../tests/support/clock.rs"]
mod clock;

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::future::{block_on, poll_once};
use gitaverse_hosting_common::web::base64;
use gitaverse_kernel::{BoxFuture, CancellationToken};
use gitaverse_testing::{ErrorLike, FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome};
use proptest::prelude::*;
use serde_json::json;

use self::clock::{InstantClock, run};
use super::*;

struct StaticToken(Option<Secret>);

impl TokenSource for StaticToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(self.0.clone())))
    }
}

struct Setup {
    http: Arc<FakeHttpClient>,
    clock: InstantClock,
    api: BitbucketApi,
}

impl Setup {
    fn url(path: &str) -> String {
        format!("https://api.bitbucket.org/2.0{path}")
    }

    fn run<F: Future>(&self, fut: F) -> F::Output {
        run(&self.clock, fut)
    }

    fn requests(&self) -> usize {
        self.http.requests().len()
    }
}

fn setup() -> Setup {
    let http = Arc::new(FakeHttpClient::new());
    let clock = InstantClock::new();
    let ctx = ProviderContext {
        http: Arc::clone(&http) as Arc<dyn HttpClientPort>,
        clock: Arc::new(clock.clone()),
        host: "bitbucket.org".into(),
        base_url: None,
        token: Arc::new(StaticToken(Some(Secret::new("ann:pw")))),
    };
    Setup {
        http,
        clock,
        api: BitbucketApi::new(&ctx, DEFAULT_API_BASE),
    }
}

fn none() -> CallOptions {
    CallOptions::default()
}

const JSON_BODY: &str = r#"{"ok":true}"#;

fn transient(retryable: bool) -> HttpOutcome {
    HttpOutcome::Error(ErrorLike::Error(
        AppError::new(ErrorCode::Io, Message::new("x", "net down")).retryable(retryable),
    ))
}

fn any_url() -> HttpMatcher {
    HttpMatcher::regex(".")
}

fn ok_json() -> FakeHttpResponse {
    FakeHttpResponse::status(200).body(JSON_BODY)
}

/// A route that answers the `n`-th request (1-based) with `answer(n)`.
fn counting(
    s: &Setup,
    answer: impl Fn(usize) -> HttpOutcome + Send + Sync + 'static,
) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    s.http.route(
        any_url(),
        gitaverse_testing::HttpRouteAnswer::from_fn(move |_| {
            answer(seen.fetch_add(1, Ordering::SeqCst) + 1)
        }),
    );
    count
}

fn code<T>(r: &Result<T>) -> Option<ErrorCode> {
    r.as_ref().err().map(AppError::code)
}

fn get(path: &str) -> ApiRequest {
    ApiRequest::get(Setup::url(path))
}

fn post(path: &str) -> ApiRequest {
    ApiRequest::new(HttpMethod::Post, Setup::url(path))
}

/// Standard base64 decoding, the reference of the base64 property.
fn decode_base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits: u32 = 0;
    let mut count = 0;
    let mut out = Vec::new();
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = u32::try_from(ALPHABET.iter().position(|&a| a == c).unwrap()).unwrap();
        bits = (bits << 6) | v;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).unwrap());
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// authorization header
// ---------------------------------------------------------------------------------------------

proptest! {
    /// TS `base64Utf8 equals Buffer for arbitrary text`: the encoding round-trips, is padded to
    /// a multiple of four and uses the standard alphabet.
    #[test]
    fn base64_utf8_equals_buffer_for_arbitrary_text(s in any::<String>()) {
        let encoded = base64(s.as_bytes());
        prop_assert_eq!(encoded.len() % 4, 0);
        prop_assert!(encoded.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)));
        prop_assert_eq!(decode_base64(&encoded), s.as_bytes());
    }
}

#[test]
fn base64_of_known_values() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64("é".as_bytes()), "w6k=");
}

#[test]
fn chooses_basic_for_user_password_and_bearer_otherwise_as_a_secret() {
    assert_eq!(
        authorization(&Secret::new("u:p")).expose(),
        format!("Basic {}", base64(b"u:p"))
    );
    assert_eq!(
        authorization(&Secret::new("abc.def_ghi-123")).expose(),
        "Bearer abc.def_ghi-123"
    );
    // An app password that itself contains ':' still splits on the first one server-side.
    assert_eq!(
        authorization(&Secret::new("u:p:q")).expose(),
        format!("Basic {}", base64(b"u:p:q"))
    );
    assert_eq!(
        format!("{:?}", authorization(&Secret::new("u:p"))),
        "Secret(***)"
    );
}

// ---------------------------------------------------------------------------------------------
// url handling
// ---------------------------------------------------------------------------------------------

#[test]
fn builds_urls_with_repeated_and_dropped_query_keys() {
    let s = setup();
    // TS `{ a: 1, b: ['x', 'y z'], c: undefined }`: arrays repeat the key, `undefined` drops it.
    assert_eq!(
        s.api.url(
            "/x",
            &[("a", "1".into()), ("b", "x".into()), ("b", "y z".into())]
        ),
        "https://api.bitbucket.org/2.0/x?a=1&b=x&b=y+z"
    );
    assert_eq!(s.api.url("/x", &[]), "https://api.bitbucket.org/2.0/x");
}

#[test]
fn is_api_url_accepts_only_the_api_root() {
    let s = setup();
    assert_eq!(s.api.root(), "https://api.bitbucket.org/2.0");
    for u in [
        "https://api.bitbucket.org/2.0",
        "https://api.bitbucket.org/2.0/user?x=1",
    ] {
        assert!(s.api.is_api_url(u), "{u}");
    }
    for u in [
        "https://api.bitbucket.org/2.0x/user",
        "https://api.bitbucket.org/",
        "http://api.bitbucket.org/2.0/user",
        "https://api.bitbucket.org:444/2.0/user",
        "https://u:p@api.bitbucket.org/2.0/user",
        "https://api.bitbucket.org.evil/2.0/user",
        "ftp://api.bitbucket.org/2.0",
        "//api.bitbucket.org/2.0",
        "",
    ] {
        assert!(!s.api.is_api_url(u), "{u}");
    }
}

#[test]
fn refuses_to_send_a_request_to_a_foreign_url() {
    let s = setup();
    let r = s.run(
        s.api
            .raw(&ApiRequest::get("https://evil.example/"), &none()),
    );
    assert_eq!(code(&r), Some(ErrorCode::InvalidArgument));
    assert_eq!(s.requests(), 0);
}

#[test]
fn an_unparsable_base_url_refuses_every_request() {
    let http = Arc::new(FakeHttpClient::new());
    let clock = InstantClock::new();
    let ctx = ProviderContext {
        http: Arc::clone(&http) as Arc<dyn HttpClientPort>,
        clock: Arc::new(clock.clone()),
        host: "bitbucket.org".into(),
        base_url: None,
        token: Arc::new(StaticToken(None)),
    };
    let api = BitbucketApi::new(&ctx, "not a url");
    let url = api.url("/user", &[]);
    assert!(!api.is_api_url(&url));
    let r = run(&clock, api.raw(&ApiRequest::get(url), &none()));
    assert_eq!(code(&r), Some(ErrorCode::InvalidArgument));
    assert_eq!(http.requests().len(), 0);
}

// ---------------------------------------------------------------------------------------------
// retry with backoff
// ---------------------------------------------------------------------------------------------

#[test]
fn retries_a_get_after_503_with_200_ms_backoff() {
    let s = setup();
    let n = counting(&s, |n| {
        if n < 2 {
            FakeHttpResponse::status(503).into()
        } else {
            ok_json().into()
        }
    });
    assert_eq!(
        s.run(s.api.json(&get("/x"), &none())).unwrap(),
        json!({ "ok": true })
    );
    assert_eq!(n.load(Ordering::SeqCst), 2);
    assert_eq!(s.clock.waits(), [200]);
}

#[test]
fn gives_up_after_three_attempts_with_growing_waits_and_reports_the_503() {
    let s = setup();
    s.http.route(any_url(), FakeHttpResponse::status(503));
    let e = s.run(s.api.json(&get("/x"), &none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(
        e.details()
            .get("status")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(503)
    );
    assert_eq!(s.requests(), 3);
    assert_eq!(s.clock.waits(), [200, 800]);
}

#[test]
fn retries_retryable_transport_errors_but_not_permanent_ones() {
    let a = setup();
    let n = counting(&a, |n| {
        if n < 3 {
            transient(true)
        } else {
            ok_json().into()
        }
    });
    a.run(a.api.json(&get("/x"), &none())).unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 3);
    let b = setup();
    b.http.route(
        any_url(),
        gitaverse_testing::HttpRouteAnswer::Fixed(transient(false)),
    );
    assert_eq!(
        code(&b.run(b.api.json(&get("/x"), &none()))),
        Some(ErrorCode::Io)
    );
    assert_eq!(b.requests(), 1);
}

#[test]
fn never_retries_4xx_or_writes_unless_asked() {
    let a = setup();
    a.http.route(any_url(), FakeHttpResponse::status(404));
    let _ = a.run(a.api.json(&get("/x"), &none()));
    assert_eq!(a.requests(), 1);
    let b = setup();
    b.http.route(any_url(), FakeHttpResponse::status(503));
    let _ = b.run(b.api.json(&post("/x"), &none()));
    assert_eq!(b.requests(), 1);
    let c = setup();
    c.http.route(any_url(), FakeHttpResponse::status(503));
    let mut retried = post("/x");
    retried.retry = Some(true);
    let _ = c.run(c.api.json(&retried, &none()));
    assert_eq!(c.requests(), 3);
}

#[test]
fn sleeps_through_a_short_retry_after_and_surfaces_a_long_one() {
    let a = setup();
    counting(&a, |n| {
        if n < 2 {
            FakeHttpResponse::status(429)
                .header("Retry-After", "2")
                .into()
        } else {
            ok_json().into()
        }
    });
    a.run(a.api.json(&get("/x"), &none())).unwrap();
    assert_eq!(a.clock.waits(), [2000]);
    let b = setup();
    b.http.route(
        any_url(),
        FakeHttpResponse::status(429).header("Retry-After", "30"),
    );
    let e = b.run(b.api.json(&get("/x"), &none())).unwrap_err();
    assert_eq!(
        e.details()
            .get("reason")
            .and_then(gitaverse_kernel::DetailValue::as_str),
        Some("rateLimited")
    );
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(30_000)
    );
    assert_eq!(b.requests(), 1);
    assert_eq!(b.clock.waits().len(), 0);
    let c = setup();
    c.http.route(any_url(), FakeHttpResponse::status(429));
    let e = c.run(c.api.json(&get("/x"), &none())).unwrap_err();
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(60_000)
    );
    assert_eq!(c.requests(), 1);
}

#[test]
fn a_503_with_a_retry_after_beyond_the_inline_limit_is_returned_without_sleeping() {
    let a = setup();
    a.http.route(
        any_url(),
        FakeHttpResponse::status(503).header("retry-after", "120"),
    );
    assert_eq!(
        code(&a.run(a.api.json(&get("/x"), &none()))),
        Some(ErrorCode::Io)
    );
    assert_eq!(a.requests(), 1);
}

#[test]
fn cancelling_during_the_backoff_sleep_returns_cancelled_and_stops() {
    let a = setup();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    a.http.route(
        any_url(),
        gitaverse_testing::HttpRouteAnswer::from_fn(move |_| {
            trigger.cancel();
            FakeHttpResponse::status(503).into()
        }),
    );
    let r = a.run(a.api.json(&get("/x"), &CallOptions::with_cancel(cancel)));
    assert_eq!(code(&r), Some(ErrorCode::Cancelled));
    assert_eq!(a.requests(), 1);
}

#[test]
fn an_already_aborted_signal_makes_no_request() {
    let a = setup();
    a.http.route(any_url(), FakeHttpResponse::status(200));
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = a.run(a.api.raw(&get("/x"), &CallOptions::with_cancel(cancel)));
    assert_eq!(code(&r), Some(ErrorCode::Cancelled));
    assert_eq!(a.requests(), 0);
}

#[test]
fn sleep_releases_its_timer_when_aborted() {
    let a = setup();
    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let mut sleep = Box::pin(a.api.sleep(Duration::from_secs(1000), &opts));
    assert!(block_on(poll_once(&mut sleep)).is_none());
    assert_eq!(a.clock.pending(), 1);
    cancel.cancel();
    assert_eq!(code(&block_on(sleep)), Some(ErrorCode::Cancelled));
    assert_eq!(a.clock.pending(), 0);
}

// ---------------------------------------------------------------------------------------------
// redirects
// ---------------------------------------------------------------------------------------------

#[test]
fn follows_same_origin_redirects_for_get_resolving_relative_locations_keeping_auth() {
    let s = setup();
    s.http.route(
        Setup::url("/a").as_str(),
        FakeHttpResponse::status(301).header("location", "/2.0/b"),
    );
    s.http.route(Setup::url("/b").as_str(), ok_json());
    assert_eq!(
        s.run(s.api.json(&get("/a"), &none())).unwrap(),
        json!({ "ok": true })
    );
    let requests = s.http.requests();
    let urls: Vec<&str> = requests.iter().map(|r| r.url.as_str()).collect();
    assert_eq!(urls, [Setup::url("/a"), Setup::url("/b")]);
    assert!(
        requests
            .iter()
            .all(|r| r.headers.contains_key("authorization"))
    );
}

#[test]
fn refuses_a_redirect_to_another_origin_without_sending_the_credentials_there() {
    let s = setup();
    s.http.route(
        Setup::url("/a").as_str(),
        FakeHttpResponse::status(302).header("location", "https://evil.example/steal"),
    );
    s.http
        .route(HttpMatcher::regex("evil"), FakeHttpResponse::status(200));
    let e = s.run(s.api.json(&get("/a"), &none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(!e.is_retryable());
    assert_eq!(s.requests(), 1);
}

#[test]
fn gives_up_on_a_redirect_loop() {
    let s = setup();
    s.http.route(
        any_url(),
        FakeHttpResponse::status(302).header("location", &Setup::url("/loop")),
    );
    assert_eq!(
        code(&s.run(s.api.json(&get("/loop"), &none()))),
        Some(ErrorCode::Io)
    );
    assert!(s.requests() <= 7);
}

#[test]
fn does_not_follow_redirects_of_writes_and_ignores_a_malformed_location() {
    let a = setup();
    a.http.route(
        any_url(),
        FakeHttpResponse::status(307).header("location", &Setup::url("/b")),
    );
    let mut write = post("/a");
    write.body = Some("{}".into());
    assert_eq!(
        code(&a.run(a.api.json(&write, &none()))),
        Some(ErrorCode::Io)
    );
    assert_eq!(a.requests(), 1);
    let b = setup();
    b.http.route(
        any_url(),
        FakeHttpResponse::status(302).header("location", "http://[bad"),
    );
    assert_eq!(
        code(&b.run(b.api.json(&get("/a"), &none()))),
        Some(ErrorCode::Io)
    );
}

// ---------------------------------------------------------------------------------------------
// decoding
// ---------------------------------------------------------------------------------------------

#[test]
fn empty_non_json_and_truncated_bodies_are_parse_error() {
    for body in ["", "<html>oops</html>", "{\"a\":"] {
        let s = setup();
        s.http
            .route(any_url(), FakeHttpResponse::status(200).body(body));
        assert_eq!(
            code(&s.run(s.api.json(&get("/x"), &none()))),
            Some(ErrorCode::ParseError),
            "{body}"
        );
    }
}

#[test]
fn send_maps_204_and_empty_bodies_to_undefined_and_rejects_garbage() {
    let a = setup();
    a.http.route(any_url(), FakeHttpResponse::status(204));
    assert_eq!(
        a.run(
            a.api
                .send(HttpMethod::Delete, &Setup::url("/x"), None, &none())
        )
        .unwrap(),
        None
    );
    let b = setup();
    b.http
        .route(any_url(), FakeHttpResponse::status(200).body("garbage"));
    let r = b.run(b.api.send(
        HttpMethod::Post,
        &Setup::url("/x"),
        Some(&json!({ "a": 1 })),
        &none(),
    ));
    assert_eq!(code(&r), Some(ErrorCode::ParseError));
    let sent = &b.http.requests()[0];
    assert_eq!(sent.body, Some(HttpBody::Text(r#"{"a":1}"#.into())));
    assert_eq!(
        sent.headers.get("content-type"),
        Some(&HeaderValue::from("application/json"))
    );
}

#[test]
fn bodies_are_sent_as_json_text_with_unicode_intact() {
    let a = setup();
    a.http.route(any_url(), ok_json());
    let value = json!({ "t": "héllo \u{1F600}\r\n" });
    a.run(
        a.api
            .send(HttpMethod::Post, &Setup::url("/x"), Some(&value), &none()),
    )
    .unwrap();
    let sent = a.http.requests()[0].body.clone().unwrap();
    let parsed: Value = serde_json::from_slice(sent.as_bytes()).unwrap();
    assert_eq!(parsed, value);
}

#[test]
fn caps_the_response_size_and_passes_it_to_the_client() {
    let a = setup();
    a.http
        .route(any_url(), FakeHttpResponse::status(200).body([0u8; 100]));
    let mut req = get("/x");
    req.max_bytes = Some(10);
    assert_eq!(code(&a.run(a.api.raw(&req, &none()))), Some(ErrorCode::Io));
    assert_eq!(a.http.requests()[0].max_response_bytes, Some(10));
}

#[test]
fn labels_name_the_method_and_path_only() {
    assert_eq!(
        BitbucketApi::label(HttpMethod::Get, "https://api.bitbucket.org/2.0/x?token=1"),
        "GET /2.0/x"
    );
    assert_eq!(
        BitbucketApi::label(HttpMethod::Post, "not a url"),
        "POST not a url"
    );
}
