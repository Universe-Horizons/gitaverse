//! Integration tests of the `test-support` helpers: the test client against the loopback
//! server (the loopback interface only; `#[ignore = "real-git"]` like every test that opens real
//! sockets or processes, run with `-- --include-ignored`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, Reply, TestHttpClient,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Secret};
use gitaverse_ports::{HttpBody, HttpClientPort, HttpMethod, HttpRequest};
use serde_json::json;

fn echo_server() -> LoopbackServer {
    LoopbackServer::start(|req| match req.path() {
        "/hello" => LoopbackResponse::new(200)
            .header("X-Multi", "a")
            .header("X-Multi", "b")
            .header("Content-Type", "text/plain; charset=utf-8")
            .body("héllo")
            .into(),
        "/echo" => LoopbackResponse::new(201)
            .json(&json!({
                "method": req.method,
                "body": req.body_text(),
                "auth": req.header("authorization"),
                "ua": req.header("user-agent"),
            }))
            .into(),
        "/redirect" => LoopbackResponse::new(302)
            .header("Location", "/hello")
            .into(),
        "/big" => LoopbackResponse::new(200).body(vec![b'a'; 100]).into(),
        "/slow" => Reply::Hang,
        "/drop" => Reply::Close,
        _ => LoopbackResponse::new(404).into(),
    })
    .unwrap()
}

fn get(url: &str) -> HttpRequest {
    HttpRequest::new(HttpMethod::Get, url)
}

#[test]
#[ignore = "real-git"]
fn gets_a_body_with_lower_cased_joined_headers() {
    let server = echo_server();
    let res = block_on(
        TestHttpClient::new().request(&get(&server.url("/hello")), &CallOptions::default()),
    )
    .unwrap();
    assert_eq!(res.status, 200);
    assert_eq!(res.body, "héllo".as_bytes());
    assert_eq!(res.headers.get("x-multi").map(String::as_str), Some("a, b"));
    assert_eq!(res.url, server.url("/hello"));
    assert_eq!(server.requests().len(), 1);
}

#[test]
#[ignore = "real-git"]
fn posts_bodies_and_sends_secret_headers_without_a_default_user_agent() {
    let server = echo_server();
    let mut req = HttpRequest::new(HttpMethod::Post, server.url("/echo"));
    req.body = Some(HttpBody::Text("payload".into()));
    req.headers.insert(
        "authorization".into(),
        Secret::new("Bearer test-client-secret").into(),
    );
    let res = block_on(TestHttpClient::new().request(&req, &CallOptions::default())).unwrap();
    assert_eq!(res.status, 201);
    let echoed: serde_json::Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!(echoed["method"], "POST");
    assert_eq!(echoed["body"], "payload");
    assert_eq!(echoed["auth"], "Bearer test-client-secret");
    assert_eq!(echoed["ua"], serde_json::Value::Null);
}

#[test]
#[ignore = "real-git"]
fn returns_redirects_and_error_statuses_as_responses() {
    let server = echo_server();
    let client = TestHttpClient::new();
    let res =
        block_on(client.request(&get(&server.url("/redirect")), &CallOptions::default())).unwrap();
    assert_eq!(res.status, 302);
    assert_eq!(
        res.headers.get("location").map(String::as_str),
        Some("/hello")
    );
    let res =
        block_on(client.request(&get(&server.url("/nope")), &CallOptions::default())).unwrap();
    assert_eq!(res.status, 404);
    let head = HttpRequest::new(HttpMethod::Head, server.url("/hello"));
    let res = block_on(client.request(&head, &CallOptions::default())).unwrap();
    assert_eq!(res.body, b"");
}

#[test]
#[ignore = "real-git"]
fn enforces_max_response_bytes() {
    let server = echo_server();
    let mut req = get(&server.url("/big"));
    req.max_response_bytes = Some(10);
    let err = block_on(TestHttpClient::new().request(&req, &CallOptions::default())).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Io);
    assert!(!err.is_retryable());
    req.max_response_bytes = Some(100);
    assert!(block_on(TestHttpClient::new().request(&req, &CallOptions::default())).is_ok());
}

#[test]
#[ignore = "real-git"]
fn times_out_cancels_and_reports_network_failures() {
    let server = echo_server();
    let client = TestHttpClient::new();
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(200)),
        ..CallOptions::default()
    };
    let err = block_on(client.request(&get(&server.url("/slow")), &opts)).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Timeout);

    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let req = get(&server.url("/slow"));
    let fut = client.request(&req, &opts);
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        cancel.cancel();
    });
    assert_eq!(block_on(fut).unwrap_err().code(), ErrorCode::Cancelled);
    canceller.join().unwrap();

    let err =
        block_on(client.request(&get(&server.url("/drop")), &CallOptions::default())).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Io);
    assert!(err.is_retryable());

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let err = block_on(client.request(
        &get(&server.url("/hello")),
        &CallOptions::with_cancel(cancelled),
    ))
    .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Cancelled);
}

#[test]
#[ignore = "real-git"]
fn rejects_malformed_urls_and_requests() {
    let client = TestHttpClient::new();
    let err = block_on(client.request(&get("not a url"), &CallOptions::default())).unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
    let server = echo_server();
    let mut req = get(&server.url("/hello"));
    req.headers.insert("bad header".into(), "x".into());
    let err = block_on(client.request(&req, &CallOptions::default())).unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
}

#[test]
#[ignore = "real-git"]
fn a_refused_connection_is_retryable_io() {
    let port = {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    };
    let err = block_on(TestHttpClient::new().request(
        &get(&format!("http://127.0.0.1:{port}/")),
        &CallOptions::default(),
    ))
    .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Io);
    assert!(err.is_retryable());
}

#[test]
#[ignore = "real-git"]
fn the_server_records_requests_and_closes_hung_connections_on_drop() {
    let server = echo_server();
    assert!(server.base_url().starts_with("http://127.0.0.1:"));
    assert!(
        server
            .base_url()
            .ends_with(&server.host()[server.host().find(':').unwrap()..])
    );
    let client = TestHttpClient::new();
    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let req = get(&server.url("/slow?x=1"));
    let pending = client.request(&req, &opts);
    cancel.cancel();
    assert_eq!(block_on(pending).unwrap_err().code(), ErrorCode::Cancelled);
    let mut put = HttpRequest::new(HttpMethod::Put, server.url("/echo"));
    put.body = Some(HttpBody::Bytes(vec![1, 2, 3]));
    put.headers.insert("x-test".into(), "yes".into());
    assert_eq!(
        block_on(client.request(&put, &CallOptions::default()))
            .unwrap()
            .status,
        201
    );
    let seen = server.requests();
    let last = seen.last().unwrap();
    assert_eq!(last.method, "PUT");
    assert_eq!(last.body, [1, 2, 3]);
    assert_eq!(last.header("X-Test"), Some("yes"));
    // Dropping the server must not wait for the hung request.
    drop(server);
}
