//! The adapter over real HTTP against a local stateful GitLab API (127.0.0.1, ephemeral port);
//! port of `gitlab.http.int.test.ts`. Every test that opens sockets is `#[ignore = "real-git"]`
//! (run with `-- --include-ignored`); only the guard on the contract case list runs by default.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use futures_lite::future::{block_on, or};
use gitaverse_adapter_hosting_gitlab::gitlab_provider;
use gitaverse_hosting_common::test_support::{LoopbackResponse, Reply, TestHttpClient};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{
    HostedIssueSpec, HostedMergeMethod, HostedMergeSpec, HostedPrHead, HostedPrQuery, HostedPrSpec,
    HostedPrState, HostedRepoId, HostingProviderPort, HttpClientPort, ProviderContext,
    ProviderFactory,
};
use gitaverse_testing::FakeClock;
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};

use support::fake_server::{FakeGitlabServer, SERVER_TOKEN, ServerBoundClient};

fn none() -> CallOptions {
    CallOptions::default()
}

fn repo(host: &str) -> HostedRepoId {
    HostedRepoId {
        host: host.to_owned(),
        owner: "acme/platform".to_owned(),
        name: "app".to_owned(),
    }
}

fn connect_to(
    server: &Arc<FakeGitlabServer>,
    token: Option<&str>,
    clock: FakeClock,
) -> Arc<dyn HostingProviderPort> {
    let http: Arc<dyn HttpClientPort> = Arc::new(ServerBoundClient {
        client: TestHttpClient::new(),
        server: Arc::clone(server),
    });
    gitlab_provider().create(ProviderContext {
        http,
        clock: Arc::new(clock),
        host: server.host(),
        base_url: Some(server.origin()),
        token: support::token(token),
    })
}

fn connect(server: &Arc<FakeGitlabServer>) -> Arc<dyn HostingProviderPort> {
    connect_to(server, Some(SERVER_TOKEN), FakeClock::new())
}

