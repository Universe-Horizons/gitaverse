//! Port of `gitea.int.test.ts`: the adapter over a real HTTP stack.
//!
//! - Recorded HTTP (TS undici `MockAgent`): [`RecordedHttp`] turns every request into what a
//!   wire carries (lower-case header names, secrets as plain text, a text body) and answers it
//!   from the in-memory Gitea; requests to any other origin fail as a blocked network.
//! - Local server (TS `node:http` on 127.0.0.1): the same in-memory Gitea behind
//!   `LoopbackServer`, reached with `TestHttpClient` over real sockets. These tests are marked
//!   `#[ignore = "real-git"]` (the marker of tests that use real sockets or processes).
//!
//! No external network is ever touched.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

mod support;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_adapter_hosting_gitea::GiteaProviderFactory;
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, RecordedRequest, Reply, TestHttpClient,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{
    ClockPort, HeaderValue, HostedIssueQuery, HostedIssueStateFilter, HostedMergeMethod,
    HostedMergeSpec, HostedPageQuery, HostedPrHead, HostedPrQuery, HostedPrSpec, HostedPrState,
    HostedRepoId, HostedReviewEvent, HostedReviewSpec, HostedReviewState, HostingProviderPort,
    HttpBody, HttpClientPort, HttpMethod, HttpRequest, HttpResponse, ProviderContext,
    ProviderFactory,
};
use gitaverse_testing::FakeClock;
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use support::fake_gitea::{FakeGitea, IssueSpec, PullSpec, RepoOptions};
use support::{
    BOB_TOKEN, GOOD_TOKEN, HOST, StaticToken, code, contract_world, drive, fail, header, none,
    query_of, reason, val,
};
use url::Url;

// ---------------------------------------------------------------------------------------------
// Recorded HTTP (TS undici MockAgent)
// ---------------------------------------------------------------------------------------------

/// The port of `mockedHttp(world)` plus `UndiciHttpClient`: requests to the world's origin are
/// answered by the world as they would arrive over the wire; any other origin is a blocked
/// network (retryable `Io`); a body above `max_response_bytes` is `Io`.
struct RecordedHttp {
    world: Arc<FakeGitea>,
}

fn net_error(name: &str) -> AppError {
    AppError::new(
        ErrorCode::Io,
        Message::new("test.network", "network failure: {name}").with_param("name", name.to_owned()),
    )
    .retryable(true)
}

impl RecordedHttp {
    fn serve(&self, req: &HttpRequest, opts: &CallOptions) -> Result<HttpResponse> {
        opts.cancel.check()?;
        let origin = |u: &str| Url::parse(u).map(|u| u.origin().ascii_serialization());
        if origin(&req.url).ok() != origin(&self.world.origin).ok() {
            return Err(net_error("MockNotMatchedError"));
        }
        let mut wire = HttpRequest::new(req.method, req.url.clone());
        wire.follow_redirects = false;
        for (k, v) in &req.headers {
            let text = match v {
                HeaderValue::Plain(p) => p.clone(),
                HeaderValue::Secret(s) => s.expose().to_owned(),
            };
            wire.headers
                .insert(k.to_ascii_lowercase(), HeaderValue::Plain(text));
        }
        wire.body = req
            .body
            .as_ref()
            .map(|b| HttpBody::Text(String::from_utf8_lossy(b.as_bytes()).into_owned()));
        let r = self.world.handle(&wire);
        let body = r.body.into_bytes();
        if req
            .max_response_bytes
            .is_some_and(|max| body.len() as u64 > max)
        {
            return Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.tooLarge", "too large"),
            ));
        }
        let mut headers = BTreeMap::new();
        for (k, v) in r.headers {
            headers
                .entry(k.to_ascii_lowercase())
                .and_modify(|x: &mut String| {
                    x.push_str(", ");
                    x.push_str(&v);
                })
                .or_insert(v);
        }
        Ok(HttpResponse {
            status: r.status,
            headers,
            body,
            url: req.url.clone(),
        })
    }
}

impl HttpClientPort for RecordedHttp {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(std::future::ready(self.serve(request, opts)))
    }
}

fn mocked_http(world: &Arc<FakeGitea>) -> Arc<dyn HttpClientPort> {
    Arc::new(RecordedHttp {
        world: Arc::clone(world),
    })
}

