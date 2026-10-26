//! Unit cases of the HTTP client that need no socket; the exchanges with a local server are
//! `tests/http_int.rs` (port of `http/node-http-client.int.test.ts`).

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use futures_lite::future::block_on;
use gitaverse_kernel::Secret;

use super::*;

fn client() -> OsHttpClient {
    OsHttpClient::new(OsHttpClientOptions::new("gitaverse-test/1.0"))
}

fn get(url: &str) -> HttpRequest {
    HttpRequest::new(HttpMethod::Get, url)
}

#[test]
fn rejects_malformed_and_non_http_urls_with_invalid_argument() {
    let c = client();
    for url in ["not a url", "ftp://example.com/x", "file:///etc/passwd", ""] {
        let e = block_on(c.request(&get(url), &CallOptions::default())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{url}");
        assert_eq!(e.message().key, "error.http.invalidUrl");
    }
}

#[test]
fn resolves_redirect_targets_against_the_current_url() {
    let base = parse_http_url("http://127.0.0.1:8/redirect?to=x", None).unwrap();
    assert_eq!(
        parse_http_url("/hello", Some(&base)).unwrap().as_str(),
        "http://127.0.0.1:8/hello"
    );
    assert_eq!(
        parse_http_url("http://localhost:8/echo", Some(&base))
            .unwrap()
            .origin()
            .ascii_serialization(),
        "http://localhost:8"
    );
    let e = parse_http_url("ftp://x/y", Some(&base)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
}

#[test]
fn caller_headers_win_names_are_lower_case_and_the_user_agent_is_added() {
    let mut req = get("http://x/");
    req.headers.insert("Accept".into(), "a".into());
    req.headers
        .insert("Authorization".into(), Secret::new("Bearer t0k3n").into());
    let headers = initial_headers(&req, "ua/1");
    let names: Vec<&str> = headers.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["accept", "authorization", "user-agent"]);
    req.headers.insert("User-Agent".into(), "custom".into());
    let headers = initial_headers(&req, "ua/1");
    assert_eq!(
        headers
            .iter()
            .filter(|(n, _)| n == "user-agent")
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>(),
        [HeaderValue::from("custom")]
    );
}

#[test]
fn rejects_an_invalid_proxy_url_with_invalid_argument() {
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some("socks5://nope".into());
    let c = OsHttpClient::new(options);
    let e =
        block_on(c.request(&get("http://127.0.0.1:1/hello"), &CallOptions::default())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
}

#[test]
fn fails_with_io_when_the_ca_file_is_missing_and_after_dispose() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = OsHttpClientOptions::new("x");
    options.ca_file = Some(dir.path().join("missing.pem"));
    let c = OsHttpClient::new(options);
    let e =
        block_on(c.request(&get("http://127.0.0.1:1/hello"), &CallOptions::default())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.message().key, "error.http.caFile");
    let disposable = client();
    disposable.dispose();
    disposable.dispose();
    let after = block_on(disposable.request(&get("http://127.0.0.1:1/"), &CallOptions::default()))
        .unwrap_err();
    assert_eq!(after.code(), ErrorCode::Io);
    assert_eq!(after.message().key, "error.http.closed");
}

#[test]
fn a_ca_file_replaces_the_trust_roots() {
    // An empty PEM file parses to no certificates: the agent builds (no network involved).
    let dir = tempfile::tempdir().unwrap();
    let pem = dir.path().join("ca.pem");
    std::fs::write(&pem, "").unwrap();
    let mut options = OsHttpClientOptions::new("x");
    options.ca_file = Some(pem);
    assert!(build_agent(&options, Some(b"")).is_ok());
}

#[test]
fn returns_cancelled_before_any_io_when_already_cancelled() {
    let opts = CallOptions::default();
    opts.cancel.cancel();
    let e = block_on(client().request(&get("http://127.0.0.1:1/"), &opts)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[test]
fn the_debug_forms_hide_proxy_credentials() {
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some("http://pu:hunter2@127.0.0.1:3128".into());
    assert!(!format!("{options:?}").contains("hunter2"));
    let c = OsHttpClient::new(options);
    assert!(!format!("{c:?}").contains("hunter2"));
}

#[test]
fn proxy_credentials_are_percent_decoded_like_undici() {
    // undici: `Basic ${base64(`${decodeURIComponent(user)}:${decodeURIComponent(password)}`)}`.
    let tunnel = |raw: &str| Tunnel::new(&parse_http_url(raw, None).unwrap());
    let auth = |raw: &str| tunnel(raw).unwrap().authorization().map(str::to_owned);
    assert_eq!(
        auth("http://pu:pp@127.0.0.1:3128").as_deref(),
        Some("Basic cHU6cHA=")
    );
    // `user:p@ss`, not `user:p%40ss`.
    assert_eq!(
        auth("http://user:p%40ss@proxy:3128").as_deref(),
        Some("Basic dXNlcjpwQHNz")
    );
    // An unencoded `@` in the password: the URL parser encodes it, the tunnel decodes it.
    assert_eq!(
        auth("http://user:p@ss@proxy:3128").as_deref(),
        Some("Basic dXNlcjpwQHNz")
    );
    // Space, `:`, `/`, `#`, `%` and non-ASCII: `u s:p:/#%é`.
    assert_eq!(
        auth("http://u%20s:p%3A%2F%23%25%C3%A9@proxy:3128").as_deref(),
        Some("Basic dSBzOnA6LyMlw6k=")
    );
    // undici sends credentials only when both parts are non-empty.
    assert_eq!(auth("http://user@proxy:3128"), None);
    assert_eq!(auth("http://:secret@proxy:3128"), None);
    assert_eq!(auth("http://proxy:3128"), None);
    // `decodeURIComponent` throws on malformed escapes and on bytes that are not UTF-8.
    assert!(tunnel("http://user:%zz@proxy:3128").is_none());
    assert!(tunnel("http://user:%FF@proxy:3128").is_none());
}

#[test]
fn a_proxy_url_with_undecodable_credentials_is_invalid_argument() {
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some("http://user:%FF@127.0.0.1:3128".into());
    let c = OsHttpClient::new(options);
    let e =
        block_on(c.request(&get("http://127.0.0.1:1/hello"), &CallOptions::default())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert!(
        !format!("{e:?}").contains("%FF@"),
        "the proxy URL is redacted in the error"
    );
}

#[test]
fn percent_decode_and_base64_match_their_javascript_counterparts() {
    assert_eq!(proxy::percent_decode("a%2Fb%2fc").as_deref(), Some("a/b/c"));
    assert_eq!(
        proxy::percent_decode("plain+text").as_deref(),
        Some("plain+text")
    );
    assert_eq!(proxy::percent_decode("%"), None);
    assert_eq!(proxy::percent_decode("%4"), None);
    for (input, expected) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(proxy::base64(input.as_bytes()), expected, "{input}");
    }
    assert_eq!(proxy::base64(&[0xff, 0xfe, 0xfd]), "//79");
}
