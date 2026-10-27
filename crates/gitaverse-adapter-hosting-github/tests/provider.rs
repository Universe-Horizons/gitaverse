//! Port of `provider.test.ts`: the provider against the recorded-payload simulator and scripted
//! responses (no network).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, DetailValue, ErrorCode};
use gitaverse_ports::{
    HostedAffiliation, HostedCiState, HostedDiffSide, HostedForkSpec, HostedIssuePatch,
    HostedIssueQuery, HostedIssueSpec, HostedIssueState, HostedIssueStateFilter, HostedMergeMethod,
    HostedMergeSpec, HostedPageQuery, HostedPrHead, HostedPrQuery, HostedPrSpec, HostedPrState,
    HostedPrStateFilter, HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReviewComment,
    HostedReviewEvent, HostedReviewSpec, HostedReviewState, HostedUser, HttpClientPort,
};
use serde_json::{Value, json};
use support::scripted::{ScriptedHttp, Step, json as reply};
use support::simulator::{FailOptions, TOKEN, ghes_sim, github_com_sim};
use support::{
    ProviderOptions, Setup, anonymous, err_of, make_provider, ok, record_logs, repo, settle, setup,
    setup_with,
};

fn none() -> CallOptions {
    CallOptions::default()
}

fn pr_spec() -> HostedPrSpec {
    HostedPrSpec {
        title: "T".to_owned(),
        body: "B".to_owned(),
        head: HostedPrHead {
            branch: "topic".to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        draft: false,
        reviewers: Vec::new(),
        assignees: Vec::new(),
        labels: Vec::new(),
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn fail_body(body: &Value) -> FailOptions {
    FailOptions {
        body: Some(body.to_string()),
        ..FailOptions::default()
    }
}

fn times(n: u32) -> FailOptions {
    FailOptions {
        times: Some(n),
        ..FailOptions::default()
    }
}

fn last_q(s: &Setup) -> Option<String> {
    s.sim.log().last().unwrap().param("q")
}

fn last_search_q(s: &Setup) -> Option<String> {
    s.sim
        .log()
        .iter()
        .rfind(|r| r.path() == "/search/issues")
        .unwrap()
        .param("q")
}

fn scripted(steps: Vec<Step>) -> Arc<ScriptedHttp> {
    Arc::new(ScriptedHttp::new(steps))
}

fn scripted_provider(http: &Arc<ScriptedHttp>) -> support::Harness {
    make_provider(
        Arc::clone(http) as Arc<dyn HttpClientPort>,
        ProviderOptions::default(),
    )
}

fn pr_query(f: impl FnOnce(&mut HostedPrQuery)) -> HostedPrQuery {
    let mut q = HostedPrQuery::default();
    f(&mut q);
    q
}

fn issue_query(f: impl FnOnce(&mut HostedIssueQuery)) -> HostedIssueQuery {
    let mut q = HostedIssueQuery::default();
    f(&mut q);
    q
}

fn repo_query(f: impl FnOnce(&mut HostedRepoQuery)) -> HostedRepoQuery {
    let mut q = HostedRepoQuery::default();
    f(&mut q);
    q
}

// ---- identity and matching -------------------------------------------------------------------

#[test]
fn id_and_matches() {
    let s = setup();
    assert_eq!(s.provider.id(), "github");
    assert!(s.provider.matches("GitHub.com"));
    assert!(s.provider.matches("www.github.com"));
    assert!(!s.provider.matches("gitlab.com"));
    let ghes = setup_with(
        ghes_sim(),
        ProviderOptions {
            host: Some("GHE.Example.com".to_owned()),
            ..ProviderOptions::default()
        },
    );
    assert!(ghes.provider.matches("ghe.example.com"));
    assert!(!ghes.provider.matches("github.com"));
}

#[test]
fn current_user_maps_the_profile_needs_a_token_without_touching_the_network() {
    let s = setup();
    let user = ok(block_on(s.provider.current_user(&none())));
    assert_eq!(user.login, "octocat");
    assert_eq!(user.name.as_deref(), Some("The Octocat"));
    let anon = setup_with(github_com_sim(), anonymous());
    assert_eq!(
        err_of(block_on(anon.provider.current_user(&none()))).code(),
        ErrorCode::AuthFailed
    );
    assert!(anon.http.requests().is_empty());
    assert_eq!(s.http.requests().len(), 1);
}

// ---- repos -----------------------------------------------------------------------------------

#[test]
fn lists_the_member_repositories_with_page_number_cursors() {
    let s = setup();
    s.sim.state().max_per_page = 2;
    let first = ok(block_on(
        s.provider
            .repos(&repo_query(|q| q.page.per_page = Some(2)), &none()),
    ));
    let names: Vec<&str> = first.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["hello-world", "spoon-knife"]);
    assert_eq!(first.next_cursor.as_deref(), Some("2"));
    let second = ok(block_on(s.provider.repos(
        &repo_query(|q| {
            q.page.per_page = Some(2);
            q.page.cursor = first.next_cursor.clone();
        }),
        &none(),
    )));
    let names: Vec<&str> = second.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["app"]);
    assert_eq!(second.next_cursor, None);
    assert!(
        s.sim.log()[0]
            .url
            .query()
            .unwrap()
            .contains("affiliation=owner%2Ccollaborator%2Corganization_member")
    );
}

#[test]
fn mine_restricts_the_affiliation_to_owner() {
    let s = setup();
    ok(block_on(s.provider.repos(
        &repo_query(|q| q.affiliation = Some(HostedAffiliation::Mine)),
        &none(),
    )));
    assert_eq!(
        s.sim.log()[0].param("affiliation").as_deref(),
        Some("owner")
    );
}

#[test]
fn an_owner_lists_the_organisation_falling_back_to_the_user_namespace_on_404() {
    let s = setup();
    let acme = ok(block_on(
        s.provider
            .repos(&repo_query(|q| q.owner = Some("acme".to_owned())), &none()),
    ));
    let names: Vec<&str> = acme.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["app", "tools"]);
    let someone = ok(block_on(s.provider.repos(
        &repo_query(|q| q.owner = Some("someone".to_owned())),
        &none(),
    )));
    let names: Vec<&str> = someone.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["dotfiles"]);
    let paths: Vec<String> = s.sim.log().iter().map(|r| r.path().to_owned()).collect();
    assert_eq!(
        paths,
        [
            "/orgs/acme/repos",
            "/orgs/someone/repos",
            "/users/someone/repos"
        ]
    );
}

#[test]
fn search_uses_the_search_api_owner_or_mine_and_filters_member_listings_locally() {
    let s = setup();
    ok(block_on(s.provider.repos(
        &repo_query(|q| {
            q.search = Some("hello".to_owned());
            q.owner = Some("octocat".to_owned());
        }),
        &none(),
    )));
    assert_eq!(last_q(&s).as_deref(), Some("hello in:name user:octocat"));
    ok(block_on(s.provider.repos(
        &repo_query(|q| {
            q.search = Some("hello".to_owned());
            q.affiliation = Some(HostedAffiliation::Mine);
        }),
        &none(),
    )));
    assert_eq!(last_q(&s).as_deref(), Some("hello in:name user:octocat"));
    let local = ok(block_on(s.provider.repos(
        &repo_query(|q| q.search = Some("SPOON".to_owned())),
        &none(),
    )));
    let names: Vec<&str> = local.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["spoon-knife"]);
}

#[test]
fn search_text_cannot_smuggle_extra_lines() {
    let s = setup();
    ok(block_on(s.provider.repos(
        &repo_query(|q| {
            q.search = Some("a\nb\r\nc".to_owned());
            q.owner = Some("octocat".to_owned());
        }),
        &none(),
    )));
    assert_eq!(last_q(&s).as_deref(), Some("a b c in:name user:octocat"));
}

#[test]
fn search_text_cannot_add_qualifiers_that_widen_the_scope_to_other_owners_or_repositories() {
    let s = setup();
    ok(block_on(s.provider.repos(
        &repo_query(|q| {
            q.search = Some("x user:evil \"".to_owned());
            q.owner = Some("octocat".to_owned());
        }),
        &none(),
    )));
    assert_eq!(
        last_q(&s).as_deref(),
        Some("x \"user:evil\" in:name user:octocat")
    );
    ok(block_on(s.provider.pull_requests().list(
        &repo(),
        &pr_query(|q| q.search = Some("fix repo:evil/secret".to_owned())),
        &none(),
    )));
    assert_eq!(
        last_search_q(&s).as_deref(),
        Some("repo:acme/app is:pr is:open fix \"repo:evil/secret\"")
    );
    ok(block_on(s.provider.issues().list(
        &repo(),
        &issue_query(|q| q.search = Some("a\" org:evil \"b".to_owned())),
        &none(),
    )));
    assert_eq!(
        last_q(&s).as_deref(),
        Some("repo:acme/app is:issue is:open a \"org:evil\" b")
    );
}