fn connect(
    http: Arc<dyn HttpClientPort>,
    host: &str,
    token: Option<&str>,
    base_url: Option<&str>,
    clock: &FakeClock,
) -> Arc<dyn HostingProviderPort> {
    GiteaProviderFactory::new().create(ProviderContext {
        http,
        clock: Arc::new(clock.clone()) as Arc<dyn ClockPort>,
        host: host.to_owned(),
        base_url: base_url.map(str::to_owned),
        token: Arc::new(StaticToken::new(token)),
    })
}

fn subject() -> HostingContractSubject {
    let w = contract_world();
    let client = mocked_http(&w.world);
    let limited = mocked_http(&w.limited);
    let clock = FakeClock::new();
    HostingContractSubject {
        provider: connect(Arc::clone(&client), HOST, Some(GOOD_TOKEN), None, &clock),
        anonymous: Some(connect(Arc::clone(&client), HOST, None, None, &clock)),
        bad_token: Some(connect(
            Arc::clone(&client),
            HOST,
            Some("fake-wrong-token"),
            None,
            &clock,
        )),
        rate_limited: Some(connect(limited, HOST, Some(GOOD_TOKEN), None, &clock)),
        host: HOST.to_owned(),
        login: "ann".to_owned(),
        repo: w.repo,
        missing_repo: w.missing_repo,
        open_pr: w.open_pr,
        open_issue: w.open_issue,
        mutable: true,
        issues: IssueSupport::Supported,
    }
}

gitaverse_testing::hosting_provider_contract!(gitea_recorded_http, async || subject());

fn repo() -> HostedRepoId {
    HostedRepoId {
        host: HOST.to_owned(),
        owner: "acme".to_owned(),
        name: "app".to_owned(),
    }
}

#[test]
fn through_recorded_http_sends_the_token_header_the_json_body_and_the_query_string_on_the_wire() {
    let w = contract_world();
    let clock = FakeClock::new();
    let p = connect(mocked_http(&w.world), HOST, Some(GOOD_TOKEN), None, &clock);
    let q = HostedIssueQuery {
        page: HostedPageQuery {
            cursor: None,
            per_page: Some(5),
        },
        state: Some(HostedIssueStateFilter::All),
        search: Some("a&b é".to_owned()),
        ..HostedIssueQuery::default()
    };
    val(drive(p.issues().list(&repo(), &q, &none()), &clock));
    let req = w.world.requests().pop().unwrap();
    assert_eq!(
        header(&req, "authorization"),
        Some(format!("token {GOOD_TOKEN}"))
    );
    assert!(matches!(
        req.headers.get("authorization"),
        Some(HeaderValue::Plain(_))
    ));
    assert_eq!(query_of(&req, "q").as_deref(), Some("a&b é"));
    assert_eq!(query_of(&req, "limit").as_deref(), Some("5"));
    assert_eq!(query_of(&req, "type").as_deref(), Some("issues"));
}

#[test]
fn through_recorded_http_paginates_with_real_link_headers_across_several_pages() {
    let w = contract_world();
    for i in 10..30 {
        w.world.add_issue("acme/app", IssueSpec::number(i));
    }
    let clock = FakeClock::new();
    let p = connect(mocked_http(&w.world), HOST, Some(GOOD_TOKEN), None, &clock);
    let mut seen: Vec<u64> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let q = HostedIssueQuery {
            page: HostedPageQuery {
                cursor: cursor.clone(),
                per_page: Some(7),
            },
            state: Some(HostedIssueStateFilter::All),
            ..HostedIssueQuery::default()
        };
        let page = val(drive(p.issues().list(&repo(), &q, &none()), &clock));
        seen.extend(page.items.iter().map(|i| i.number));
        match page.next_cursor {
            None => break,
            Some(c) => cursor = Some(c),
        }
    }
    let mut unique = seen.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), seen.len());
    assert_eq!(seen.len(), 21);
}

#[test]
fn through_recorded_http_transports_unicode_crlf_and_a_multi_megabyte_diff_byte_exactly() {
    let w = contract_world();
    let diff = format!(
        "diff --git a/日本.txt b/日本.txt\r\n{}",
        "+Zeile ü\r\n".repeat(400_000)
    );
    w.world
        .add_pull("acme/app", PullSpec::number(9).diff(&diff));
    let clock = FakeClock::new();
    let p = connect(mocked_http(&w.world), HOST, Some(GOOD_TOKEN), None, &clock);
    assert_eq!(
        val(drive(p.pull_requests().diff(&repo(), 9, &none()), &clock)),
        diff
    );
}