fn pr_spec(title: &str, branch: &str, draft: bool) -> HostedPrSpec {
    HostedPrSpec {
        title: title.to_owned(),
        body: if title == "T" { "B" } else { "" }.to_owned(),
        head: HostedPrHead {
            branch: branch.to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        draft,
        ..HostedPrSpec::default()
    }
}

// --- the mutable contract cases (create, merge with head guard, issue create/update) -----------

fn mutable_subject() -> HostingContractSubject {
    let server = Arc::new(FakeGitlabServer::start());
    let host = server.host();
    HostingContractSubject {
        provider: connect(&server),
        anonymous: None,
        bad_token: None,
        rate_limited: None,
        host: host.clone(),
        login: "ann".to_owned(),
        repo: repo(&host),
        missing_repo: HostedRepoId {
            name: "missing".to_owned(),
            ..repo(&host)
        },
        open_pr: 7,
        open_issue: 3,
        mutable: true,
        issues: IssueSupport::Supported,
    }
}

/// `gitaverse_testing::hosting_provider_contract!` with every case marked
/// `#[ignore = "real-git"]` (the binding macro has no attribute slot).
/// [`the_local_server_binding_covers_every_contract_case`] keeps the case list in step with the
/// suite.
macro_rules! ignored_contract {
    ($label:ident, $make:expr; $($case:ident),+ $(,)?) => {
        const LOCAL_SERVER_CASES: &[&str] = &[$(stringify!($case)),+];
        mod $label {
            use super::*;
            $(
                #[test]
                #[ignore = "real-git"]
                fn $case() {
                    block_on(gitaverse_testing::contracts::hosting_provider::$case($make()));
                }
            )+
        }
    };
}

ignored_contract!(local_server_mutable, mutable_subject;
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
fn the_local_server_binding_covers_every_contract_case() {
    assert_eq!(
        LOCAL_SERVER_CASES,
        gitaverse_testing::contracts::hosting_provider::CASES
    );
}

// --- over real HTTP -------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn sends_the_token_only_in_the_authorization_header() {
    let server = Arc::new(FakeGitlabServer::start());
    let p = connect(&server);
    block_on(p.current_user(&none())).unwrap();
    block_on(p.pull_requests().create(
        &repo(&server.host()),
        &pr_spec("T", "only-header", false),
        &none(),
    ))
    .unwrap();
    let requests = server.requests();
    assert_ne!(requests.len(), 0);
    for r in requests {
        assert!(!r.target.contains(SERVER_TOKEN));
        assert!(!r.body_text().contains(SERVER_TOKEN));
        assert_eq!(
            r.header("authorization"),
            Some(format!("Bearer {SERVER_TOKEN}").as_str())
        );
    }
}

#[test]
#[ignore = "real-git"]
fn a_revoked_token_is_auth_failed_for_every_call() {
    let server = Arc::new(FakeGitlabServer::start());
    let p = connect_to(&server, Some("glpat-FAKE-revoked"), FakeClock::new());
    let code = |e: gitaverse_kernel::AppError| e.code();
    assert_eq!(
        code(block_on(p.current_user(&none())).unwrap_err()),
        ErrorCode::AuthFailed
    );
    assert_eq!(
        code(block_on(p.repo(&repo(&server.host()), &none())).unwrap_err()),
        ErrorCode::AuthFailed
    );
    let spec = HostedIssueSpec {
        title: "x".to_owned(),
        ..HostedIssueSpec::default()
    };
    assert_eq!(
        code(block_on(p.issues().create(&repo(&server.host()), &spec, &none())).unwrap_err()),
        ErrorCode::AuthFailed
    );
}

#[test]
#[ignore = "real-git"]
fn crlf_and_unicode_bodies_round_trip_byte_for_byte() {
    let server = Arc::new(FakeGitlabServer::start());
    let p = connect(&server);
    let body = "line1\r\nline2\r\n🙂 日本語 \u{0}-free ✓";
    let created = block_on(p.issues().create(
        &repo(&server.host()),
        &HostedIssueSpec {
            title: "Üñí ✓".to_owned(),
            body: body.to_owned(),
            ..HostedIssueSpec::default()
        },
        &none(),
    ))
    .unwrap();
    assert_eq!(created.title, "Üñí ✓");
    assert_eq!(created.body, body);
    let again = block_on(
        p.issues()
            .get(&repo(&server.host()), created.number, &none()),
    )
    .unwrap();
    assert_eq!(again.body, body);
}

#[test]
#[ignore = "real-git"]
fn a_huge_response_is_refused_instead_of_buffered() {
    let server = Arc::new(FakeGitlabServer::start());
    server.set_override("/user", || {
        LoopbackResponse::new(200)
            .header("content-type", "application/json")
            .body(format!(
                "{{\"username\":\"{}\"}}",
                "a".repeat(17 * 1024 * 1024)
            ))
            .into()
    });
    let e = block_on(connect(&server).current_user(&none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
}

#[test]
#[ignore = "real-git"]
fn redirects_are_not_followed_and_the_token_is_not_sent_on() {
    let server = Arc::new(FakeGitlabServer::start());
    let elsewhere = format!("{}/elsewhere", server.origin());
    server.set_override("/user", move || {
        LoopbackResponse::new(302)
            .header("location", &elsewhere)
            .into()
    });
    let before = server.requests().len();
    let e = block_on(connect(&server).current_user(&none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.message().fallback.contains("redirect"));
    assert_eq!(server.requests().len() - before, 1);
}

#[test]
#[ignore = "real-git"]
fn a_non_json_success_page_proxy_login_is_parse_error() {
    let server = Arc::new(FakeGitlabServer::start());
    server.set_override("/user", || {
        LoopbackResponse::new(200)
            .header("content-type", "text/html")
            .body("<html>Sign in to continue</html>")
            .into()
    });
    let e = block_on(connect(&server).current_user(&none())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
}

#[test]
#[ignore = "real-git"]
fn cancelling_an_in_flight_call_returns_cancelled_promptly_and_leaves_no_timers() {
    let server = Arc::new(FakeGitlabServer::start());
    // TS delays every answer by 2 s; a hung answer is the stronger version.
    server.set_override("/merge_requests", || Reply::Hang);
    let clock = FakeClock::new();
    let p = connect_to(&server, Some(SERVER_TOKEN), clock.clone());
    let token = CancellationToken::new();
    let canceller = token.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        canceller.cancel();
    });
    let r = block_on(p.pull_requests().list(
        &repo(&server.host()),
        &HostedPrQuery::default(),
        &CallOptions::with_cancel(token),
    ));
    thread.join().unwrap();
    // TS bounds the call at 1.5 s; the server never answers here, so returning at all proves
    // the cancellation ended the call (no wall-clock assertion, coding standards §10).
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
#[ignore = "real-git"]
fn a_connection_refused_is_a_retryable_io_after_the_retries() {
    let dead = Arc::new(FakeGitlabServer::start());
    let (origin, host) = (dead.origin(), dead.host());
    drop(dead);
    let clock = FakeClock::new();
    let p = gitlab_provider().create(ProviderContext {
        http: Arc::new(TestHttpClient::new()),
        clock: Arc::new(clock.clone()),
        host,
        base_url: Some(origin),
        token: support::token(Some(SERVER_TOKEN)),
    });
    let opts = none();
    // The requests finish on other threads: advance the fake clock only while a retry waits.
    let r = block_on(or(p.current_user(&opts), async {
        for _ in 0..4000 {
            if clock.pending_timers() > 0 {
                clock.advance_and_settle(Duration::from_secs(1)).await;
            } else {
                smol::Timer::after(Duration::from_millis(5)).await;
            }
        }
        panic!("the retries did not finish");
    }));
    let e = r.unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}

#[test]
#[ignore = "real-git"]
fn merge_with_a_stale_head_is_precondition_failed_head_changed_and_leaves_the_request_open() {
    let server = Arc::new(FakeGitlabServer::start());
    let p = connect(&server);
    let r = repo(&server.host());
    let pulls = p.pull_requests();
    let pr = block_on(pulls.create(&r, &pr_spec("Guard", "guard", true), &none())).unwrap();
    assert!(pr.draft);
    assert_eq!(pr.title, "Guard");
    let stale = HostedMergeSpec {
        expected_head_sha: Some("a".repeat(40)),
        ..HostedMergeSpec::new(HostedMergeMethod::Merge)
    };
    let e = block_on(pulls.merge(&r, pr.number, &stale, &none())).unwrap_err();
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("headChanged")
    );
    assert_eq!(
        block_on(pulls.get(&r, pr.number, &none())).unwrap().state,
        HostedPrState::Open
    );
    let guarded = HostedMergeSpec {
        expected_head_sha: Some(pr.head.sha.clone()),
        ..HostedMergeSpec::new(HostedMergeMethod::Squash)
    };
    assert!(
        block_on(pulls.merge(&r, pr.number, &guarded, &none()))
            .unwrap()
            .merged
    );
    assert_eq!(
        block_on(pulls.get(&r, pr.number, &none())).unwrap().state,
        HostedPrState::Merged
    );
}

#[test]
#[ignore = "real-git"]
fn diff_and_ci_over_real_http() {
    let server = Arc::new(FakeGitlabServer::start());
    let p = connect(&server);
    let r = repo(&server.host());
    assert!(
        block_on(p.pull_requests().diff(&r, 7, &none()))
            .unwrap()
            .contains("diff --git a/f b/f")
    );
    let ci =
        block_on(p.ci_status(&r, "b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3", &none())).unwrap();
    assert_eq!(ci.state, gitaverse_ports::HostedCiState::Pending);
}
