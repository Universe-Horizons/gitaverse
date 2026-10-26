//! Port of `azure.contract.int.test.ts`: the shared `HostingProviderPort` contract
//! (a) through `FakeHttpClient` routing only the Azure DevOps Services origins to the in-memory
//! Azure (the TS undici `MockAgent` with network access disabled), and (b) through the plain-HTTP
//! test client against a real loopback server (`127.0.0.1`, ephemeral port) playing a
//! self-hosted server. The loopback tests open sockets and are `#[ignore = "real-git"]`; no
//! external service is contacted.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_adapter_hosting_azure::{AzureProvider, AzureProviderOptions, create_azure_provider};
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, RecordedRequest, Reply, TestHttpClient,
};
use gitaverse_kernel::{CallOptions, CancellationToken};
use gitaverse_ports::{
    HostedPrQuery, HostedRepoId, HostingProviderPort, HttpBody, HttpClientPort, HttpMethod,
    HttpRequest, ProviderContext,
};
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use gitaverse_testing::{FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpRouteAnswer};
use smol::block_on;
use support::fake_azure::FakeChange;
use support::{FAKE_TOKEN, FakeAzure, ImmediateClock, StaticToken, code, fast_retry, repo};

fn provider(
    http: Arc<dyn HttpClientPort>,
    host: &str,
    token: Option<&str>,
    base_url: Option<&str>,
) -> AzureProvider {
    let ctx = ProviderContext {
        http,
        clock: Arc::new(ImmediateClock::new()),
        host: host.into(),
        base_url: base_url.map(str::to_owned),
        token: Arc::new(StaticToken(token.map(str::to_owned))),
    };
    create_azure_provider(
        &ctx,
        AzureProviderOptions {
            retry: fast_retry(),
        },
    )
}

/// A `FakeHttpClient` whose Azure origins answer from `azure`; every other origin is refused
/// (TS `MockAgent` with `disableNetConnect`).
fn mock_agent(azure: &FakeAzure) -> Arc<FakeHttpClient> {
    let http = Arc::new(FakeHttpClient::new());
    for origin in [
        "https://dev.azure.com/",
        "https://vssps.dev.azure.com/",
        "https://app.vssps.visualstudio.com/",
    ] {
        let fake = azure.clone();
        http.route(
            HttpMatcher::predicate(move |r| r.url.starts_with(origin)),
            HttpRouteAnswer::from_fn(move |r| fake.handle(r).into()),
        );
    }
    http
}