#[test]
fn through_recorded_http_a_rate_limit_travels_as_a_retryable_io_with_the_retry_after_value() {
    let w = contract_world();
    w.world.set_rate_limit_next(3600);
    let clock = FakeClock::new();
    let p = connect(mocked_http(&w.world), HOST, Some(GOOD_TOKEN), None, &clock);
    let r = drive(p.repo(&repo(), &none()), &clock);
    assert_eq!(reason(&r).as_deref(), Some("rateLimited"));
    assert_eq!(
        fail(r)
            .details()
            .get("retryAfterMs")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(3_600_000)
    );
}

#[test]
fn through_recorded_http_a_full_review_flow_create_pr_request_review_approve_as_the_reviewer_merge()
{
    let w = contract_world();
    w.world.add_branch("acme/app", "topic");
    let client = mocked_http(&w.world);
    let clock = FakeClock::new();
    let ann = connect(Arc::clone(&client), HOST, Some(GOOD_TOKEN), None, &clock);
    let bob = connect(client, HOST, Some(BOB_TOKEN), None, &clock);
    let spec = HostedPrSpec {
        title: "Flow".to_owned(),
        body: String::new(),
        head: HostedPrHead {
            branch: "topic".to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        draft: false,
        reviewers: vec!["bob".to_owned()],
        assignees: Vec::new(),
        labels: Vec::new(),
    };
    let pr = val(drive(
        ann.pull_requests().create(&repo(), &spec, &none()),
        &clock,
    ));
    assert_eq!(pr.review_state, HostedReviewState::ReviewRequired);
    let approve = HostedReviewSpec {
        event: HostedReviewEvent::Approve,
        body: "LGTM".to_owned(),
        comments: Vec::new(),
    };
    val(drive(
        bob.pull_requests()
            .review(&repo(), pr.number, &approve, &none()),
        &clock,
    ));
    let after = val(drive(
        ann.pull_requests().get(&repo(), pr.number, &none()),
        &clock,
    ));
    assert_eq!(after.review_state, HostedReviewState::Approved);
    let merge = HostedMergeSpec {
        expected_head_sha: Some(after.head.sha.clone()),
        ..HostedMergeSpec::new(HostedMergeMethod::Squash)
    };
    let merged = val(drive(
        ann.pull_requests()
            .merge(&repo(), pr.number, &merge, &none()),
        &clock,
    ));
    assert!(merged.merged);
    assert_eq!(
        val(drive(
            ann.pull_requests().get(&repo(), pr.number, &none()),
            &clock
        ))
        .state,
        HostedPrState::Merged
    );
}

#[test]
fn through_recorded_http_a_blocked_network_no_interceptor_for_the_origin_is_a_retryable_io_not_an_exception()
 {
    let w = contract_world();
    let clock = FakeClock::new();
    let p = connect(
        mocked_http(&w.world),
        "other.example.test",
        Some(GOOD_TOKEN),
        None,
        &clock,
    );
    let other = HostedRepoId {
        host: "other.example.test".to_owned(),
        owner: "a".to_owned(),
        name: "b".to_owned(),
    };
    let r = drive(p.repo(&other, &none()), &clock);
    assert_eq!(code(&r), "Io");
    assert!(fail(r).is_retryable());
}

// ---------------------------------------------------------------------------------------------
// Local server on 127.0.0.1
// ---------------------------------------------------------------------------------------------

fn method_of(token: &str) -> HttpMethod {
    match token {
        "HEAD" => HttpMethod::Head,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "PATCH" => HttpMethod::Patch,
        "DELETE" => HttpMethod::Delete,
        _ => HttpMethod::Get,
    }
}

/// TS `localWorld()`: the in-memory Gitea behind a loopback server, with `ann` and `bob`.
fn local_world() -> (LoopbackServer, Arc<FakeGitea>) {
    let holder: Arc<OnceLock<(String, Arc<FakeGitea>)>> = Arc::new(OnceLock::new());
    let h = Arc::clone(&holder);
    let server = LoopbackServer::start(move |req: &RecordedRequest| {
        let (origin, world) = h.get().expect("server used before setup");
        let mut wire = HttpRequest::new(method_of(&req.method), format!("{origin}{}", req.target));
        for (k, v) in &req.headers {
            wire.headers
                .insert(k.clone(), HeaderValue::Plain(v.clone()));
        }
        if !req.body.is_empty() {
            wire.body = Some(HttpBody::Text(req.body_text()));
        }
        let r = world.handle(&wire);
        let mut res = LoopbackResponse::new(r.status).body(r.body);
        for (k, v) in &r.headers {
            res = res.header(k, v);
        }
        Reply::Respond(res)
    })
    .unwrap();
    let origin = server.base_url().to_owned();
    let world = Arc::new(FakeGitea::with_origin(&server.host(), &origin));
    world.add_user("ann", GOOD_TOKEN);
    world.add_user("bob", BOB_TOKEN);
    assert!(holder.set((origin, Arc::clone(&world))).is_ok());
    (server, world)
}

fn wire() -> Arc<dyn HttpClientPort> {
    Arc::new(TestHttpClient::new())
}

/// Runs `fut` while a helper thread advances `clock` by 5 s every 10 ms (TS `settle`), so
/// retry back-offs elapse while real I/O happens.
fn settle<F: Future>(fut: F, clock: &FakeClock) -> F::Output {
    let done = Arc::new(AtomicBool::new(false));
    let ticker = {
        let done = Arc::clone(&done);
        let clock = clock.clone();
        thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(10));
                clock.advance(Duration::from_secs(5));
            }
        })
    };
    let out = block_on(fut);
    done.store(true, Ordering::SeqCst);
    ticker.join().unwrap();
    out
}

