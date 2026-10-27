//! Port of `integrations/integration-services.test.ts`: `create_integration_services` wired
//! over the fake hosting world, `FakeRepo` and in-memory stores.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_integrations::{
    BranchCommands, BranchFromIssueRequest, CircuitBreakerOptions, ConnectAccountRequest,
    IntegrationServices, IntegrationServicesDeps, OAuthClient, OAuthStartRequest,
    PullRequestCheckoutOptions, PullRequestFilter, PullRequestListQuery,
    create_integration_services,
};
use gitaverse_app_local::{
    BranchCreateRequest, BranchCreateResult, CheckoutRequest, CheckoutResult, SetUpstreamResult,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result, Secret, TimerSource};
use gitaverse_ports::{HostedPrSide, HostedRepoId, OAuthEndpoints};
use gitaverse_testing::{
    FakeClock, FakeHttpClient, FakeHttpResponse, HttpMatcher, InMemoryDocumentStore,
};
use serde_json::json;
use support::{
    FakeFactoryOptions, FakeHostingWorld, FakeLoopback, FakeRepo, MemoryCredentialStore,
    SequenceRandom, block, code_of, fake_provider_factory, lock, must,
};

fn base() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

const TOKEN: &str = "fake-token-svc-1";
const ORIGIN: &str = "https://fake.example/acme/app.git";

/// Branch creation recorded, checkout and upstream from the fake repository (TS mixes the
/// `branches` facade from both).
struct Branches {
    repo: FakeRepo,
    created: Mutex<Vec<String>>,
}

impl BranchCommands for Branches {
    fn create<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        name: &'a str,
        _opts: &'a BranchCreateRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<BranchCreateResult>>> {
        lock(&self.created).push(name.to_owned());
        Box::pin(std::future::ready(Ok(CommandResult {
            op_id: "o".into(),
            value: BranchCreateResult {
                ref_name: format!("refs/heads/{name}"),
                oid: "1".repeat(40),
                previous: None,
                upstream: None,
            },
            warnings: vec![],
            journal_entry_id: None,
        })))
    }

    fn checkout<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        target: &'a str,
        opts: &'a CheckoutRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<CheckoutResult>>> {
        BranchCommands::checkout(&self.repo, session, target, opts, o)
    }

    fn set_upstream<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        branch: &'a str,
        upstream: Option<&'a str>,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<SetUpstreamResult>>> {
        BranchCommands::set_upstream(&self.repo, session, branch, upstream, o)
    }
}

struct Setup {
    world: FakeHostingWorld,
    repo: FakeRepo,
    http: Arc<FakeHttpClient>,
    clock: FakeClock,
    services: IntegrationServices,
    branches: Arc<Branches>,
}

impl Setup {
    fn s(&self) -> &Arc<RepositorySession> {
        &self.repo.session
    }
}