gitaverse_testing::hosting_provider_contract!(azure_over_mock_agent_saas_hosts, async || {
    let azure = FakeAzure::new();
    let http = mock_agent(&azure);
    let limited = FakeAzure::new();
    let limited_http = mock_agent(&limited);
    limited.inject(
        |_, _| true,
        || {
            Some(
                FakeHttpResponse::status(429)
                    .header("retry-after", "60")
                    .body(r#"{"message":"TF400733"}"#),
            )
        },
        false,
    );
    let make = |token| {
        provider(
            Arc::clone(&http) as Arc<dyn HttpClientPort>,
            "dev.azure.com",
            token,
            None,
        )
    };
    HostingContractSubject {
        provider: Arc::new(make(Some(FAKE_TOKEN))),
        anonymous: Some(Arc::new(make(None))),
        bad_token: Some(Arc::new(make(Some("wrong")))),
        rate_limited: Some(Arc::new(provider(
            limited_http,
            "dev.azure.com",
            Some(FAKE_TOKEN),
            None,
        ))),
        host: "dev.azure.com".into(),
        login: "ada@example.com".into(),
        repo: repo(),
        missing_repo: HostedRepoId {
            name: "ghost".into(),
            ..repo()
        },
        open_pr: 7,
        open_issue: 12,
        mutable: true,
        issues: IssueSupport::Supported,
    }
});

#[test]
fn mock_agent_hygiene_refuses_real_network_access() {
    let azure = FakeAzure::new();
    let http = mock_agent(&azure);
    let req = HttpRequest::new(HttpMethod::Get, "https://example.com/");
    let r = block_on(http.request(&req, &CallOptions::default()));
    assert!(r.is_err());
}

// --- loopback server (Azure DevOps Server style) ----------------------------------------------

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

/// Serves `req` from `azure`, as the TS `createServer` handler does.
fn serve(azure: &FakeAzure, req: &RecordedRequest, target: &str) -> Reply {
    let mut http = HttpRequest::new(method_of(&req.method), format!("http://127.0.0.1{target}"));
    for (k, v) in &req.headers {
        http.headers.insert(k.clone(), v.as_str().into());
    }
    if !req.body.is_empty() {
        http.body = Some(HttpBody::Text(req.body_text()));
    }
    let out = azure.handle(&http);
    let mut res = LoopbackResponse::new(out.status).body(out.body);
    for (k, v) in &out.headers {
        res = res.header(k, v);
    }
    res.into()
}

/// A loopback server whose requests go through `hook` first (`None`: serve from the fake).
struct Loopback {
    server: LoopbackServer,
    azure: FakeAzure,
}

impl Loopback {
    fn start(hook: impl Fn(&RecordedRequest) -> Option<Reply> + Send + Sync + 'static) -> Self {
        let azure = FakeAzure::new();
        let fake = azure.clone();
        let server = LoopbackServer::start(move |req| {
            hook(req).unwrap_or_else(|| serve(&fake, req, &req.target))
        })
        .unwrap();
        Self { server, azure }
    }

    fn host(&self) -> String {
        self.server.host()
    }

    fn make(&self, token: Option<&str>) -> AzureProvider {
        provider(
            Arc::new(TestHttpClient::new()),
            &self.host(),
            token,
            Some(self.server.base_url()),
        )
    }

    fn repo(&self) -> HostedRepoId {
        HostedRepoId {
            host: self.host(),
            owner: "acme/Web".into(),
            name: "app".into(),
        }
    }

    fn subject(&self) -> HostingContractSubject {
        HostingContractSubject {
            provider: Arc::new(self.make(Some(FAKE_TOKEN))),
            anonymous: Some(Arc::new(self.make(None))),
            bad_token: Some(Arc::new(self.make(Some("wrong")))),
            rate_limited: None,
            host: self.host(),
            login: "ada@example.com".into(),
            repo: self.repo(),
            missing_repo: HostedRepoId {
                name: "ghost".into(),
                ..self.repo()
            },
            open_pr: 7,
            open_issue: 12,
            mutable: true,
            issues: IssueSupport::Supported,
        }
    }
}

/// Binds the contract to the loopback server, one ignored test per case (the shared binding
/// macro makes plain tests; these open sockets).
/// [`the_loopback_binding_covers_every_contract_case`] keeps the case list in step with the suite.
macro_rules! loopback_contract {
    ($($case:ident),+ $(,)?) => {
        const LOOPBACK_CASES: &[&str] = &[$(stringify!($case)),+];
        mod azure_over_a_real_loopback_server {
            use super::*;
            $(
                #[test]
                #[ignore = "real-git"]
                fn $case() {
                    let loopback = Loopback::start(|_| None);
                    block_on(gitaverse_testing::contracts::hosting_provider::$case(
                        loopback.subject(),
                    ));
                }
            )+
        }
    };
}

loopback_contract!(
    has_an_id_and_matches_its_own_host,
    current_user_returns_the_authenticated_login,
    a_refused_token_is_auth_failed_anonymous_current_user_is_auth_failed,
    repo_maps_the_repository_a_missing_one_is_not_found,
    lists_open_pull_requests_including_the_known_one_all_open,
    paginates_with_an_opaque_cursor_pages_do_not_overlap,
    gets_a_pull_request_with_both_sides_a_missing_number_is_not_found,
    returns_the_unified_diff_of_a_pull_request,
    lists_and_gets_issues,
    reports_ci_status_with_a_known_state,
    lists_pr_templates_possibly_none,
    a_cancelled_token_is_cancelled,
    rate_limits_are_retryable_io_with_reason_and_retry_after_ms,
    creates_a_pull_request_and_refuses_a_duplicate_mutable,
    merges_with_a_head_guard_mutable,
    creates_and_updates_an_issue_mutable,
);

#[test]
fn the_loopback_binding_covers_every_contract_case() {
    assert_eq!(
        LOOPBACK_CASES,
        gitaverse_testing::contracts::hosting_provider::CASES
    );
}

fn none() -> CallOptions {
    CallOptions::default()
}

#[test]
#[ignore = "real-git"]
fn retries_a_transient_503_over_the_wire_and_then_succeeds() {
    let n = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&n);
    let lb = Loopback::start(move |_| {
        if seen.fetch_add(1, Ordering::SeqCst) + 1 > 2 {
            return None;
        }
        Some(
            LoopbackResponse::new(503)
                .header("content-type", "application/json")
                .body(r#"{"message":"busy"}"#)
                .into(),
        )
    });
    let r = block_on(lb.make(Some(FAKE_TOKEN)).repo(&lb.repo(), &none()));
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(n.load(Ordering::SeqCst), 3);
}

#[test]
#[ignore = "real-git"]
fn honours_retry_after_on_429_over_the_wire() {
    let n = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&n);
    let lb = Loopback::start(move |_| {
        if seen.fetch_add(1, Ordering::SeqCst) + 1 > 1 {
            return None;
        }
        Some(LoopbackResponse::new(429).header("retry-after", "1").into())
    });
    assert!(block_on(lb.make(Some(FAKE_TOKEN)).repo(&lb.repo(), &none())).is_ok());
}

