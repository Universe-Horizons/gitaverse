//! Port of `http/node-http-client.int.test.ts`: the client against a loopback HTTP/1.1 server
//! and a loopback `CONNECT` proxy (no external network).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_adapter_os::{OsHttpClient, OsHttpClientOptions};
use gitaverse_kernel::{CallOptions, ErrorCode, Result, Secret};
use gitaverse_ports::{HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse};
use serde_json::{Value, json};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: String,
}

/// Reads one request head and its `content-length` body.
fn read_request(stream: &TcpStream) -> Option<Seen> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = BTreeMap::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':')?;
        headers
            .entry(k.trim().to_ascii_lowercase())
            .and_modify(|e: &mut String| {
                e.push_str(", ");
                e.push_str(v.trim());
            })
            .or_insert_with(|| v.trim().to_owned());
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|l| l.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).ok()?;
    Some(Seen {
        method,
        target,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn respond(
    mut stream: &TcpStream,
    status: u16,
    headers: &[(&str, String)],
    body: &[u8],
    head: bool,
) {
    let mut out = format!("HTTP/1.1 {status} X\r\n");
    for (k, v) in headers {
        let _ = write!(out, "{k}: {v}\r\n");
    }
    let _ = write!(
        out,
        "content-length: {}
connection: close

",
        body.len()
    );
    let _ = stream.write_all(out.as_bytes());
    if !head {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

struct Server {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    hung: Arc<Mutex<Vec<TcpStream>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        for s in lock(&self.hung).drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn query(target: &str) -> BTreeMap<String, String> {
    url::Url::parse(&format!("http://x{target}"))
        .unwrap()
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn route(stream: &TcpStream, req: &Seen, hung: &Mutex<Vec<TcpStream>>) {
    let path = req.target.split('?').next().unwrap_or("");
    let q = query(&req.target);
    let head = req.method == "HEAD";
    match path {
        "/hello" => respond(
            stream,
            200,
            &[
                ("x-multi", "a".into()),
                ("x-multi", "b".into()),
                ("content-type", "text/plain; charset=utf-8".into()),
            ],
            "héllo".as_bytes(),
            head,
        ),
        "/echo" => {
            let body = json!({
                "method": req.method,
                "body": req.body,
                "ua": req.headers.get("user-agent"),
                "auth": req.headers.get("authorization"),
            });
            respond(stream, 200, &[], body.to_string().as_bytes(), head);
        }
        "/status" => {
            let code = q.get("code").and_then(|c| c.parse().ok()).unwrap_or(500);
            respond(stream, code, &[], b"status body", head);
        }
        "/redirect" => {
            let to = q.get("to").cloned().unwrap_or_else(|| "/hello".into());
            let code = q.get("code").and_then(|c| c.parse().ok()).unwrap_or(302);
            respond(stream, code, &[("location", to)], b"moved", head);
        }
        "/loop" => respond(stream, 302, &[("location", "/loop".into())], b"", head),
        "/big" => {
            let n = q.get("n").and_then(|c| c.parse().ok()).unwrap_or(0);
            respond(stream, 200, &[], &vec![97u8; n], head);
        }
        // Never answers; the client's deadline must fire.
        "/slow" => lock(hung).push(stream.try_clone().unwrap()),
        _ => respond(stream, 404, &[], b"", head),
    }
}

fn server() -> Server {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let hung: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
    let (seen2, hung2) = (Arc::clone(&seen), Arc::clone(&hung));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (seen, hung) = (Arc::clone(&seen2), Arc::clone(&hung2));
            std::thread::spawn(move || {
                if let Some(req) = read_request(&stream) {
                    lock(&seen).push(req.clone());
                    route(&stream, &req, &hung);
                }
            });
        }
    });
    Server { base, seen, hung }
}

struct Tunnel {
    target: String,
    auth: Option<String>,
}

/// A minimal `CONNECT` proxy, as corporate proxies and `HTTPS_PROXY` setups provide.
fn proxy() -> (String, Arc<Mutex<Vec<Tunnel>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let tunnels: Arc<Mutex<Vec<Tunnel>>> = Arc::default();
    let record = Arc::clone(&tunnels);
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let record = Arc::clone(&record);
            std::thread::spawn(move || {
                let Some(req) = read_request(&client) else {
                    return;
                };
                if req.method != "CONNECT" {
                    respond(&client, 405, &[], b"", false);
                    return;
                }
                lock(&record).push(Tunnel {
                    target: req.target.clone(),
                    auth: req.headers.get("proxy-authorization").cloned(),
                });
                let Ok(upstream) = TcpStream::connect(&req.target) else {
                    return;
                };
                let mut c = client.try_clone().unwrap();
                c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .unwrap();
                let (mut up_read, mut up_write) = (upstream.try_clone().unwrap(), upstream);
                let mut client_read = client.try_clone().unwrap();
                let mut client_write = client;
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut client_read, &mut up_write);
                    let _ = up_write.shutdown(Shutdown::Write);
                });
                let _ = std::io::copy(&mut up_read, &mut client_write);
                let _ = client_write.shutdown(Shutdown::Write);
            });
        }
    });
    (url, tunnels)
}