#[test]
#[ignore = "real-git"]
fn local_server_lists_creates_and_merges_over_real_sockets() {
    let (server, world) = local_world();
    let r = world.add_repo("acme", "app", RepoOptions::default());
    world.add_branch(&r, "topic");
    let origin = server.base_url().to_owned();
    let host = server.host();
    let clock = FakeClock::new();
    let p = connect(wire(), &host, Some(GOOD_TOKEN), Some(&origin), &clock);
    let id = HostedRepoId {
        host: host.clone(),
        owner: "acme".to_owned(),
        name: "app".to_owned(),
    };
    assert_eq!(val(block_on(p.current_user(&none()))).login, "ann");
    assert_eq!(
        val(block_on(p.repo(&id, &none()))).https_clone_url,
        format!("{origin}/acme/app.git")
    );
    let spec = HostedPrSpec {
        title: "Real socket 🚀".to_owned(),
        body: "a\r\nb".to_owned(),
        head: HostedPrHead {
            branch: "topic".to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        ..HostedPrSpec::default()
    };
    let pr = val(block_on(p.pull_requests().create(&id, &spec, &none())));
    assert_eq!(pr.title, "Real socket 🚀");
    assert_eq!(
        val(block_on(p.pull_requests().list(
            &id,
            &HostedPrQuery::default(),
            &none()
        )))
        .items
        .len(),
        1
    );
    assert!(
        val(block_on(p.pull_requests().merge(
            &id,
            pr.number,
            &HostedMergeSpec::new(HostedMergeMethod::Merge),
            &none()
        )))
        .merged
    );
    assert_eq!(
        code(&block_on(p.pull_requests().get(&id, 4242, &none()))),
        "NotFound"
    );
}

#[test]
#[ignore = "real-git"]
fn local_server_a_refused_connection_nothing_listening_is_a_retryable_io() {
    let dead = LoopbackServer::start(|_| Reply::Close).unwrap();
    let origin = dead.base_url().to_owned();
    let host = dead.host();
    drop(dead);
    let clock = FakeClock::new();
    let p = connect(wire(), &host, Some(GOOD_TOKEN), Some(&origin), &clock);
    let id = HostedRepoId {
        host,
        owner: "a".to_owned(),
        name: "b".to_owned(),
    };
    let r = settle(p.repo(&id, &none()), &clock);
    assert_eq!(code(&r), "Io");
    assert!(fail(r).is_retryable());
}

#[test]
#[ignore = "real-git"]
fn local_server_aborting_while_the_server_is_slow_returns_cancelled_promptly() {
    let server = LoopbackServer::start(|_| Reply::Hang).unwrap();
    let origin = server.base_url().to_owned();
    let host = server.host();
    let clock = FakeClock::new();
    let p = connect(wire(), &host, Some(GOOD_TOKEN), Some(&origin), &clock);
    let token = CancellationToken::new();
    let t = token.clone();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        t.cancel();
    });
    let id = HostedRepoId {
        host,
        owner: "a".to_owned(),
        name: "b".to_owned(),
    };
    let r = block_on(p.repo(&id, &CallOptions::with_cancel(token)));
    canceller.join().unwrap();
    assert_eq!(code(&r), "Cancelled");
}