fn setup(oauth: bool) -> Setup {
    let world = FakeHostingWorld::new("fake.example");
    world.add_user("ann", TOKEN, None);
    world.add_repo("acme", "app", |_| {});
    world.add_pull(
        &base(),
        Some(1),
        HostedPrSide {
            ref_name: "feature".into(),
            sha: "b".repeat(40),
            repo: Some(base()),
            clone_url: Some(ORIGIN.into()),
        },
        |_| {},
    );
    world.add_issue(&base(), Some(5), |i| {
        i.title = "Login fails".into();
        i.labels = vec!["bug".into()];
    });
    let repo = FakeRepo::new();
    repo.add_remote("origin", ORIGIN);
    repo.set_server_branches(ORIGIN, &[("feature", "b")]);
    let http = Arc::new(FakeHttpClient::new());
    let clock = FakeClock::new();
    let branches = Arc::new(Branches {
        repo: repo.clone(),
        created: Mutex::new(Vec::new()),
    });
    let factory = fake_provider_factory(
        &world,
        FakeFactoryOptions {
            oauth: Some(OAuthEndpoints {
                authorize_url: "https://fake.example/authorize".into(),
                token_url: "https://fake.example/token".into(),
                device_authorization_url: None,
                scopes: vec!["repo".into()],
                scope_separator: None,
                pkce: None,
            }),
            ..FakeFactoryOptions::default()
        },
    );
    let services = must(create_integration_services(&IntegrationServicesDeps {
        http: Arc::clone(&http) as _,
        clock: Arc::new(clock.clone()),
        store: Arc::new(InMemoryDocumentStore::new()),
        tokens: Arc::new(MemoryCredentialStore::default()),
        random: Arc::new(SequenceRandom::default()),
        oauth_clients: oauth.then(|| {
            Arc::new(|_: &str, _: &str| {
                Some(OAuthClient {
                    client_id: "fake-client".into(),
                    client_secret: None,
                })
            }) as _
        }),
        loopback: Some(Arc::new(FakeLoopback::new())),
        remotes: Arc::new(repo.clone()),
        fetch: Arc::new(repo.clone()),
        branches: Arc::clone(&branches) as _,
        worktrees: Arc::new(repo.clone()),
        ref_fetcher: None,
        providers: vec![factory],
        breaker: Some(CircuitBreakerOptions {
            failure_threshold: Some(2),
            ..CircuitBreakerOptions::default()
        }),
        oauth_timeout: Some(Duration::from_secs(1)),
    }));
    Setup {
        world,
        repo,
        http,
        clock,
        services,
        branches,
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn same<T: ?Sized>(a: &Arc<T>, b: &Arc<T>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

#[test]
fn wires_accounts_matching_prs_issues_branch_from_issue_and_decorations_end_to_end() {
    let t = setup(false);
    let account = must(block(t.services.accounts.connect(
        &ConnectAccountRequest::new("fake", Secret::new(TOKEN)),
        &o(),
    )));
    assert_eq!(
        must(block(t.services.matcher.primary(t.s(), None, &o())))
            .account
            .unwrap()
            .id,
        account.id
    );
    let numbers: Vec<u64> = must(block(t.services.pull_requests.list(
        t.s(),
        &PullRequestListQuery {
            filter: Some(PullRequestFilter::All),
            ..PullRequestListQuery::default()
        },
        &o(),
    )))
    .items
    .iter()
    .map(|p| p.number)
    .collect();
    assert_eq!(numbers, [1]);
    let checkout = must(block(t.services.pull_requests.checkout(
        t.s(),
        1,
        &PullRequestCheckoutOptions::default(),
        &RunOptions::default(),
    )));
    assert_eq!(checkout.branch, "feature");
    let issue = must(block(t.services.issues.get(t.s(), 5, &o())));
    let tracker = must(block(t.services.issues.tracker(t.s(), &o()))).unwrap();
    let b = must(block(t.services.branch_from_issue.create(
        t.s(),
        &BranchFromIssueRequest::new(issue, tracker.repo.clone(), tracker.provider_id.clone()),
        &RunOptions::default(),
    )));
    assert_eq!(b.branch, "fix/5-login-fails");
    assert_eq!(*lock(&t.branches.created), ["fix/5-login-fails"]);
    let deco = t.services.decorations_for(&t.s().id);
    assert!(same(&t.services.decorations_for(&t.s().id), &deco));
    block(t.services.refresh_decorations(t.s(), &o()));
    let numbers: Vec<u64> = deco
        .snapshot()
        .entries
        .iter()
        .map(|e| e.pull_request.number)
        .collect();
    assert_eq!(numbers, [1]);
    assert_eq!(
        deco.snapshot().issue_links.keys().collect::<Vec<_>>(),
        ["fix/5-login-fails"]
    );
    t.services.forget_decorations(&t.s().id);
    assert!(!same(&t.services.decorations_for(&t.s().id), &deco));
}

#[test]
fn a_failed_refresh_keeps_the_previous_snapshot_dispose_is_idempotent_and_stops_updates() {
    let t = setup(false);
    let deco = t.services.decorations_for(&t.s().id);
    t.repo.state().remotes.clear();
    block(t.services.refresh_decorations(t.s(), &o()));
    assert!(deco.snapshot().entries.is_empty());
    t.repo.add_remote("origin", ORIGIN);
    t.services.dispose();
    t.services.dispose();
    block(t.services.refresh_decorations(t.s(), &o()));
    assert!(
        t.services
            .decorations_for(&t.s().id)
            .snapshot()
            .entries
            .is_empty()
    );
}

#[test]
fn oauth_flows_run_through_the_wired_services_and_dispose_cancels_them() {
    let t = setup(true);
    let flow = must(block(t.services.oauth.start(
        &OAuthStartRequest {
            provider_id: "fake".into(),
            ..OAuthStartRequest::default()
        },
        &o(),
    )));
    t.services.dispose();
    assert_eq!(code_of(&block(flow.result())), ErrorCode::Cancelled);
    let u = setup(false);
    assert!(
        block(u.services.oauth.start(
            &OAuthStartRequest {
                provider_id: "fake".into(),
                ..OAuthStartRequest::default()
            },
            &o()
        ))
        .is_err()
    );
}

#[test]
fn expired_oauth_tokens_are_refreshed_through_the_oauth_service() {
    let t = setup(true);
    let fresh = "fake-token-svc-fresh";
    t.world.add_user("ann2", fresh, None);
    t.http.route(
        HttpMatcher::method(
            gitaverse_ports::HttpMethod::Post,
            "https://fake.example/token",
        ),
        FakeHttpResponse::status(200)
            .header("content-type", "application/json")
            .body(json!({ "access_token": fresh, "expires_in": 3600 }).to_string()),
    );
    let now = u64::try_from(t.clock.now().as_millis()).unwrap();
    let account = must(block(t.services.accounts.connect(
        &ConnectAccountRequest {
            refresh_token: Some(Secret::new("fake-refresh-svc")),
            expires_at: Some(now + 1000),
            ..ConnectAccountRequest::new("fake", Secret::new(TOKEN))
        },
        &o(),
    )));
    assert_eq!(
        must(block(t.services.accounts.token(&account, &o()))),
        Some(Secret::new(fresh))
    );
}

#[test]
fn duplicate_provider_ids_are_refused_at_wiring() {
    // Rust-only: TS `register` throws during `createIntegrationServices`.
    let world = FakeHostingWorld::new("fake.example");
    let repo = FakeRepo::new();
    let f = || fake_provider_factory(&world, FakeFactoryOptions::default()) as _;
    let r = create_integration_services(&IntegrationServicesDeps {
        http: Arc::new(FakeHttpClient::new()),
        clock: Arc::new(FakeClock::new()),
        store: Arc::new(InMemoryDocumentStore::new()),
        tokens: Arc::new(MemoryCredentialStore::default()),
        random: Arc::new(SequenceRandom::default()),
        oauth_clients: None,
        loopback: None,
        remotes: Arc::new(repo.clone()),
        fetch: Arc::new(repo.clone()),
        branches: Arc::new(repo.clone()),
        worktrees: Arc::new(repo),
        ref_fetcher: None,
        providers: vec![f(), f()],
        breaker: None,
        oauth_timeout: None,
    });
    assert_eq!(code_of(&r.map(|_| ())), ErrorCode::PreconditionFailed);
}