fn client() -> OsHttpClient {
    let mut options = OsHttpClientOptions::new("gitaverse-test/1.0");
    options.timeout = Some(Duration::from_secs(5));
    OsHttpClient::new(options)
}

fn req(method: HttpMethod, url: &str) -> HttpRequest {
    HttpRequest::new(method, url)
}

fn send(c: &OsHttpClient, request: &HttpRequest) -> Result<HttpResponse> {
    block_on(c.request(request, &CallOptions::default()))
}

fn body_json(r: &HttpResponse) -> Value {
    serde_json::from_slice(&r.body).unwrap()
}

#[test]
#[ignore = "real-git"]
fn gets_a_body_with_lower_cased_joined_headers_and_the_user_agent() {
    let s = server();
    let r = send(
        &client(),
        &req(HttpMethod::Get, &format!("{}/hello", s.base)),
    )
    .unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(String::from_utf8(r.body.clone()).unwrap(), "héllo");
    assert_eq!(r.headers.get("x-multi").map(String::as_str), Some("a, b"));
    assert_eq!(
        r.headers.get("content-type").map(String::as_str),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(r.url, format!("{}/hello", s.base));
    let last = lock(&s.seen).last().cloned().unwrap();
    assert_eq!(
        last.headers.get("user-agent").map(String::as_str),
        Some("gitaverse-test/1.0")
    );
}

#[test]
#[ignore = "real-git"]
fn posts_string_and_byte_bodies_caller_headers_including_secret_values_and_user_agent_win() {
    let s = server();
    let c = client();
    let mut post = req(HttpMethod::Post, &format!("{}/echo", s.base));
    post.body = Some(HttpBody::Text("payload ü".into()));
    post.headers.insert("User-Agent".into(), "custom".into());
    post.headers
        .insert("Authorization".into(), Secret::new("Bearer t0k3n").into());
    assert_eq!(
        body_json(&send(&c, &post).unwrap()),
        json!({"method": "POST", "body": "payload ü", "ua": "custom", "auth": "Bearer t0k3n"})
    );
    let mut put = req(HttpMethod::Put, &format!("{}/echo", s.base));
    put.body = Some(HttpBody::Bytes(b"raw".to_vec()));
    let v = body_json(&send(&c, &put).unwrap());
    assert_eq!(v["method"], "PUT");
    assert_eq!(v["body"], "raw");
}

#[test]
#[ignore = "real-git"]
fn head_has_an_empty_body_non_2xx_statuses_are_ok() {
    let s = server();
    let c = client();
    let head = send(&c, &req(HttpMethod::Head, &format!("{}/hello", s.base))).unwrap();
    assert!(head.body.is_empty());
    for code in [404u16, 500, 503] {
        let r = send(
            &c,
            &req(HttpMethod::Get, &format!("{}/status?code={code}", s.base)),
        )
        .unwrap();
        assert_eq!(r.status, code);
    }
}

#[test]
#[ignore = "real-git"]
fn follows_redirects_and_reports_the_final_url() {
    let s = server();
    let c = client();
    let r = send(
        &c,
        &req(HttpMethod::Get, &format!("{}/redirect?to=/hello", s.base)),
    )
    .unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.url, format!("{}/hello", s.base));
    let inner = "%2Fredirect%3Fcode%3D308%26to%3D%2Fhello";
    let chained = send(
        &c,
        &req(
            HttpMethod::Get,
            &format!("{}/redirect?code=301&to={inner}", s.base),
        ),
    )
    .unwrap();
    assert_eq!(String::from_utf8(chained.body).unwrap(), "héllo");
}