#[test]
fn rejects_hostile_owners_and_cursors_without_network() {
    let s = setup();
    assert_eq!(
        err_of(block_on(s.provider.repos(
            &repo_query(|q| q.owner = Some("../x".to_owned())),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.repos(
            &repo_query(|q| q.page.cursor = Some("https://evil.example".to_owned())),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert!(s.http.requests().is_empty());
}

#[test]
fn repo_maps_one_repository_invalid_ids_never_reach_the_network() {
    let s = setup();
    assert_eq!(
        ok(block_on(s.provider.repo(&repo(), &none()))).https_clone_url,
        "https://github.com/acme/app.git"
    );
    let hostile = HostedRepoId {
        name: "../../user".to_owned(),
        ..repo()
    };
    assert_eq!(
        err_of(block_on(s.provider.repo(&hostile, &none()))).code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(s.http.requests().len(), 1);
}

#[test]
fn clamps_per_page() {
    let s = setup();
    ok(block_on(s.provider.repos(
        &repo_query(|q| q.page.per_page = Some(5000)),
        &none(),
    )));
    // TS passes -3; a `u32` page size bottoms out at 0, which clamps to 1 the same way.
    ok(block_on(s.provider.repos(
        &repo_query(|q| q.page.per_page = Some(0)),
        &none(),
    )));
    let sizes: Vec<Option<String>> = s.sim.log().iter().map(|r| r.param("per_page")).collect();
    assert_eq!(sizes, [Some("100".to_owned()), Some("1".to_owned())]);
}

// ---- forks and createRepo --------------------------------------------------------------------

#[test]
fn lists_forks_with_their_parent() {
    let s = setup();
    let page = ok(block_on(s.provider.forks().list(
        &repo(),
        &HostedPageQuery::default(),
        &none(),
    )));
    assert!(page.items[0].fork);
    assert_eq!(page.items[0].parent, Some(repo()));
}

#[test]
fn creates_a_fork_in_the_user_namespace_or_an_organisation_with_an_optional_name() {
    let s = setup();
    assert_eq!(
        ok(block_on(s.provider.forks().create(
            &repo(),
            &HostedForkSpec::default(),
            &none()
        )))
        .id
        .owner,
        "octocat"
    );
    let f = ok(block_on(s.provider.forks().create(
        &repo(),
        &HostedForkSpec {
            owner: Some("my-org".to_owned()),
            name: Some("app2".to_owned()),
        },
        &none(),
    )));
    assert_eq!(
        (f.id.owner.as_str(), f.id.name.as_str()),
        ("my-org", "app2")
    );
    assert_eq!(
        s.sim.log().last().unwrap().json(),
        json!({ "organization": "my-org", "name": "app2" })
    );
    assert_eq!(
        err_of(block_on(s.provider.forks().create(
            &repo(),
            &HostedForkSpec {
                owner: Some("a b".to_owned()),
                name: None,
            },
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.forks().create(
            &repo(),
            &HostedForkSpec {
                owner: None,
                name: Some("a/b".to_owned()),
            },
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn fork_creation_requires_a_token() {
    let s = setup_with(github_com_sim(), anonymous());
    assert_eq!(
        err_of(block_on(s.provider.forks().create(
            &repo(),
            &HostedForkSpec::default(),
            &none()
        )))
        .code(),
        ErrorCode::AuthFailed
    );
    assert!(s.http.requests().is_empty());
}

#[test]
fn create_repo_posts_to_the_user_or_organisation_and_maps_duplicates() {
    let s = setup();
    s.sim.fail(
        "POST /user/repos",
        422,
        fail_body(&json!({
            "message": "Repository creation failed.",
            "errors": [{
                "resource": "Repository",
                "code": "custom",
                "field": "name",
                "message": "name already exists on this account",
            }],
        })),
    );
    let spec = HostedRepoSpec {
        name: "app".to_owned(),
        private: true,
        ..HostedRepoSpec::default()
    };
    assert_eq!(
        err_of(block_on(s.provider.create_repo(&spec, &none()))).code(),
        ErrorCode::PreconditionFailed
    );
    assert_eq!(s.sim.log()[0].path(), "/user/repos");
    s.sim
        .fail("POST /orgs/acme/repos", 404, FailOptions::default());
    let in_org = HostedRepoSpec {
        name: "x".to_owned(),
        owner: Some("acme".to_owned()),
        private: false,
        ..HostedRepoSpec::default()
    };
    assert_eq!(
        err_of(block_on(s.provider.create_repo(&in_org, &none()))).code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        s.sim.log()[0].json(),
        json!({ "name": "app", "private": true, "auto_init": false })
    );
}

#[test]
fn create_repo_validates_the_name_and_sends_description_and_auto_init() {
    let s = setup();
    let bad_name = HostedRepoSpec {
        name: "a b".to_owned(),
        ..HostedRepoSpec::default()
    };
    assert_eq!(
        err_of(block_on(s.provider.create_repo(&bad_name, &none()))).code(),
        ErrorCode::InvalidArgument
    );
    let bad_owner = HostedRepoSpec {
        name: "ok".to_owned(),
        owner: Some("../".to_owned()),
        ..HostedRepoSpec::default()
    };
    assert_eq!(
        err_of(block_on(s.provider.create_repo(&bad_owner, &none()))).code(),
        ErrorCode::InvalidArgument
    );
    assert!(s.sim.log().is_empty());
    s.sim.fail("POST /user/repos", 422, FailOptions::default());
    let spec = HostedRepoSpec {
        name: "ok".to_owned(),
        private: false,
        description: Some("d".to_owned()),
        initialize: true,
        owner: None,
    };
    assert_eq!(
        err_of(block_on(s.provider.create_repo(&spec, &none()))).code(),
        ErrorCode::InvalidArgument
    );
    let sent = s.sim.log()[0].json();
    assert_eq!(sent["description"], "d");
    assert_eq!(sent["auto_init"], true);
}

// ---- pull requests: list ---------------------------------------------------------------------

fn numbers(page: &gitaverse_ports::HostedPage<gitaverse_ports::HostedPullRequest>) -> Vec<u64> {
    page.items.iter().map(|p| p.number).collect()
}

#[test]
fn lists_open_pull_requests_via_rest_with_filters_and_cursor() {
    let s = setup();
    let pulls = s.provider.pull_requests();
    let page = ok(block_on(pulls.list(
        &repo(),
        &pr_query(|q| {
            q.head = Some("feature-x".to_owned());
            q.base = Some("main".to_owned());
        }),
        &none(),
    )));
    assert_eq!(numbers(&page), [7]);
    assert!(
        ok(block_on(pulls.list(
            &repo(),
            &pr_query(|q| q.base = Some("develop".to_owned())),
            &none()
        )))
        .items
        .is_empty()
    );
    let with_owner = ok(block_on(pulls.list(
        &repo(),
        &pr_query(|q| q.head = Some("acme:feature-x".to_owned())),
        &none(),
    )));
    assert_eq!(numbers(&with_owner), [7]);
    let log = s.sim.log();
    assert_eq!(log[0].param("head").as_deref(), Some("acme:feature-x"));
    assert_eq!(log[2].param("head").as_deref(), Some("acme:feature-x"));
    assert_eq!(log[0].param("base").as_deref(), Some("main"));
}

#[test]
fn state_closed_excludes_merged_ones_all_includes_everything_both_mapped() {
    let s = setup();
    let pulls = s.provider.pull_requests();
    let closed = ok(block_on(pulls.list(
        &repo(),
        &pr_query(|q| q.state = Some(HostedPrStateFilter::Closed)),
        &none(),
    )));
    assert_eq!(numbers(&closed), [4]);
    let all = ok(block_on(pulls.list(
        &repo(),
        &pr_query(|q| q.state = Some(HostedPrStateFilter::All)),
        &none(),
    )));
    let states: Vec<(u64, HostedPrState)> = all.items.iter().map(|p| (p.number, p.state)).collect();
    assert_eq!(
        states,
        [
            (7, HostedPrState::Open),
            (6, HostedPrState::Open),
            (5, HostedPrState::Merged),
            (4, HostedPrState::Closed),
        ]
    );
    let four = all.items.iter().find(|p| p.number == 4).unwrap();
    assert_eq!(four.author.login, "ghost");
    assert_eq!(four.head.repo, None);
}

#[test]
fn paginates_through_all_pages_by_following_cursors() {
    let s = setup();
    s.sim.state().max_per_page = 1;
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let page = ok(block_on(s.provider.pull_requests().list(
            &repo(),
            &pr_query(|q| {
                q.state = Some(HostedPrStateFilter::All);
                q.page.per_page = Some(1);
                q.page.cursor.clone_from(&cursor);
            }),
            &none(),
        )));
        seen.extend(numbers(&page));
        let Some(next) = page.next_cursor else {
            break;
        };
        cursor = Some(next);
    }
    assert_eq!(seen, [7, 6, 5, 4]);
}

#[test]
fn author_assignee_reviewer_free_text_and_merged_use_the_search_api_and_read_each_pr_in_full() {
    let s = setup();
    let pulls = s.provider.pull_requests();
    let by_author = ok(block_on(pulls.list(
        &repo(),
        &pr_query(|q| q.author = Some("octocat".to_owned())),
        &none(),
    )));
    assert_eq!(numbers(&by_author), [7]);
    assert_eq!(by_author.items[0].mergeable, Some(true));
    assert_eq!(
        s.sim.log()[0].param("q").as_deref(),
        Some("repo:acme/app is:pr is:open author:octocat")
    );
    let merged = ok(block_on(pulls.list(
        &repo(),
        &pr_query(|q| q.state = Some(HostedPrStateFilter::Merged)),
        &none(),
    )));
    assert_eq!(numbers(&merged), [5]);
    ok(block_on(pulls.list(
        &repo(),
        &pr_query(|q| {
            q.assignee = Some("hubot".to_owned());
            q.reviewer = Some("monalisa".to_owned());
            q.head = Some("x".to_owned());
            q.base = Some("main".to_owned());
            q.search = Some("feature".to_owned());
            q.state = Some(HostedPrStateFilter::Closed);
        }),
        &none(),
    )));
    assert_eq!(
        last_search_q(&s).as_deref(),
        Some(
            "repo:acme/app is:pr is:closed is:unmerged assignee:hubot review-requested:monalisa head:x base:main feature"
        )
    );
}

#[test]
fn a_failure_while_reading_a_searched_pr_in_full_fails_the_whole_page() {
    let s = setup();
    s.sim
        .fail("GET /repos/acme/app/pulls/7", 404, FailOptions::default());
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().list(
            &repo(),
            &pr_query(|q| q.author = Some("octocat".to_owned())),
            &none()
        )))
        .code(),
        ErrorCode::NotFound
    );
}

#[test]
fn rejects_injection_through_filters_before_any_request() {
    let s = setup();
    let queries = [
        pr_query(|q| q.author = Some("a is:private".to_owned())),
        pr_query(|q| q.assignee = Some("x\ny".to_owned())),
        pr_query(|q| q.reviewer = Some("a b".to_owned())),
        pr_query(|q| q.head = Some("a b".to_owned())),
        pr_query(|q| q.head = Some("bad owner:x".to_owned())),
        pr_query(|q| q.base = Some("a..b".to_owned())),
    ];
    for q in &queries {
        assert_eq!(
            err_of(block_on(s.provider.pull_requests().list(
                &repo(),
                q,
                &none()
            )))
            .code(),
            ErrorCode::InvalidArgument,
            "{q:?}"
        );
    }
    assert!(s.http.requests().is_empty());
}

#[test]
fn search_reads_at_most_five_pull_requests_at_a_time_and_keeps_the_order() {
    // Rust-only: the bounded concurrency of TS `#pool` (five workers, order kept).
    let s = setup();
    {
        let mut state = s.sim.state();
        let template = state.prs[0].clone();
        for n in 10..22 {
            let mut p = template.clone();
            p.number = n;
            p.head = format!("topic-{n}");
            state.prs.push(p);
        }
    }
    let page = ok(block_on(s.provider.pull_requests().list(
        &repo(),
        &pr_query(|q| q.author = Some("octocat".to_owned())),
        &none(),
    )));
    let mut expected = vec![7];
    expected.extend(10..22);
    assert_eq!(numbers(&page), expected);
}

// ---- pull requests: get ----------------------------------------------------------------------

#[test]
fn reads_review_state_and_mergeability_through_graphql() {
    let s = setup();
    let pr = ok(block_on(s.provider.pull_requests().get(
        &repo(),
        7,
        &none(),
    )));
    assert_eq!(pr.number, 7);
    assert_eq!(pr.review_state, HostedReviewState::ReviewRequired);
    assert_eq!(pr.mergeable, Some(true));
    assert_eq!(pr.checkout_ref.as_deref(), Some("refs/pull/7/head"));
    assert!(!pr.draft);
    let reviewers: Vec<&str> = pr.reviewers.iter().map(|u| u.login.as_str()).collect();
    assert_eq!(reviewers, ["monalisa"]);
    assert_eq!(pr.labels, ["enhancement"]);
    let six = ok(block_on(s.provider.pull_requests().get(
        &repo(),
        6,
        &none(),
    )));
    assert_eq!(six.review_state, HostedReviewState::ChangesRequested);
    assert_eq!(six.mergeable, Some(false));
    assert!(six.draft);
    assert_eq!(
        six.head.repo,
        Some(HostedRepoId {
            host: "github.com".to_owned(),
            owner: "hubot".to_owned(),
            name: "app".to_owned(),
        })
    );
    assert!(s.sim.log().iter().any(|r| r.path() == "/graphql"));
}

#[test]
fn anonymous_reads_skip_graphql_a_failing_graphql_degrades_to_none() {
    let anon = setup_with(github_com_sim(), anonymous());
    let pr = ok(block_on(anon.provider.pull_requests().get(
        &repo(),
        7,
        &none(),
    )));
    assert_eq!(pr.review_state, HostedReviewState::None);
    assert!(anon.sim.log().iter().all(|r| r.path() != "/graphql"));
    let s = setup();
    s.sim.fail("POST /graphql", 502, times(5));
    let pr = ok(settle(
        s.provider.pull_requests().get(&repo(), 7, &none()),
        &s.clock,
    ));
    assert_eq!(pr.review_state, HostedReviewState::None);
}

#[test]
fn graphql_cancellation_and_timeouts_still_fail_the_call() {
    let s = setup();
    s.http.set_hook(|req| {
        req.url
            .ends_with("/graphql")
            .then(|| AppError::timeout(Duration::from_millis(5)))
    });
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().get(
            &repo(),
            7,
            &none()
        )))
        .code(),
        ErrorCode::Timeout
    );
}

#[test]
fn a_pull_request_missing_in_graphql_data_keeps_rest_values() {
    let s = setup();
    s.sim.state().prs.retain(|p| p.number != 5);
    let pr = ok(block_on(s.provider.pull_requests().get(
        &repo(),
        4,
        &none(),
    )));
    assert_eq!(pr.review_state, HostedReviewState::None);
    assert_eq!(pr.state, HostedPrState::Closed);
}

#[test]
fn missing_invalid_numbers() {
    let s = setup();
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().get(
            &repo(),
            404,
            &none()
        )))
        .code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().get(
            &repo(),
            0,
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    // TS also refuses 1.5; a `u64` cannot hold it. Above 2^53 - 1 is refused as in TS.
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().get(
            &repo(),
            1 << 60,
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn keeps_unicode_and_crlf_in_titles_and_bodies() {
    let s = setup();
    {
        let mut state = s.sim.state();
        state.prs[0].title = "Überprüfung \u{1F680}".to_owned();
        state.prs[0].body = Some("a\r\nb\r\n".to_owned());
    }
    let pr = ok(block_on(s.provider.pull_requests().get(
        &repo(),
        7,
        &none(),
    )));
    assert_eq!(pr.title, "Überprüfung \u{1F680}");
    assert_eq!(pr.body, "a\r\nb\r\n");
}

#[test]
fn diff_returns_the_unified_diff_with_unicode_intact_and_asks_for_the_diff_media_type() {
    let s = setup();
    let d = ok(block_on(s.provider.pull_requests().diff(
        &repo(),
        7,
        &none(),
    )));
    assert!(d.contains("-héllo\n+wörld"));
    assert_eq!(
        s.sim.log()[0].headers.get("accept").map(String::as_str),
        Some("application/vnd.github.v3.diff")
    );
}

#[test]
fn too_large_diffs_are_a_precondition_failed() {
    let s = setup();
    s.sim.fail(
        "GET /repos/acme/app/pulls/7",
        406,
        fail_body(&json!({ "message": "Sorry, this diff is taking too long to generate." })),
    );
    let e = err_of(block_on(s.provider.pull_requests().diff(
        &repo(),
        7,
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("diffTooLarge")
    );
}

// ---- pull requests: create -------------------------------------------------------------------

#[test]
fn creates_a_pull_request_in_the_base_repository() {
    let s = setup();
    let spec = HostedPrSpec {
        draft: true,
        ..pr_spec()
    };
    let pr = ok(block_on(s.provider.pull_requests().create(
        &repo(),
        &spec,
        &none(),
    )));
    assert_eq!(pr.title, "T");
    assert!(pr.draft);
    assert_eq!(pr.state, HostedPrState::Open);
    let sent = s.sim.log()[0].json();
    assert_eq!(sent["head"], "topic");
    assert_eq!(sent["base"], "main");
    assert_eq!(sent["draft"], true);
    assert_eq!(s.sim.log().len(), 1);
}

#[test]
fn a_fork_head_uses_owner_branch_and_names_the_head_repository_when_it_was_renamed() {
    let s = setup();
    let head = |branch: &str, owner: &str, name: &str| HostedPrHead {
        branch: branch.to_owned(),
        repo: Some(HostedRepoId {
            host: "github.com".to_owned(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        }),
    };
    let create = |h: HostedPrHead| {
        let spec = HostedPrSpec {
            head: h,
            ..pr_spec()
        };
        ok(block_on(s.provider.pull_requests().create(
            &repo(),
            &spec,
            &none(),
        )));
    };
    create(head("fix", "hubot", "app"));
    let sent = s.sim.log()[0].json();
    assert_eq!(sent["head"], "hubot:fix");
    assert_eq!(sent["head_repo"], "hubot/app");
    create(head("fix2", "hubot", "app-renamed"));
    let sent = s.sim.log()[1].json();
    assert_eq!(sent["head"], "hubot:fix2");
    assert_eq!(sent["head_repo"], "hubot/app-renamed");
    create(HostedPrHead {
        branch: "same".to_owned(),
        repo: Some(repo()),
    });
    let same = s.sim.log()[2].json();
    assert_eq!(same["head"], "same");
    assert!(same.get("head_repo").is_none());
}

#[test]
fn requests_reviewers_labels_and_assignees_then_returns_the_re_read_pull_request() {
    let s = setup();
    let spec = HostedPrSpec {
        reviewers: strings(&["monalisa"]),
        labels: strings(&["bug"]),
        assignees: strings(&["hubot"]),
        ..pr_spec()
    };
    ok(block_on(s.provider.pull_requests().create(
        &repo(),
        &spec,
        &none(),
    )));
    let log = s.sim.log();
    let calls: Vec<String> = log
        .iter()
        .map(|r| format!("{} {}", r.method, r.path()))
        .collect();
    assert_eq!(
        calls,
        [
            "POST /repos/acme/app/pulls",
            "POST /repos/acme/app/pulls/8/requested_reviewers",
            "PATCH /repos/acme/app/issues/8",
            "GET /repos/acme/app/pulls/8",
        ]
    );
    assert_eq!(log[1].json(), json!({ "reviewers": ["monalisa"] }));
    assert_eq!(
        log[2].json(),
        json!({ "labels": ["bug"], "assignees": ["hubot"] })
    );
}

#[test]
fn keeps_the_created_pull_request_when_a_follow_up_fails_and_says_so_in_the_log() {
    let (logger, _guard) = record_logs();
    let s = setup();
    s.sim.fail(
        "POST /repos/acme/app/pulls/8/requested_reviewers",
        422,
        FailOptions::default(),
    );
    s.sim.fail(
        "PATCH /repos/acme/app/issues/8",
        403,
        FailOptions::default(),
    );
    let spec = HostedPrSpec {
        reviewers: strings(&["monalisa"]),
        labels: strings(&["bug"]),
        ..pr_spec()
    };
    let pr = ok(block_on(s.provider.pull_requests().create(
        &repo(),
        &spec,
        &none(),
    )));
    assert_eq!(pr.number, 8);
    assert_eq!(logger.find("github.pr.reviewersFailed").len(), 1);
    assert_eq!(logger.find("github.pr.metadataFailed").len(), 1);
}

#[test]
fn a_failed_re_read_still_returns_the_created_pull_request() {
    let s = setup();
    s.sim.fail("GET /repos/acme/app/pulls/8", 502, times(5));
    let spec = HostedPrSpec {
        labels: strings(&["x"]),
        ..pr_spec()
    };
    let pr = ok(settle(
        s.provider.pull_requests().create(&repo(), &spec, &none()),
        &s.clock,
    ));
    assert_eq!(pr.number, 8);
}

#[test]
fn cancellation_or_timeout_during_follow_ups_is_returned_not_swallowed() {
    let s = setup();
    s.http.set_hook(|req| {
        req.url
            .contains("requested_reviewers")
            .then(AppError::cancelled)
    });
    let spec = HostedPrSpec {
        reviewers: strings(&["monalisa"]),
        ..pr_spec()
    };
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().create(
            &repo(),
            &spec,
            &none()
        )))
        .code(),
        ErrorCode::Cancelled
    );
    let b = setup();
    b.http.set_hook(|req| {
        req.url
            .contains("/issues/")
            .then(|| AppError::timeout(Duration::from_millis(1)))
    });
    let spec = HostedPrSpec {
        labels: strings(&["x"]),
        ..pr_spec()
    };
    assert_eq!(
        err_of(block_on(b.provider.pull_requests().create(
            &repo(),
            &spec,
            &none()
        )))
        .code(),
        ErrorCode::Timeout
    );
}

#[test]
fn a_duplicate_is_precondition_failed_already_exists_drafts_unsupported_is_reason_draft() {
    let s = setup();
    let duplicate = HostedPrSpec {
        head: HostedPrHead {
            branch: "feature-x".to_owned(),
            repo: None,
        },
        ..pr_spec()
    };
    let e = err_of(block_on(s.provider.pull_requests().create(
        &repo(),
        &duplicate,
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("alreadyExists")
    );
    s.sim.fail(
        "POST /repos/acme/app/pulls",
        422,
        fail_body(&json!({
            "message": "Validation Failed",
            "errors": [{ "message": "Draft pull requests are not supported in this repository." }],
        })),
    );
    let draft = HostedPrSpec {
        draft: true,
        ..pr_spec()
    };
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().create(
            &repo(),
            &draft,
            &none()
        )))
        .details()
        .get("reason")
        .and_then(DetailValue::as_str),
        Some("draft")
    );
    s.sim.fail(
        "POST /repos/acme/app/pulls",
        422,
        fail_body(&json!({
            "message": "Validation Failed",
            "errors": [{ "message": "No commits between main and topic" }],
        })),
    );
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().create(
            &repo(),
            &pr_spec(),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn validates_inputs_without_network_access() {
    let s = setup();
    let specs = [
        HostedPrSpec {
            title: "  ".to_owned(),
            ..pr_spec()
        },
        HostedPrSpec {
            base: "a b".to_owned(),
            ..pr_spec()
        },
        HostedPrSpec {
            head: HostedPrHead {
                branch: "../x".to_owned(),
                repo: None,
            },
            ..pr_spec()
        },
        HostedPrSpec {
            reviewers: strings(&["a b"]),
            ..pr_spec()
        },
        HostedPrSpec {
            assignees: strings(&["x\n"]),
            ..pr_spec()
        },
        HostedPrSpec {
            head: HostedPrHead {
                branch: "x".to_owned(),
                repo: Some(HostedRepoId {
                    host: "h".to_owned(),
                    owner: "..".to_owned(),
                    name: "n".to_owned(),
                }),
            },
            ..pr_spec()
        },
    ];
    for spec in &specs {
        assert_eq!(
            err_of(block_on(s.provider.pull_requests().create(
                &repo(),
                spec,
                &none()
            )))
            .code(),
            ErrorCode::InvalidArgument
        );
    }
    assert!(s.http.requests().is_empty());
}

#[test]
fn create_requires_authentication() {
    let s = setup_with(github_com_sim(), anonymous());
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().create(
            &repo(),
            &pr_spec(),
            &none()
        )))
        .code(),
        ErrorCode::AuthFailed
    );
}

// ---- pull requests: merge --------------------------------------------------------------------

fn merge_spec(method: HostedMergeMethod, f: impl FnOnce(&mut HostedMergeSpec)) -> HostedMergeSpec {
    let mut spec = HostedMergeSpec::new(method);
    f(&mut spec);
    spec
}

#[test]
fn merges_with_method_and_guards_and_returns_the_sha() {
    let s = setup();
    let head_sha = s.sim.state().prs[0].head_sha.clone();
    let spec = merge_spec(HostedMergeMethod::Squash, |m| {
        m.expected_head_sha = Some(head_sha.clone());
        m.title = Some("T".to_owned());
        m.message = Some("M".to_owned());
    });
    let m = ok(block_on(s.provider.pull_requests().merge(
        &repo(),
        7,
        &spec,
        &none(),
    )));
    assert!(m.merged);
    let sha = m.sha.unwrap();
    assert!(sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(
        s.sim.log()[0].json(),
        json!({
            "merge_method": "squash",
            "sha": head_sha,
            "commit_title": "T",
            "commit_message": "M",
        })
    );
    assert!(s.sim.state().prs[0].merged);
}

#[test]
fn a_moved_head_is_precondition_failed_head_changed_a_draft_is_not_mergeable() {
    let s = setup();
    let moved = err_of(block_on(s.provider.pull_requests().merge(
        &repo(),
        7,
        &merge_spec(HostedMergeMethod::Merge, |m| {
            m.expected_head_sha = Some("0".repeat(40));
        }),
        &none(),
    )));
    assert_eq!(
        moved.details().get("reason").and_then(DetailValue::as_str),
        Some("headChanged")
    );
    let draft = err_of(block_on(s.provider.pull_requests().merge(
        &repo(),
        6,
        &HostedMergeSpec::new(HostedMergeMethod::Merge),
        &none(),
    )));
    assert_eq!(draft.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        draft.details().get("reason").and_then(DetailValue::as_str),
        Some("notMergeable")
    );
}

#[test]
fn merge_is_not_retried_on_server_errors() {
    let s = setup();
    s.sim.fail(
        "PUT /repos/acme/app/pulls/7/merge",
        502,
        FailOptions::default(),
    );
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().merge(
            &repo(),
            7,
            &HostedMergeSpec::new(HostedMergeMethod::Merge),
            &none()
        )))
        .code(),
        ErrorCode::Io
    );
    assert_eq!(s.sim.log().iter().filter(|r| r.method == "PUT").count(), 1);
}

fn delete_branch(method: HostedMergeMethod) -> HostedMergeSpec {
    merge_spec(method, |m| m.delete_branch = Some(true))
}

#[test]
fn delete_branch_removes_the_head_branch_of_a_same_repository_pull_request() {
    let s = setup();
    ok(block_on(s.provider.pull_requests().merge(
        &repo(),
        7,
        &delete_branch(HostedMergeMethod::Merge),
        &none(),
    )));
    assert_eq!(s.sim.state().deleted_refs, ["feature-x"]);
}

/// Only `delete_branch: Some(true)` deletes (TS `spec.deleteBranch === true`).
#[test]
fn an_unset_or_false_delete_branch_keeps_the_head_branch() {
    for delete_branch in [None, Some(false)] {
        let s = setup();
        ok(block_on(s.provider.pull_requests().merge(
            &repo(),
            7,
            &merge_spec(HostedMergeMethod::Merge, |m| {
                m.delete_branch = delete_branch;
            }),
            &none(),
        )));
        assert!(s.sim.state().deleted_refs.is_empty(), "{delete_branch:?}");
    }
}

#[test]
fn delete_branch_never_removes_the_base_branch_fails_softly_and_skips_deleted_forks() {
    let s = setup();
    s.sim.state().prs[0].head = "main".to_owned();
    ok(block_on(s.provider.pull_requests().merge(
        &repo(),
        7,
        &delete_branch(HostedMergeMethod::Merge),
        &none(),
    )));
    assert!(s.sim.state().deleted_refs.is_empty());

    let (logger, guard) = record_logs();
    let b = setup();
    b.sim.fail(
        "DELETE /repos/acme/app/git/refs/heads/feature-x",
        422,
        FailOptions::default(),
    );
    let m = ok(block_on(b.provider.pull_requests().merge(
        &repo(),
        7,
        &delete_branch(HostedMergeMethod::Merge),
        &none(),
    )));
    assert!(m.merged);
    assert_eq!(logger.find("github.pr.deleteBranchFailed").len(), 1);
    drop(guard);

    let c = setup();
    {
        let mut state = c.sim.state();
        let six = state.prs.iter_mut().find(|p| p.number == 6).unwrap();
        six.draft = false;
        six.head_repo = None;
    }
    ok(block_on(c.provider.pull_requests().merge(
        &repo(),
        6,
        &delete_branch(HostedMergeMethod::Rebase),
        &none(),
    )));
    assert!(c.sim.state().deleted_refs.is_empty());
}

#[test]
fn delete_branch_removes_a_branch_of_a_fork_when_the_fork_repository_is_known() {
    let s = setup();
    s.sim
        .state()
        .prs
        .iter_mut()
        .find(|p| p.number == 6)
        .unwrap()
        .draft = false;
    ok(block_on(s.provider.pull_requests().merge(
        &repo(),
        6,
        &delete_branch(HostedMergeMethod::Merge),
        &none(),
    )));
    assert!(s.sim.log().iter().any(|r| r.method == "DELETE"
        && r.path() == "/repos/hubot/app/git/refs/heads/fix-typo"));
}

#[test]
fn a_malformed_merge_response_is_reported_as_not_merged() {
    let http = scripted(vec![reply(200, &json!({ "message": "weird" }), &[])]);
    let h = scripted_provider(&http);
    let m = ok(block_on(h.provider.pull_requests().merge(
        &repo(),
        7,
        &HostedMergeSpec::new(HostedMergeMethod::Merge),
        &none(),
    )));
    assert!(!m.merged);
    assert_eq!(m.sha, None);
}

#[test]
fn merge_validates_numbers_and_requires_a_token() {
    let s = setup_with(github_com_sim(), anonymous());
    // TS passes -1; 0 is the out-of-range value a `u64` can hold.
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().merge(
            &repo(),
            0,
            &HostedMergeSpec::new(HostedMergeMethod::Merge),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().merge(
            &repo(),
            7,
            &HostedMergeSpec::new(HostedMergeMethod::Merge),
            &none()
        )))
        .code(),
        ErrorCode::AuthFailed
    );
}

