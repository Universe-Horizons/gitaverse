//! Port of `socket.int.test.ts`: integration over a real socket. A loopback HTTP server bound
//! to 127.0.0.1 (ephemeral port) mimics a Data Center installation under a `/stash` context
//! path; the provider talks to it through the test HTTP client of `gitaverse-hosting-common`.
//! Marked `#[ignore = "real-git"]` like every test that opens real sockets.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::TcpListener;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_adapter_hosting_bitbucket_dc::{RetryOptions, create_bitbucket_dc_provider};
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, RecordedRequest, Reply, TestHttpClient,
};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, Result, Secret};
use gitaverse_ports::{
    ClockPort, HostedRepoId, HostingProviderPort, HttpClientPort, ProviderContext, ProviderFactory,
    TokenSource,
};
use gitaverse_testing::FakeClock;
use serde_json::json;

struct Token(Option<&'static str>);

impl TokenSource for Token {
    fn token<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        let result = opts.cancel.check().map(|()| self.0.map(Secret::new));
        Box::pin(std::future::ready(result))
    }
}

fn json_reply(status: u16, body: &serde_json::Value) -> Reply {
    LoopbackResponse::new(status)
        .header("content-type", "application/json")
        .json(body)
        .into()
}

fn handler(base: &OnceLock<String>, req: &RecordedRequest) -> Reply {
    match req.path() {
        "/stash/plugins/servlet/applinks/whoami" => LoopbackResponse::new(200)
            .header("content-type", "application/json")
            .header("x-ausername", "ann")
            .body("ann")
            .into(),
        "/stash/rest/api/1.0/users/ann" => json_reply(
            200,
            &json!({ "name": "ann", "slug": "ann", "displayName": "Ann" }),
        ),
        "/stash/rest/api/1.0/projects/PRJ/repos/app" => json_reply(
            200,
            &json!({ "slug": "app", "project": { "key": "PRJ" }, "public": false }),
        ),
        "/stash/rest/api/1.0/projects/PRJ/repos/app/branches/default" => {
            json_reply(200, &json!({ "displayId": "trunk" }))
        }
        "/stash/rest/api/1.0/projects/PRJ/repos/slow" => Reply::Hang,
        "/stash/rest/api/1.0/projects/PRJ/repos/moved" => LoopbackResponse::new(302)
            .header(
                "location",
                &format!("{}/stash/login", base.get().map_or("", String::as_str)),
            )
            .into(),
        _ => json_reply(
            404,
            &json!({ "errors": [{ "message": "nope", "exceptionName": "x.NoSuch" }] }),
        ),
    }
}

fn start() -> LoopbackServer {
    let base = Arc::new(OnceLock::new());
    let handler_base = Arc::clone(&base);
    let server = LoopbackServer::start(move |req| handler(&handler_base, req)).unwrap();
    base.set(server.base_url().to_owned()).unwrap();
    server
}

fn provider(base_url: String, token: Option<&'static str>) -> Arc<dyn HostingProviderPort> {
    create_bitbucket_dc_provider(RetryOptions {
        max_attempts: 1,
        ..RetryOptions::default()
    })
    .create(ProviderContext {
        http: Arc::new(TestHttpClient::new()) as Arc<dyn HttpClientPort>,
        clock: Arc::new(FakeClock::new()) as Arc<dyn ClockPort>,
        host: "127.0.0.1".to_owned(),
        base_url: Some(base_url),
        token: Arc::new(Token(token)),
    })
}

fn stash(server: &LoopbackServer) -> Arc<dyn HostingProviderPort> {
    provider(
        format!("{}/stash", server.base_url()),
        Some("fake-socket-token"),
    )
}

fn id(name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "127.0.0.1".to_owned(),
        owner: "PRJ".to_owned(),
        name: name.to_owned(),
    }
}

fn none() -> CallOptions {
    CallOptions::default()
}

#[test]
#[ignore = "real-git"]
fn reads_the_current_user_and_a_repository_through_the_context_path() {
    let server = start();
    let p = stash(&server);
    assert_eq!(block_on(p.current_user(&none())).unwrap().login, "ann");
    let repo = block_on(p.repo(&id("app"), &none())).unwrap();
    assert_eq!(repo.default_branch.as_deref(), Some("trunk"));
    let seen = server.requests();
    assert!(seen.iter().all(|s| s.target.starts_with("/stash/")));
    assert!(
        seen.iter()
            .all(|s| s.header("authorization") == Some("Bearer fake-socket-token"))
    );
}

#[test]
#[ignore = "real-git"]
fn maps_a_404_body_to_not_found() {
    let server = start();
    let r = block_on(stash(&server).repo(&id("missing"), &none()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::NotFound);
}

#[test]
#[ignore = "real-git"]
fn does_not_follow_redirects_login_redirect_is_auth_failed() {
    let server = start();
    let before = server.requests().len();
    let r = block_on(stash(&server).repo(&id("moved"), &none()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::AuthFailed);
    assert_eq!(server.requests().len() - before, 1);
}

#[test]
#[ignore = "real-git"]
fn a_timeout_is_timeout_and_an_abort_is_cancelled() {
    let server = start();
    let p = stash(&server);
    let deadline = CallOptions {
        timeout: Some(Duration::from_millis(50)),
        ..CallOptions::default()
    };
    let t = block_on(p.repo(&id("slow"), &deadline));
    assert_eq!(t.unwrap_err().code(), ErrorCode::Timeout);
    let cancel = CancellationToken::new();
    let aborter = {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            cancel.cancel();
        })
    };
    let c = block_on(p.repo(&id("slow"), &CallOptions::with_cancel(cancel)));
    aborter.join().unwrap();
    assert_eq!(c.unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
#[ignore = "real-git"]
fn a_refused_connection_is_a_retryable_io_error() {
    let port = {
        let dead = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        dead.local_addr().unwrap().port()
    };
    let p = provider(format!("http://127.0.0.1:{port}"), None);
    let e = block_on(p.repo(&id("app"), &none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}