#[test]
#[ignore = "real-git"]
fn redirect_303_and_302_for_post_switch_to_get_without_a_body_307_keeps_method_and_body() {
    let s = server();
    let c = client();
    let post = |code: u16, body: &str| {
        let mut r = req(
            HttpMethod::Post,
            &format!("{}/redirect?code={code}&to=/echo", s.base),
        );
        r.body = Some(HttpBody::Text(body.into()));
        body_json(&send(&c, &r).unwrap())
    };
    let r303 = post(303, "x");
    assert_eq!(
        (r303["method"].clone(), r303["body"].clone()),
        (json!("GET"), json!(""))
    );
    assert_eq!(post(302, "x")["method"], "GET");
    let r307 = post(307, "kept");
    assert_eq!(
        (r307["method"].clone(), r307["body"].clone()),
        (json!("POST"), json!("kept"))
    );
    let head = send(
        &c,
        &req(
            HttpMethod::Head,
            &format!("{}/redirect?code=303&to=/hello", s.base),
        ),
    )
    .unwrap();
    assert_eq!(head.status, 200);
}

#[test]
#[ignore = "real-git"]
fn drops_credentials_on_a_cross_origin_redirect_but_keeps_them_on_the_same_origin() {
    let s = server();
    let c = client();
    let other = s.base.replace("127.0.0.1", "localhost");
    let with_auth = |url: String| {
        let mut r = req(HttpMethod::Get, &url);
        r.headers
            .insert("authorization".into(), Secret::new("Bearer s3cr3t").into());
        body_json(&send(&c, &r).unwrap())
    };
    let target: String =
        url::form_urlencoded::byte_serialize(format!("{other}/echo").as_bytes()).collect();
    let cross = with_auth(format!("{}/redirect?to={target}", s.base));
    assert_eq!(cross["auth"], Value::Null);
    let same = with_auth(format!("{}/redirect?to=/echo", s.base));
    assert_eq!(same["auth"], "Bearer s3cr3t");
}

#[test]
#[ignore = "real-git"]
fn can_return_the_redirect_itself() {
    let s = server();
    let mut r = req(HttpMethod::Get, &format!("{}/redirect?to=/hello", s.base));
    r.follow_redirects = false;
    let res = send(&client(), &r).unwrap();
    assert_eq!(res.status, 302);
    assert_eq!(
        res.headers.get("location").map(String::as_str),
        Some("/hello")
    );
}

#[test]
#[ignore = "real-git"]
fn fails_with_io_on_redirect_loops_and_invalid_argument_on_non_http_redirect_targets() {
    let s = server();
    let c = client();
    let e = send(&c, &req(HttpMethod::Get, &format!("{}/loop", s.base))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.message().key, "error.http.redirects");
    let ftp = send(
        &c,
        &req(
            HttpMethod::Get,
            &format!("{}/redirect?to=ftp%3A%2F%2Fx%2Fy", s.base),
        ),
    )
    .unwrap_err();
    assert_eq!(ftp.code(), ErrorCode::InvalidArgument);
}

#[test]
#[ignore = "real-git"]
fn enforces_max_response_bytes() {
    let s = server();
    let c = client();
    let mut ok = req(HttpMethod::Get, &format!("{}/big?n=1000", s.base));
    ok.max_response_bytes = Some(1000);
    assert_eq!(send(&c, &ok).unwrap().body.len(), 1000);
    let mut big = req(HttpMethod::Get, &format!("{}/big?n=5000000", s.base));
    big.max_response_bytes = Some(1000);
    let e = send(&c, &big).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(e.message().key, "error.http.tooLarge");
    let large = send(
        &c,
        &req(HttpMethod::Get, &format!("{}/big?n=5000000", s.base)),
    )
    .unwrap();
    assert_eq!(large.body.len(), 5_000_000);
}

#[test]
#[ignore = "real-git"]
fn times_out_with_timeout_call_option_and_constructor_default() {
    let s = server();
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(100)),
        ..CallOptions::default()
    };
    let slow = req(HttpMethod::Get, &format!("{}/slow", s.base));
    let e = block_on(client().request(&slow, &opts)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
    let mut options = OsHttpClientOptions::new("x");
    options.timeout = Some(Duration::from_millis(100));
    let short = OsHttpClient::new(options);
    assert_eq!(send(&short, &slow).unwrap_err().code(), ErrorCode::Timeout);
    short.dispose();
}