// ---- pull requests: review -------------------------------------------------------------------

fn comment(
    path: &str,
    line: u32,
    side: HostedDiffSide,
    body: &str,
    suggestion: Option<&str>,
) -> HostedReviewComment {
    HostedReviewComment {
        path: path.to_owned(),
        line,
        side,
        body: body.to_owned(),
        suggestion: suggestion.map(str::to_owned),
    }
}

fn review(
    event: HostedReviewEvent,
    body: &str,
    comments: Vec<HostedReviewComment>,
) -> HostedReviewSpec {
    HostedReviewSpec {
        event,
        body: body.to_owned(),
        comments,
    }
}

#[test]
fn submits_events_line_comments_and_suggestions() {
    let s = setup();
    let r = ok(block_on(s.provider.pull_requests().review(
        &repo(),
        7,
        &review(
            HostedReviewEvent::RequestChanges,
            "Please fix",
            vec![
                comment("a.ts", 3, HostedDiffSide::Right, "nit", None),
                comment(
                    "b.ts",
                    9,
                    HostedDiffSide::Left,
                    "why",
                    Some("const x = `y`;"),
                ),
            ],
        ),
        &none(),
    )));
    assert_eq!(r.state, HostedReviewEvent::RequestChanges);
    assert_eq!(r.id, "8007");
    assert!(r.web_url.unwrap().contains("pullrequestreview-8007"));
    let body = s.sim.log()[0].json();
    assert_eq!(body["event"], "REQUEST_CHANGES");
    assert_eq!(body["comments"][0]["side"], "RIGHT");
    assert_eq!(body["comments"][1]["side"], "LEFT");
    assert_eq!(
        body["comments"][1]["body"],
        "why\n\n```suggestion\nconst x = `y`;\n```"
    );
}