#[test]
#[ignore = "real-git"]
fn refuses_to_follow_a_redirect_to_another_host_and_keeps_the_credential_at_home() {
    let seen_auth: Arc<Mutex<Option<String>>> = Arc::default();
    let record = Arc::clone(&seen_auth);
    let lb = Loopback::start(move |req| {
        *record.lock().unwrap() = req.header("authorization").map(str::to_owned);
        Some(
            LoopbackResponse::new(302)
                .header("location", "http://evil.invalid/steal")
                .into(),
        )
    });
    let r = block_on(lb.make(Some(FAKE_TOKEN)).repo(&lb.repo(), &none()));
    assert_eq!(code(&r), "Io");
    assert!(seen_auth.lock().unwrap().is_some());
}

#[test]
#[ignore = "real-git"]
fn follows_a_same_host_redirect() {
    let azure = FakeAzure::new();
    let fake = azure.clone();
    let server = LoopbackServer::start(move |req| {
        if let Some(rest) = req.target.strip_prefix("/redir") {
            return serve(&fake, req, rest);
        }
        if req.target.starts_with("/acme/") {
            return LoopbackResponse::new(307)
                .header("location", &format!("/redir{}", req.target))
                .into();
        }
        serve(&fake, req, &req.target)
    })
    .unwrap();
    let p = provider(
        Arc::new(TestHttpClient::new()),
        &server.host(),
        Some(FAKE_TOKEN),
        Some(server.base_url()),
    );
    let id = HostedRepoId {
        host: server.host(),
        owner: "acme/Web".into(),
        name: "app".into(),
    };
    assert!(block_on(p.repo(&id, &none())).is_ok());
}

#[test]
#[ignore = "real-git"]
fn fails_with_a_retryable_io_error_when_the_server_drops_the_connection() {
    let lb = Loopback::start(|_| Some(Reply::Close));
    let r = block_on(lb.make(Some(FAKE_TOKEN)).repo(&lb.repo(), &none()));
    assert_eq!(code(&r), "Io");
    assert!(r.unwrap_err().is_retryable());
}

#[test]
#[ignore = "real-git"]
fn cancels_an_in_flight_request_whose_response_never_arrives() {
    // Never answers.
    let lb = Loopback::start(|_| Some(Reply::Hang));
    let cancel = CancellationToken::new();
    let later = cancel.clone();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        later.cancel();
    });
    let r = block_on(
        lb.make(Some(FAKE_TOKEN))
            .repo(&lb.repo(), &CallOptions::with_cancel(cancel)),
    );
    timer.join().unwrap();
    assert_eq!(code(&r), "Cancelled");
}

#[test]
#[ignore = "real-git"]
fn rejects_an_oversized_json_response_instead_of_buffering_it() {
    let lb = Loopback::start(|_| {
        let mut body = String::from("{\"value\":[");
        let chunk = "1,".repeat(1024 * 1024);
        for _ in 0..10 {
            body.push_str(&chunk);
        }
        body.push_str("2]}");
        Some(
            LoopbackResponse::new(200)
                .header("content-type", "application/json")
                .body(body)
                .into(),
        )
    });
    let r = block_on(lb.make(Some(FAKE_TOKEN)).pull_requests().list(
        &lb.repo(),
        &HostedPrQuery::default(),
        &none(),
    ));
    assert_eq!(code(&r), "Io");
}

#[test]
#[ignore = "real-git"]
fn streams_a_large_pull_request_diff_from_many_files_within_limits() {
    let lb = Loopback::start(|_| None);
    {
        let mut s = lb.azure.state();
        s.changes.clear();
        let big: String = (0..5000)
            .map(|i| format!("line {i}\n"))
            .collect::<Vec<_>>()
            .concat();
        let changed = big.replace("line 2500\n", "changed\n");
        s.file(&format!("{}1", "0".repeat(39)), "/big.txt", &big);
        s.file(&format!("{}2", "0".repeat(39)), "/big.txt", &changed);
        s.changes.push(FakeChange::new("/big.txt", "edit"));
    }
    let r = block_on(
        lb.make(Some(FAKE_TOKEN))
            .pull_requests()
            .diff(&lb.repo(), 7, &none()),
    );
    assert!(r.unwrap().contains("-line 2500\n+changed\n"));
}

#[test]
#[ignore = "real-git"]
fn never_sends_the_token_anywhere_but_the_authorization_header() {
    let lb = Loopback::start(|_| None);
    let _ = block_on(lb.make(Some(FAKE_TOKEN)).repo(&lb.repo(), &none()));
    let seen: Vec<String> = lb
        .azure
        .log()
        .iter()
        .map(|l| format!("{} {:?} {:?}", l.path, l.query, l.body))
        .collect();
    assert!(!seen.is_empty());
    assert!(!seen.concat().contains(FAKE_TOKEN));
}