#[test]
#[ignore = "real-git"]
fn cancels_with_cancelled() {
    let s = server();
    let c = client();
    let opts = CallOptions::default();
    let token = opts.cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        token.cancel();
    });
    let e =
        block_on(c.request(&req(HttpMethod::Get, &format!("{}/slow", s.base)), &opts)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    canceller.join().unwrap();
    let pre = CallOptions::default();
    pre.cancel.cancel();
    let e =
        block_on(c.request(&req(HttpMethod::Get, &format!("{}/hello", s.base)), &pre)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[test]
#[ignore = "real-git"]
fn reports_a_refused_connection_as_retryable_io() {
    let port = {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let e = send(
        &client(),
        &req(HttpMethod::Get, &format!("http://127.0.0.1:{port}/")),
    )
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}

#[test]
#[ignore = "real-git"]
fn never_leaks_url_credentials_into_errors() {
    let e = send(
        &client(),
        &req(HttpMethod::Get, "http://user:hunter2@127.0.0.1:1/"),
    )
    .unwrap_err();
    let text = serde_json::to_string(&e).unwrap();
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!format!("{e:?}").contains("hunter2"));
}

#[test]
#[ignore = "real-git"]
fn fails_with_io_after_dispose() {
    // The missing-CA case runs without a server in `src/http_tests.rs`.
    let s = server();
    let disposable = OsHttpClient::new(OsHttpClientOptions::new("x"));
    let url = format!("{}/hello", s.base);
    assert!(send(&disposable, &req(HttpMethod::Get, &url)).is_ok());
    disposable.dispose();
    disposable.dispose();
    let e = send(&disposable, &req(HttpMethod::Get, &url)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
}

#[test]
#[ignore = "real-git"]
fn tunnels_requests_through_the_configured_proxy_with_proxy_credentials() {
    let s = server();
    let (proxy_url, tunnels) = proxy();
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some(proxy_url.replace("http://", "http://pu:pp@"));
    let via = OsHttpClient::new(options);
    let r = send(&via, &req(HttpMethod::Get, &format!("{}/hello", s.base))).unwrap();
    assert_eq!(String::from_utf8(r.body).unwrap(), "héllo");
    let last = lock(&tunnels).pop().unwrap();
    assert_eq!(last.target, s.base.replace("http://", ""));
    assert_eq!(last.auth.as_deref(), Some("Basic cHU6cHA="));
    via.dispose();
}

#[test]
#[ignore = "real-git"]
fn sends_percent_decoded_proxy_credentials_as_undici_does() {
    // Rust only (no TS case): undici sends `decodeURIComponent` of both parts, so a corporate
    // password with `@`, `:`, `/`, `#`, `%`, a space or non-ASCII authenticates.
    let s = server();
    let (proxy_url, tunnels) = proxy();
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some(proxy_url.replace("http://", "http://u%20s:p%40ss%3A%2F%23%25%C3%A9@"));
    let via = OsHttpClient::new(options);
    let r = send(&via, &req(HttpMethod::Get, &format!("{}/hello", s.base))).unwrap();
    assert_eq!(r.status, 200);
    let last = lock(&tunnels).pop().unwrap();
    // base64("u s:p@ss:/#%é")
    assert_eq!(last.auth.as_deref(), Some("Basic dSBzOnBAc3M6LyMlw6k="));
    via.dispose();
}

#[test]
#[ignore = "real-git"]
fn tunnels_https_through_the_proxy_and_speaks_tls_inside_the_tunnel() {
    // The target is the plain HTTP server: a TLS client hello inside the tunnel gets no valid
    // answer, so the request fails (a plaintext request would have returned 200).
    let s = server();
    let (proxy_url, tunnels) = proxy();
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some(proxy_url);
    let via = OsHttpClient::new(options);
    let target = s.base.replace("http://", "https://");
    let e = send(&via, &req(HttpMethod::Get, &format!("{target}/hello"))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    let last = lock(&tunnels).pop().unwrap();
    assert_eq!(last.target, s.base.replace("http://", ""));
    assert_eq!(last.auth, None);
    via.dispose();
}

#[test]
#[ignore = "real-git"]
fn honours_the_deadline_through_the_proxy() {
    let s = server();
    let (proxy_url, _tunnels) = proxy();
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some(proxy_url);
    options.timeout = Some(Duration::from_millis(150));
    let via = OsHttpClient::new(options);
    let e = send(&via, &req(HttpMethod::Get, &format!("{}/slow", s.base))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
}

#[test]
#[ignore = "real-git"]
fn a_dead_proxy_is_a_retryable_io_error() {
    let s = server();
    let mut options = OsHttpClientOptions::new("x");
    options.proxy = Some("http://127.0.0.1:1".into());
    options.timeout = Some(Duration::from_secs(2));
    let dead = OsHttpClient::new(options);
    let e = send(&dead, &req(HttpMethod::Get, &format!("{}/hello", s.base))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}