#[test]
fn uses_a_longer_fence_when_the_suggestion_contains_backtick_runs() {
    let s = setup();
    ok(block_on(s.provider.pull_requests().review(
        &repo(),
        7,
        &review(
            HostedReviewEvent::Comment,
            "x",
            vec![comment(
                "a.md",
                1,
                HostedDiffSide::Right,
                "b",
                Some("```js\ncode\n```"),
            )],
        ),
        &none(),
    )));
    assert_eq!(
        s.sim.log()[0].json()["comments"][0]["body"],
        "b\n\n````suggestion\n```js\ncode\n```\n````"
    );
}

#[test]
fn approve_may_be_empty_comment_and_request_changes_need_text() {
    let s = setup();
    assert_eq!(
        ok(block_on(s.provider.pull_requests().review(
            &repo(),
            7,
            &review(HostedReviewEvent::Approve, "", Vec::new()),
            &none()
        )))
        .state,
        HostedReviewEvent::Approve
    );
    let before = s.http.requests().len();
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().review(
            &repo(),
            7,
            &review(HostedReviewEvent::Comment, " ", Vec::new()),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().review(
            &repo(),
            7,
            &review(HostedReviewEvent::RequestChanges, "", Vec::new()),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(s.http.requests().len(), before);
}

#[test]
fn a_review_without_id_is_a_parse_error() {
    let http = scripted(vec![reply(200, &json!({}), &[])]);
    let h = scripted_provider(&http);
    assert_eq!(
        err_of(block_on(h.provider.pull_requests().review(
            &repo(),
            7,
            &review(HostedReviewEvent::Approve, "", Vec::new()),
            &none()
        )))
        .code(),
        ErrorCode::ParseError
    );
}

#[test]
fn own_pull_request_approval_refusal_422_is_invalid_argument() {
    let s = setup();
    s.sim.fail(
        "POST /repos/acme/app/pulls/7/reviews",
        422,
        fail_body(&json!({
            "message": "Unprocessable Entity",
            "errors": ["Can not approve your own pull request"],
        })),
    );
    assert_eq!(
        err_of(block_on(s.provider.pull_requests().review(
            &repo(),
            7,
            &review(HostedReviewEvent::Approve, "", Vec::new()),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
}

// ---- issues ----------------------------------------------------------------------------------

fn issue_numbers(page: &gitaverse_ports::HostedPage<gitaverse_ports::HostedIssue>) -> Vec<u64> {
    page.items.iter().map(|i| i.number).collect()
}

#[test]
fn lists_open_issues_without_pull_requests_with_labels_and_users() {
    let s = setup();
    let page = ok(block_on(s.provider.issues().list(
        &repo(),
        &HostedIssueQuery::default(),
        &none(),
    )));
    assert_eq!(issue_numbers(&page), [1, 3]);
    let first = &page.items[0];
    assert_eq!(first.key, "#1");
    assert_eq!(first.state, HostedIssueState::Open);
    assert_eq!(first.labels, ["bug"]);
    assert_eq!(first.body, "It crashes");
    let assignees: Vec<&str> = first.assignees.iter().map(|a| a.login.as_str()).collect();
    assert_eq!(assignees, ["octocat"]);
}

#[test]
fn filters_by_state_assignee_author_and_labels_as_sent() {
    let s = setup();
    let list = |q: HostedIssueQuery| {
        issue_numbers(&ok(block_on(s.provider.issues().list(
            &repo(),
            &q,
            &none(),
        ))))
    };
    assert_eq!(
        list(issue_query(|q| q.state = Some(HostedIssueStateFilter::All))),
        [1, 2, 3]
    );
    assert_eq!(
        list(issue_query(
            |q| q.state = Some(HostedIssueStateFilter::Closed)
        )),
        [2]
    );
    assert_eq!(
        list(issue_query(|q| q.assignee = Some("octocat".to_owned()))),
        [1]
    );
    assert_eq!(
        list(issue_query(|q| q.author = Some("hubot".to_owned()))),
        [1]
    );
    assert_eq!(
        list(issue_query(
            |q| q.labels = strings(&["enhancement", "good first issue"])
        )),
        [3]
    );
    assert_eq!(
        s.sim.log().last().unwrap().param("labels").as_deref(),
        Some("enhancement,good first issue")
    );
}

#[test]
fn free_text_uses_the_search_api_with_quoted_labels() {
    let s = setup();
    let r = ok(block_on(s.provider.issues().list(
        &repo(),
        &issue_query(|q| {
            q.search = Some("crash".to_owned());
            q.state = Some(HostedIssueStateFilter::Open);
            q.labels = strings(&["good first issue"]);
            q.assignee = Some("octocat".to_owned());
            q.author = Some("hubot".to_owned());
        }),
        &none(),
    )));
    assert!(r.items.is_empty());
    assert_eq!(
        s.sim.log()[0].param("q").as_deref(),
        Some(
            "repo:acme/app is:issue is:open assignee:octocat author:hubot label:\"good first issue\" crash"
        )
    );
    let dark = ok(block_on(s.provider.issues().list(
        &repo(),
        &issue_query(|q| {
            q.search = Some("dark".to_owned());
            q.state = Some(HostedIssueStateFilter::All);
        }),
        &none(),
    )));
    assert_eq!(issue_numbers(&dark), [3]);
}

#[test]
fn pagination_skips_pull_request_entries_without_losing_the_cursor() {
    let s = setup();
    s.sim.state().max_per_page = 2;
    let first = ok(block_on(s.provider.issues().list(
        &repo(),
        &issue_query(|q| {
            q.state = Some(HostedIssueStateFilter::All);
            q.page.per_page = Some(2);
        }),
        &none(),
    )));
    assert_eq!(issue_numbers(&first), [1, 2]);
    assert_eq!(first.next_cursor.as_deref(), Some("2"));
    let second = ok(block_on(s.provider.issues().list(
        &repo(),
        &issue_query(|q| {
            q.state = Some(HostedIssueStateFilter::All);
            q.page.per_page = Some(2);
            q.page.cursor = Some("2".to_owned());
        }),
        &none(),
    )));
    assert_eq!(issue_numbers(&second), [3]);
}

#[test]
fn get_returns_an_issue_a_pull_request_number_is_not_found_unknown_is_not_found() {
    let s = setup();
    assert_eq!(
        ok(block_on(s.provider.issues().get(&repo(), 3, &none()))).title,
        "Feature request: dark mode"
    );
    assert_eq!(
        err_of(block_on(s.provider.issues().get(&repo(), 7, &none()))).code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        err_of(block_on(s.provider.issues().get(&repo(), 99, &none()))).code(),
        ErrorCode::NotFound
    );
}

#[test]
fn create_sends_the_spec_blank_titles_never_reach_the_network() {
    let s = setup();
    let i = ok(block_on(s.provider.issues().create(
        &repo(),
        &HostedIssueSpec {
            title: "Ünï \u{1F680}".to_owned(),
            body: "a\r\nb".to_owned(),
            labels: strings(&["bug"]),
            assignees: strings(&["octocat"]),
        },
        &none(),
    )));
    assert_eq!(i.title, "Ünï \u{1F680}");
    assert_eq!(i.body, "a\r\nb");
    assert_eq!(i.labels, ["bug"]);
    assert_eq!(i.state, HostedIssueState::Open);
    let before = s.sim.log().len();
    assert_eq!(
        err_of(block_on(s.provider.issues().create(
            &repo(),
            &HostedIssueSpec {
                title: "   ".to_owned(),
                ..HostedIssueSpec::default()
            },
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.issues().create(
            &repo(),
            &HostedIssueSpec {
                title: "x".to_owned(),
                assignees: strings(&["a b"]),
                ..HostedIssueSpec::default()
            },
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(s.sim.log().len(), before);
}

#[test]
fn update_sends_only_the_given_fields_an_empty_patch_just_reads() {
    let s = setup();
    let u = ok(block_on(s.provider.issues().update(
        &repo(),
        1,
        &HostedIssuePatch {
            state: Some(HostedIssueState::Closed),
            title: Some("Done".to_owned()),
            labels: Some(strings(&["x"])),
            assignees: Some(Vec::new()),
            body: Some("b".to_owned()),
        },
        &none(),
    )));
    assert_eq!(u.state, HostedIssueState::Closed);
    assert_eq!(u.title, "Done");
    assert_eq!(u.labels, ["x"]);
    assert_eq!(u.assignees, Vec::<HostedUser>::new());
    assert_eq!(u.body, "b");
    assert_eq!(
        s.sim.log()[0].json(),
        json!({ "title": "Done", "body": "b", "state": "closed", "labels": ["x"], "assignees": [] })
    );
    ok(block_on(s.provider.issues().update(
        &repo(),
        1,
        &HostedIssuePatch::default(),
        &none(),
    )));
    assert_eq!(s.sim.log().last().unwrap().method, "GET");
    assert_eq!(
        err_of(block_on(s.provider.issues().update(
            &repo(),
            1,
            &HostedIssuePatch {
                title: Some(" ".to_owned()),
                ..HostedIssuePatch::default()
            },
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.issues().update(
            &repo(),
            1,
            &HostedIssuePatch {
                assignees: Some(strings(&["a b"])),
                ..HostedIssuePatch::default()
            },
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.issues().update(
            &repo(),
            0,
            &HostedIssuePatch::default(),
            &none()
        )))
        .code(),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn rejects_hostile_labels_and_filters() {
    let s = setup();
    let queries = [
        issue_query(|q| q.labels = strings(&["a,b"])),
        issue_query(|q| q.labels = strings(&["a\"b"])),
        issue_query(|q| q.labels = strings(&[" "])),
        issue_query(|q| q.assignee = Some("a b".to_owned())),
        issue_query(|q| q.author = Some("x\ny".to_owned())),
    ];
    for q in &queries {
        assert_eq!(
            err_of(block_on(s.provider.issues().list(&repo(), q, &none()))).code(),
            ErrorCode::InvalidArgument,
            "{q:?}"
        );
    }
    assert!(s.http.requests().is_empty());
}

// ---- ciStatus --------------------------------------------------------------------------------

#[test]
fn merges_commit_statuses_and_check_runs_into_one_state() {
    let s = setup();
    let ci = ok(block_on(s.provider.ci_status(
        &repo(),
        "feature-x",
        &none(),
    )));
    assert_eq!(ci.sha, "6d".repeat(20));
    assert_eq!(ci.state, HostedCiState::Success);
    let checks: Vec<(&str, HostedCiState)> = ci
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state))
        .collect();
    assert_eq!(
        checks,
        [
            ("ci/legacy", HostedCiState::Success),
            ("build", HostedCiState::Success),
            ("lint", HostedCiState::Success)
        ]
    );
    assert_eq!(
        ci.url,
        Some(format!(
            "https://github.com/acme/app/commit/{}/checks",
            "6d".repeat(20)
        ))
    );
    let pending = ok(block_on(s.provider.ci_status(
        &repo(),
        &"5c".repeat(20),
        &none(),
    )));
    assert_eq!(pending.state, HostedCiState::Pending);
}

#[test]
fn reports_none_when_nothing_reported() {
    let http = scripted(vec![
        reply(
            200,
            &json!({ "sha": "abc1234", "state": "pending", "statuses": [] }),
            &[],
        ),
        reply(200, &json!({ "total_count": 0, "check_runs": [] }), &[]),
    ]);
    let h = scripted_provider(&http);
    assert_eq!(
        ok(block_on(h.provider.ci_status(&repo(), "abc1234", &none()))).state,
        HostedCiState::None
    );
}

#[test]
fn degrades_to_statuses_when_check_runs_are_forbidden_or_missing_other_failures_propagate() {
    for status in [403, 404] {
        let s = setup();
        s.sim.fail("/check-runs", status, FailOptions::default());
        let ci = ok(block_on(s.provider.ci_status(
            &repo(),
            "feature-x",
            &none(),
        )));
        let names: Vec<&str> = ci.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["ci/legacy"], "{status}");
    }
    let s = setup();
    s.sim.fail("/check-runs", 500, times(9));
    assert_eq!(
        err_of(settle(
            s.provider.ci_status(&repo(), "feature-x", &none()),
            &s.clock
        ))
        .code(),
        ErrorCode::Io
    );
}

#[test]
fn follows_check_run_pages_up_to_a_bound() {
    let run =
        |n: u32| json!({ "name": format!("r{n}"), "status": "completed", "conclusion": "success" });
    let next = |page: u32| format!("<https://api.github.com/x?page={page}>; rel=\"next\"");
    let http = scripted(vec![
        reply(200, &json!({ "sha": "abc1234", "statuses": [] }), &[]),
        reply(
            200,
            &json!({ "check_runs": [run(1)] }),
            &[("link", &next(2))],
        ),
        reply(
            200,
            &json!({ "check_runs": [run(2)] }),
            &[("link", &next(3))],
        ),
        reply(200, &json!({ "check_runs": [run(3)] }), &[]),
    ]);
    let h = scripted_provider(&http);
    let ci = ok(block_on(h.provider.ci_status(&repo(), "abc1234", &none())));
    let names: Vec<&str> = ci.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["r1", "r2", "r3"]);
    let endless = Arc::new(ScriptedHttp::with_fallback(
        vec![reply(
            200,
            &json!({ "sha": "abc1234", "statuses": [] }),
            &[],
        )],
        Some(reply(
            200,
            &json!({ "check_runs": [run(1)] }),
            &[("link", &next(2))],
        )),
    ));
    let h = scripted_provider(&endless);
    assert_eq!(
        ok(block_on(h.provider.ci_status(&repo(), "abc1234", &none())))
            .checks
            .len(),
        5
    );
}

#[test]
fn unknown_refs_are_an_error_from_github_hostile_refs_never_reach_the_network() {
    let s = setup();
    assert_eq!(
        err_of(block_on(s.provider.ci_status(&repo(), "nope", &none()))).code(),
        ErrorCode::InvalidArgument
    );
    let n = s.http.requests().len();
    for reference in ["", "a b", "a/../b", "x?y", "--exec"] {
        let r = block_on(s.provider.ci_status(&repo(), reference, &none()));
        if reference == "--exec" {
            assert!(r.is_ok() || r.unwrap_err().code() == ErrorCode::InvalidArgument);
        } else {
            assert_eq!(
                err_of(r).code(),
                ErrorCode::InvalidArgument,
                "{reference:?}"
            );
        }
    }
    assert!(s.http.requests().len() <= n + 1);
}

#[test]
fn encodes_refs_with_slashes_segment_by_segment() {
    let http = Arc::new(ScriptedHttp::with_fallback(
        Vec::new(),
        Some(reply(404, &json!({}), &[])),
    ));
    let h = scripted_provider(&http);
    let _ = block_on(h.provider.ci_status(&repo(), "feature/ü_x", &none()));
    assert!(
        http.requests()[0]
            .url
            .contains("/commits/feature/%C3%BC_x/status")
    );
}

#[test]
fn a_status_payload_without_sha_is_a_parse_error() {
    let http = scripted(vec![reply(200, &json!({ "statuses": [] }), &[])]);
    let h = scripted_provider(&http);
    assert_eq!(
        err_of(block_on(h.provider.ci_status(&repo(), "abc1234", &none()))).code(),
        ErrorCode::ParseError
    );
}

// ---- templates -------------------------------------------------------------------------------

#[test]
fn finds_the_default_template_and_the_template_directory_case_insensitively() {
    let s = setup();
    let t = ok(block_on(s.provider.templates(&repo(), &none())));
    let names: Vec<&str> = t.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["default", "bugfix.md", "feature.md"]);
    assert_eq!(t[0].body, "## Summary\n\r\nWhat changed? ✨\n");
}

#[test]
fn is_empty_for_repositories_without_templates_even_empty_repositories_404_409() {
    let http = Arc::new(ScriptedHttp::with_fallback(
        Vec::new(),
        Some(reply(404, &json!({}), &[])),
    ));
    let h = scripted_provider(&http);
    assert!(ok(block_on(h.provider.templates(&repo(), &none()))).is_empty());
    assert_eq!(http.requests().len(), 3);
    let empty = Arc::new(ScriptedHttp::with_fallback(
        Vec::new(),
        Some(reply(
            409,
            &json!({ "message": "Git Repository is empty." }),
            &[],
        )),
    ));
    let h = scripted_provider(&empty);
    assert!(ok(block_on(h.provider.templates(&repo(), &none()))).is_empty());
}

#[test]
fn propagates_auth_and_server_failures() {
    let s = setup();
    s.sim.fail("/contents/.github", 401, FailOptions::default());
    assert_eq!(
        err_of(block_on(s.provider.templates(&repo(), &none()))).code(),
        ErrorCode::AuthFailed
    );
}

#[test]
fn only_the_first_default_template_counts_and_the_directory_is_bounded() {
    let entries = json!([
        { "name": "pull_request_template.md", "path": ".github/pull_request_template.md", "type": "file" },
        { "name": "PULL_REQUEST_TEMPLATE.md", "path": ".github/PULL_REQUEST_TEMPLATE.md", "type": "file" },
        { "name": "PULL_REQUEST_TEMPLATE", "path": ".github/PULL_REQUEST_TEMPLATE", "type": "dir" },
        { "bad": true },
    ]);
    let many: Vec<Value> = (0..50)
        .map(|i| {
            json!({
                "name": format!("t{i}.md"),
                "path": format!(".github/PULL_REQUEST_TEMPLATE/t{i}.md"),
                "type": "file",
            })
        })
        .collect();
    let http = Arc::new(ScriptedHttp::with_fallback(
        vec![
            reply(200, &entries, &[]),
            Step::status(200).body("first"),
            reply(200, &json!(many), &[]),
        ],
        Some(Step::dynamic(|req| {
            if support::scripted::header(req, "accept").is_some_and(|a| a.contains("raw")) {
                Step::status(200).body("body")
            } else {
                reply(404, &json!({}), &[])
            }
        })),
    ));
    let h = scripted_provider(&http);
    let t = ok(block_on(h.provider.templates(&repo(), &none())));
    assert_eq!(t[0].name, "default");
    assert_eq!(t[0].body, "first");
    assert!(t.len() <= 21);
}

// ---- uploadSshKey ----------------------------------------------------------------------------

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl user@host";

#[test]
fn uploads_a_key_and_returns_its_id_and_title() {
    let s = setup();
    let key = ok(block_on(s.provider.upload_ssh_key("Laptop", KEY, &none())));
    assert_eq!((key.id.as_str(), key.title.as_str()), ("100", "Laptop"));
    assert_eq!(
        s.sim.log()[0].json(),
        json!({ "title": "Laptop", "key": KEY })
    );
}

#[test]
fn a_duplicate_key_is_precondition_failed_already_exists() {
    let s = setup();
    ok(block_on(s.provider.upload_ssh_key("A", KEY, &none())));
    let e = err_of(block_on(s.provider.upload_ssh_key("B", KEY, &none())));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("alreadyExists")
    );
}

#[test]
fn refuses_malformed_keys_without_network() {
    let two_lines = format!("{KEY}\nssh-rsa AAAA");
    for k in [
        "",
        "not a key",
        "ssh-ed25519",
        two_lines.as_str(),
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        "ssh-ed25519 AAAA\u{0} x",
    ] {
        let s = setup();
        assert_eq!(
            err_of(block_on(s.provider.upload_ssh_key("T", k, &none()))).code(),
            ErrorCode::InvalidArgument,
            "{k:?}"
        );
        assert!(s.http.requests().is_empty());
    }
}

#[test]
fn refuses_blank_or_multi_line_titles_accepts_keys_without_comments_and_ecdsa_sk_types() {
    let s = setup();
    assert_eq!(
        err_of(block_on(s.provider.upload_ssh_key(" ", KEY, &none()))).code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_of(block_on(s.provider.upload_ssh_key("a\nb", KEY, &none()))).code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        ok(block_on(s.provider.upload_ssh_key(
            "x",
            "ecdsa-sha2-nistp256 AAAAE2VjZHNh",
            &none()
        )))
        .id,
        "100"
    );
    assert_eq!(
        ok(block_on(s.provider.upload_ssh_key(
            "y",
            "sk-ssh-ed25519@openssh.com AAAAGnNr",
            &none()
        )))
        .id,
        "101"
    );
}

#[test]
fn requires_a_token_and_does_not_leak_the_key_into_errors() {
    let s = setup_with(github_com_sim(), anonymous());
    let e = err_of(block_on(s.provider.upload_ssh_key("T", KEY, &none())));
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    assert!(!serde_json::to_string(&e).unwrap().contains("AAAAC3Nza"));
}

// ---- failure handling shared by every call ---------------------------------------------------

#[test]
fn bad_credentials_are_auth_failed_and_never_echo_the_token() {
    let s = setup_with(
        github_com_sim(),
        ProviderOptions {
            token: Some(Some("ghp_FAKEnotthetoken00000000000000000".to_owned())),
            ..ProviderOptions::default()
        },
    );
    let e = err_of(block_on(s.provider.current_user(&none())));
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    assert!(!serde_json::to_string(&e).unwrap().contains("ghp_FAKEnot"));
}

#[test]
fn rate_limits_surface_as_retryable_io_with_retry_after_ms() {
    let s = setup();
    s.sim.fail(
        "GET /user",
        429,
        FailOptions {
            headers: vec![("retry-after".to_owned(), "120".to_owned())],
            ..FailOptions::default()
        },
    );
    let e = err_of(block_on(s.provider.current_user(&none())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(
        e.details()
            .get("retryAfterMs")
            .and_then(DetailValue::as_i64),
        Some(120_000)
    );
}

#[test]
fn transient_502s_on_reads_are_retried_transparently() {
    let s = setup();
    s.sim.fail("GET /user", 502, times(2));
    assert_eq!(
        ok(settle(s.provider.current_user(&none()), &s.clock)).login,
        "octocat"
    );
}

#[test]
fn abort_during_a_call_returns_cancelled() {
    let s = setup();
    let token = CancellationToken::new();
    token.cancel();
    let o = CallOptions::with_cancel(token);
    let r = repo();
    let codes = [
        block_on(s.provider.current_user(&o))
            .err()
            .map(|e| e.code()),
        block_on(s.provider.repo(&r, &o)).err().map(|e| e.code()),
        block_on(
            s.provider
                .issues()
                .list(&r, &HostedIssueQuery::default(), &o),
        )
        .err()
        .map(|e| e.code()),
        block_on(s.provider.ci_status(&r, "main", &o))
            .err()
            .map(|e| e.code()),
        block_on(s.provider.templates(&r, &o))
            .err()
            .map(|e| e.code()),
    ];
    assert!(
        codes.iter().all(|c| *c == Some(ErrorCode::Cancelled)),
        "{codes:?}"
    );
}

#[test]
fn ghes_token_and_base_url_requests_go_to_api_v3_and_carry_the_token_only_there() {
    let s = setup_with(
        ghes_sim(),
        ProviderOptions {
            host: Some("ghe.example.com".to_owned()),
            ..ProviderOptions::default()
        },
    );
    ok(block_on(s.provider.current_user(&none())));
    let log = s.sim.log();
    assert_eq!(log[0].url.as_str(), "https://ghe.example.com/api/v3/user");
    assert_eq!(
        log[0].headers.get("authorization").map(String::as_str),
        Some(format!("Bearer {TOKEN}").as_str())
    );
}

#[test]
fn huge_pages_and_unicode_survive_mapping() {
    let items: Vec<Value> = (0..100)
        .map(|i| {
            json!({
                "number": i + 1,
                "title": format!("Ünï {i} \u{1F680}"),
                "body": "x".repeat(10_000),
                "state": "open",
                "html_url": format!("https://github.com/acme/app/issues/{}", i + 1),
                "user": { "login": "octocat" },
                "labels": [],
                "assignees": [],
            })
        })
        .collect();
    let http = scripted(vec![reply(200, &json!(items), &[])]);
    let h = scripted_provider(&http);
    let page = ok(block_on(h.provider.issues().list(
        &repo(),
        &issue_query(|q| q.page.per_page = Some(100)),
        &none(),
    )));
    assert_eq!(page.items.len(), 100);
    assert_eq!(page.items[99].title, "Ünï 99 \u{1F680}");
}

#[test]
fn a_non_array_list_payload_is_a_parse_error() {
    let http = scripted(vec![reply(200, &json!({ "not": "a list" }), &[])]);
    let h = scripted_provider(&http);
    assert_eq!(
        err_of(block_on(
            h.provider.repos(&HostedRepoQuery::default(), &none())
        ))
        .code(),
        ErrorCode::ParseError
    );
}

#[test]
fn an_item_that_cannot_be_mapped_fails_the_page() {
    let http = scripted(vec![reply(200, &json!([{ "number": 1 }]), &[])]);
    let h = scripted_provider(&http);
    assert_eq!(
        err_of(block_on(h.provider.issues().list(
            &repo(),
            &HostedIssueQuery::default(),
            &none()
        )))
        .code(),
        ErrorCode::ParseError
    );
}

#[test]
fn every_future_is_send() {
    // Rust-only: port futures must be `Send` (coding standards §9).
    fn assert_send<T: Send>(_: &T) {}
    let s = setup();
    let o = none();
    let r = repo();
    assert_send(&s.provider.current_user(&o));
    assert_send(
        &s.provider
            .pull_requests()
            .list(&r, &HostedPrQuery::default(), &o),
    );
    assert_send(&s.provider.templates(&r, &o));
}