#[test]
#[ignore = "real-git"]
fn local_server_a_deadline_while_the_server_is_slow_returns_timeout() {
    let server = LoopbackServer::start(|_| Reply::Hang).unwrap();
    let origin = server.base_url().to_owned();
    let host = server.host();
    let clock = FakeClock::new();
    let p = connect(wire(), &host, Some(GOOD_TOKEN), Some(&origin), &clock);
    let id = HostedRepoId {
        host,
        owner: "a".to_owned(),
        name: "b".to_owned(),
    };
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(100)),
        ..CallOptions::default()
    };
    assert_eq!(code(&block_on(p.repo(&id, &opts))), "Timeout");
}

#[test]
#[ignore = "real-git"]
fn local_server_a_redirect_to_another_origin_is_refused_and_the_other_server_never_sees_the_token()
{
    let stolen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s = Arc::clone(&stolen);
    let evil = LoopbackServer::start(move |req| {
        s.lock()
            .unwrap()
            .push(req.header("authorization").unwrap_or_default().to_owned());
        Reply::Respond(LoopbackResponse::new(200).body("{}"))
    })
    .unwrap();
    let steal = evil.url("/steal");
    let server = LoopbackServer::start(move |_| {
        Reply::Respond(LoopbackResponse::new(302).header("location", &steal))
    })
    .unwrap();
    let origin = server.base_url().to_owned();
    let host = server.host();
    let clock = FakeClock::new();
    let p = connect(wire(), &host, Some(GOOD_TOKEN), Some(&origin), &clock);
    let id = HostedRepoId {
        host,
        owner: "a".to_owned(),
        name: "b".to_owned(),
    };
    assert_eq!(code(&block_on(p.repo(&id, &none()))), "Io");
    assert!(stolen.lock().unwrap().is_empty());
    assert!(evil.requests().is_empty());
}

#[test]
#[ignore = "real-git"]
fn local_server_a_server_that_answers_garbage_html_login_page_gives_parse_error() {
    let server = LoopbackServer::start(|_| {
        Reply::Respond(
            LoopbackResponse::new(200)
                .header("content-type", "text/html")
                .body("<html>Sign in</html>"),
        )
    })
    .unwrap();
    let origin = server.base_url().to_owned();
    let host = server.host();
    let clock = FakeClock::new();
    let p = connect(wire(), &host, Some(GOOD_TOKEN), Some(&origin), &clock);
    let id = HostedRepoId {
        host,
        owner: "a".to_owned(),
        name: "b".to_owned(),
    };
    assert_eq!(code(&block_on(p.repo(&id, &none()))), "ParseError");
}

#[test]
#[ignore = "real-git"]
fn local_server_a_transient_502_is_retried_over_the_wire_fake_clock_advances() {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = Arc::clone(&hits);
    let server = LoopbackServer::start(move |_| {
        if h.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::Respond(LoopbackResponse::new(502))
        } else {
            Reply::Respond(LoopbackResponse::new(200).json(&serde_json::json!({
                "name": "b",
                "owner": { "login": "a" },
                "full_name": "a/b",
                "default_branch": "main",
            })))
        }
    })
    .unwrap();
    let origin = server.base_url().to_owned();
    let host = server.host();
    let clock = FakeClock::new();
    let p = connect(wire(), &host, Some(GOOD_TOKEN), Some(&origin), &clock);
    let id = HostedRepoId {
        host,
        owner: "a".to_owned(),
        name: "b".to_owned(),
    };
    // The first request needs real I/O before the retry timer exists.
    let advancer = {
        let clock = clock.clone();
        thread::spawn(move || {
            for _ in 0..2000 {
                if clock.pending_timers() > 0 {
                    clock.advance(Duration::from_millis(250));
                    return true;
                }
                thread::sleep(Duration::from_millis(5));
            }
            false
        })
    };
    let r = block_on(p.repo(&id, &none()));
    assert!(advancer.join().unwrap(), "the retry timer never appeared");
    assert_eq!(val(r).id.name, "b");
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}
