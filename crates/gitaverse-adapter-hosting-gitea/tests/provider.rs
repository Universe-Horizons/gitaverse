//! Port of `provider.test.ts`: the provider against the in-memory Gitea behind a
//! `FakeHttpClient` (no network).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

mod support;

use std::sync::Arc;

use gitaverse_kernel::{CallOptions, CancellationToken, DetailValue, ErrorCode};
use gitaverse_ports::{
    HostedAffiliation, HostedCiCheck, HostedCiState, HostedDiffSide, HostedForkSpec,
    HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedIssueState, HostedIssueStateFilter,
    HostedMergeMethod, HostedMergeSpec, HostedPageQuery, HostedPrHead, HostedPrQuery,
    HostedPrState, HostedPrStateFilter, HostedPrTemplate, HostedRepoQuery, HostedRepoSpec,
    HostedReviewComment, HostedReviewEvent, HostedReviewSpec, HostedReviewState, HostedSshKey,
    HostedUser, HostingProviderPort, HttpMethod,
};
use gitaverse_testing::{FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer};
use serde_json::json;
use support::fake_gitea::{FailPath, FakeReview, FakeStatus, IssueSpec, PullSpec, RepoOptions};
use support::{
    GOOD_TOKEN, HOST, Rig, app, body_of, code, fail, header, make_rig, make_rig_with, none,
    outcome, path_of, pr_spec, query_of, reason, repo_id, val,
};

/// TS `seeded()`: a rig with `acme/app` ("The app").
fn seeded() -> (Rig, String) {
    let rig = make_rig();
    let repo = rig.world.add_repo(
        "acme",
        "app",
        RepoOptions {
            description: Some("The app".to_owned()),
            ..RepoOptions::default()
        },
    );
    (rig, repo)
}

fn logins(users: &[HostedUser]) -> Vec<String> {
    users.iter().map(|u| u.login.clone()).collect()
}

fn pr_query(state: Option<HostedPrStateFilter>) -> HostedPrQuery {
    HostedPrQuery {
        state,
        ..HostedPrQuery::default()
    }
}

fn page(cursor: Option<&str>, per_page: Option<u32>) -> HostedPageQuery {
    HostedPageQuery {
        cursor: cursor.map(str::to_owned),
        per_page,
    }
}

fn cancelled() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

fn detail_i64(e: &gitaverse_kernel::AppError, key: &str) -> Option<i64> {
    e.details().get(key).and_then(DetailValue::as_i64)
}

// ---------------------------------------------------------------------------------------------
// GiteaProvider identity
// ---------------------------------------------------------------------------------------------

#[test]
fn matches_its_host_and_the_host_of_the_base_url_case_insensitively() {
    let rig = make_rig();
    let p = rig.connect(None, Some("https://Code.Example.org/gitea"));
    assert_eq!(p.id(), "gitea");
    assert!(p.matches(&HOST.to_uppercase()));
    assert!(p.matches("code.example.org"));
    assert!(!p.matches("other.example"));
}

#[test]
fn an_invalid_base_url_fails_requests_with_invalid_argument_and_never_touches_the_network() {
    let rig = make_rig();
    // TS passes the token `t`; a one-letter secret would redact every `t` of this test binary.
    let p = rig.connect(Some("fake-config-token"), Some("ftp://x"));
    assert_eq!(code(&rig.run(p.repo(&app(), &none()))), "InvalidArgument");
    assert!(rig.requests().is_empty());
}

// ---------------------------------------------------------------------------------------------
// users and repositories
// ---------------------------------------------------------------------------------------------

#[test]
fn current_user_maps_login_full_name_and_avatar_and_sends_the_token_as_a_secret_header() {
    let (rig, _) = seeded();
    let u = val(rig.run(rig.provider.current_user(&none())));
    assert_eq!(
        u,
        HostedUser {
            login: "ann".to_owned(),
            name: Some("Ann Example".to_owned()),
            avatar_url: Some("https://git.example.test/avatars/ann".to_owned()),
        }
    );
    let reqs = rig.requests();
    assert!(matches!(
        reqs[0].headers.get("authorization"),
        Some(gitaverse_ports::HeaderValue::Secret(_))
    ));
    assert_eq!(
        header(&reqs[0], "authorization"),
        Some(format!("token {GOOD_TOKEN}"))
    );
    assert_eq!(reqs[0].url, "https://git.example.test/api/v1/user");
}

#[test]
fn anonymous_current_user_is_auth_failed_without_a_request_a_refused_token_is_auth_failed() {
    let (rig, _) = seeded();
    assert_eq!(
        code(&rig.run(rig.connect(None, None).current_user(&none()))),
        "AuthFailed"
    );
    assert!(rig.requests().is_empty());
    assert_eq!(
        code(&rig.run(rig.connect(Some("fake-wrong"), None).current_user(&none()))),
        "AuthFailed"
    );
}

#[test]
fn repo_maps_clone_urls_private_flag_and_the_parent_of_a_fork() {
    let (rig, repo) = seeded();
    rig.world.add_repo(
        "ann",
        "app",
        RepoOptions {
            parent: Some("acme/app".to_owned()),
            ..RepoOptions::default()
        },
    );
    assert!(!rig.world.repo(&repo).private);
    let r = val(rig.run(rig.provider.repo(&repo_id("ann", "app"), &none())));
    assert!(r.fork);
    assert_eq!(r.parent, Some(app()));
    assert_eq!(r.https_clone_url, "https://git.example.test/ann/app.git");
    assert_eq!(
        r.ssh_clone_url.as_deref(),
        Some("git@git.example.test:ann/app.git")
    );
    assert_eq!(r.default_branch.as_deref(), Some("main"));
    assert_eq!(r.updated_at, 1_709_287_200);
    assert_eq!(rig.world.repo("ann/app").name, "app");
}

#[test]
fn a_private_repository_is_not_found_for_anonymous_callers_as_on_the_server() {
    let (rig, _) = seeded();
    rig.world.add_repo(
        "acme",
        "secret",
        RepoOptions {
            private: true,
            ..RepoOptions::default()
        },
    );
    assert_eq!(
        code(
            &rig.run(
                rig.connect(None, None)
                    .repo(&repo_id("acme", "secret"), &none())
            )
        ),
        "NotFound"
    );
}

#[test]
fn rejects_owners_and_names_that_could_escape_the_url_path() {
    let (rig, _) = seeded();
    for (owner, name) in [
        ("..", "app"),
        ("a/b", "app"),
        ("acme", "../../admin"),
        ("acme", "app?x=1"),
        ("acme", "a b"),
        ("", "app"),
    ] {
        assert_eq!(
            code(&rig.run(rig.provider.repo(&repo_id(owner, name), &none()))),
            "InvalidArgument",
            "{owner}/{name}"
        );
    }
    assert!(rig.requests().is_empty());
}

#[test]
fn repos_lists_the_repositories_of_the_user_paginating_with_an_opaque_cursor() {
    let rig = make_rig();
    for i in 0..5 {
        rig.world
            .add_repo("ann", &format!("r{i}"), RepoOptions::default());
    }
    rig.world
        .add_repo("acme", "public-org-repo", RepoOptions::default());
    let q = |cursor: Option<&str>| HostedRepoQuery {
        page: page(cursor, Some(2)),
        ..HostedRepoQuery::default()
    };
    let p1 = val(rig.run(rig.provider.repos(&q(None), &none())));
    assert_eq!(p1.items.len(), 2);
    assert_eq!(p1.next_cursor.as_deref(), Some("2"));
    let mut seen: Vec<String> = p1.items.iter().map(|r| r.id.name.clone()).collect();
    let mut cursor = p1.next_cursor;
    while let Some(c) = cursor {
        let page = val(rig.run(rig.provider.repos(&q(Some(&c)), &none())));
        for r in &page.items {
            assert!(!seen.contains(&r.id.name));
            seen.push(r.id.name.clone());
        }
        cursor = page.next_cursor;
    }
    assert_eq!(seen.len(), 6);
}

#[test]
fn repos_mine_keeps_only_repositories_owned_by_the_user() {
    let rig = make_rig();
    rig.world.add_repo("ann", "mine1", RepoOptions::default());
    rig.world.add_repo("acme", "theirs", RepoOptions::default());
    let q = HostedRepoQuery {
        affiliation: Some(HostedAffiliation::Mine),
        ..HostedRepoQuery::default()
    };
    let page = val(rig.run(rig.provider.repos(&q, &none())));
    let names: Vec<_> = page.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["mine1"]);
}

#[test]
fn repos_by_owner_uses_the_organisation_endpoint_and_falls_back_to_the_user_endpoint() {
    let rig = make_rig();
    rig.world.add_repo("acme", "one", RepoOptions::default());
    rig.world.add_repo("ann", "two", RepoOptions::default());
    let by = |owner: &str| HostedRepoQuery {
        owner: Some(owner.to_owned()),
        ..HostedRepoQuery::default()
    };
    let names = |owner: &str| -> Vec<String> {
        val(rig.run(rig.provider.repos(&by(owner), &none())))
            .items
            .iter()
            .map(|r| r.id.name.clone())
            .collect()
    };
    assert_eq!(names("acme"), ["one"]);
    assert_eq!(names("ann"), ["two"]);
    assert!(
        rig.requests()
            .iter()
            .any(|r| path_of(r) == "/api/v1/users/ann/repos")
    );
    assert_eq!(
        code(&rig.run(rig.provider.repos(&by("nobody"), &none()))),
        "NotFound"
    );
}

#[test]
fn repos_search_uses_the_search_endpoint_works_anonymously_and_filters_by_text() {
    let rig = make_rig();
    rig.world.add_repo(
        "acme",
        "widget",
        RepoOptions {
            description: Some("Blue things".to_owned()),
            ..RepoOptions::default()
        },
    );
    rig.world.add_repo("acme", "gadget", RepoOptions::default());
    let anon = rig.connect(None, None);
    let q = HostedRepoQuery {
        search: Some("WIDGET".to_owned()),
        ..HostedRepoQuery::default()
    };
    let res = val(rig.run(anon.repos(&q, &none())));
    let names: Vec<_> = res.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["widget"]);
    let q = HostedRepoQuery {
        search: Some("blue".to_owned()),
        owner: Some("acme".to_owned()),
        ..HostedRepoQuery::default()
    };
    let by_desc = val(rig.run(anon.repos(&q, &none())));
    let names: Vec<_> = by_desc.items.iter().map(|r| r.id.name.as_str()).collect();
    assert_eq!(names, ["widget"]);
}

#[test]
fn repos_without_credentials_is_auth_failed() {
    let rig = make_rig();
    assert_eq!(
        code(
            &rig.run(
                rig.connect(None, None)
                    .repos(&HostedRepoQuery::default(), &none())
            )
        ),
        "AuthFailed"
    );
}

#[test]
fn an_invalid_cursor_or_owner_is_invalid_argument() {
    let (rig, _) = seeded();
    for q in [
        HostedRepoQuery {
            page: page(Some("abc"), None),
            ..HostedRepoQuery::default()
        },
        HostedRepoQuery {
            page: page(Some("0"), None),
            ..HostedRepoQuery::default()
        },
        HostedRepoQuery {
            owner: Some("a/b".to_owned()),
            ..HostedRepoQuery::default()
        },
    ] {
        assert_eq!(
            code(&rig.run(rig.provider.repos(&q, &none()))),
            "InvalidArgument"
        );
    }
}

#[test]
fn clamps_per_page_to_the_1_100_range_sent_to_the_server() {
    let (rig, _) = seeded();
    for per_page in [1000, 0] {
        let q = HostedRepoQuery {
            page: page(None, Some(per_page)),
            ..HostedRepoQuery::default()
        };
        let _ = rig.run(rig.provider.repos(&q, &none()));
    }
    let limits: Vec<_> = rig
        .requests()
        .iter()
        .map(|r| query_of(r, "limit"))
        .collect();
    assert_eq!(limits, [Some("100".to_owned()), Some("1".to_owned())]);
}

#[test]
fn create_repo_in_the_user_namespace_in_an_organisation_and_refuses_duplicates() {
    let rig = make_rig();
    rig.world.add_user("acme", "x");
    let spec = |name: &str, owner: Option<&str>, private: bool| HostedRepoSpec {
        name: name.to_owned(),
        owner: owner.map(str::to_owned),
        private,
        ..HostedRepoSpec::default()
    };
    let mine = val(rig.run(rig.provider.create_repo(
        &HostedRepoSpec {
            description: Some("d".to_owned()),
            initialize: true,
            ..spec("new", None, true)
        },
        &none(),
    )));
    assert_eq!(mine.id.owner, "ann");
    assert!(mine.private);
    assert_eq!(mine.description, "d");
    let own = val(rig.run(
        rig.provider
            .create_repo(&spec("other", Some("ann"), false), &none()),
    ));
    assert_eq!(own.id.owner, "ann");
    let dup = rig.run(rig.provider.create_repo(&spec("new", None, false), &none()));
    assert_eq!(code(&dup), "PreconditionFailed");
    assert_eq!(reason(&dup).as_deref(), Some("alreadyExists"));
    assert_eq!(
        code(&rig.run(rig.provider.create_repo(&spec("x y", None, false), &none()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(
            &rig.run(
                rig.provider
                    .create_repo(&spec("n", Some("ghost-org"), false), &none())
            )
        ),
        "NotFound"
    );
}

#[test]
fn create_repo_sends_auto_init_and_readme_only_when_initialising() {
    let rig = make_rig();
    for (name, initialize) in [("a", false), ("b", true)] {
        let spec = HostedRepoSpec {
            name: name.to_owned(),
            initialize,
            ..HostedRepoSpec::default()
        };
        let _ = rig.run(rig.provider.create_repo(&spec, &none()));
    }
    let bodies: Vec<_> = rig.requests().iter().map(body_of).collect();
    assert_eq!(bodies[0]["auto_init"], json!(false));
    assert!(bodies[0].get("readme").is_none());
    assert_eq!(bodies[1]["auto_init"], json!(true));
    assert_eq!(bodies[1]["readme"], json!("Default"));
}

#[test]
fn forks_list_create_user_and_organisation_namespace_duplicate_is_already_exists() {
    let (rig, _) = seeded();
    rig.world.add_user("acme-org", "y");
    let forks = rig.provider.forks();
    let f = val(rig.run(forks.create(&app(), &HostedForkSpec::default(), &none())));
    assert_eq!(f.id, repo_id("ann", "app"));
    assert_eq!(f.parent, Some(app()));
    assert_eq!(
        reason(&rig.run(forks.create(&app(), &HostedForkSpec::default(), &none()))).as_deref(),
        Some("alreadyExists")
    );
    let named = val(rig.run(forks.create(
        &app(),
        &HostedForkSpec {
            owner: Some("bob".to_owned()),
            name: Some("copy".to_owned()),
        },
        &none(),
    )));
    assert_eq!(named.id, repo_id("bob", "copy"));
    let list = val(rig.run(forks.list(&app(), &HostedPageQuery::default(), &none())));
    let mut owners: Vec<_> = list.items.iter().map(|r| r.id.owner.clone()).collect();
    owners.sort();
    assert_eq!(owners, ["ann", "bob"]);
    assert_eq!(
        code(&rig.run(forks.create(
            &app(),
            &HostedForkSpec {
                name: Some("../x".to_owned()),
                ..HostedForkSpec::default()
            },
            &none()
        ))),
        "InvalidArgument"
    );
}

// ---------------------------------------------------------------------------------------------
// pull requests: list and get
// ---------------------------------------------------------------------------------------------

fn numbers(rig: &Rig, q: &HostedPrQuery) -> Vec<u64> {
    val(rig.run(rig.provider.pull_requests().list(&app(), q, &none())))
        .items
        .iter()
        .map(|p| p.number)
        .collect()
}

#[test]
fn lists_open_pull_requests_newest_first_with_mapped_sides() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1).title("one"));
    rig.world.add_pull(&repo, PullSpec::number(2).title("two"));
    rig.world
        .add_pull(&repo, PullSpec::number(3).title("closed").closed());
    rig.world.add_pull(
        &repo,
        PullSpec::number(4)
            .title("merged")
            .merged("2024-04-01T00:00:00Z"),
    );
    let open = val(rig.run(rig.provider.pull_requests().list(
        &app(),
        &HostedPrQuery::default(),
        &none(),
    )));
    let nums: Vec<_> = open.items.iter().map(|p| p.number).collect();
    assert_eq!(nums, [2, 1]);
    let p = &open.items[0];
    assert_eq!(p.state, HostedPrState::Open);
    assert_eq!(p.checkout_ref.as_deref(), Some("refs/pull/2/head"));
    assert_eq!(p.base.ref_name, "main");
    assert_eq!(
        p.head.clone_url.as_deref(),
        Some("https://git.example.test/acme/app.git")
    );
    assert_eq!(p.head.repo, Some(app()));
    assert_eq!(p.created_at, 1_709_287_200);
}

#[test]
fn state_filters_closed_excludes_merged_merged_includes_only_merged_all_lists_everything() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    rig.world.add_pull(&repo, PullSpec::number(3).closed());
    rig.world
        .add_pull(&repo, PullSpec::number(4).merged("2024-04-01T00:00:00Z"));
    let nums = |state| {
        let mut n = numbers(&rig, &pr_query(Some(state)));
        n.sort_unstable();
        n
    };
    assert_eq!(nums(HostedPrStateFilter::Closed), [3]);
    assert_eq!(nums(HostedPrStateFilter::Merged), [4]);
    assert_eq!(nums(HostedPrStateFilter::All), [1, 3, 4]);
    let merged = val(rig.run(rig.provider.pull_requests().list(
        &app(),
        &pr_query(Some(HostedPrStateFilter::Merged)),
        &none(),
    )));
    assert_eq!(merged.items[0].merged_at, Some(1_711_929_600));
}

#[test]
fn filters_by_author_assignee_reviewer_head_base_and_text() {
    let (rig, repo) = seeded();
    rig.world.add_pull(
        &repo,
        PullSpec::number(1)
            .user("ann")
            .title("Fix parser")
            .assignees(&["bob"])
            .reviewers(&["bob"])
            .head("fix-parser"),
    );
    rig.world.add_pull(
        &repo,
        PullSpec::number(2)
            .user("bob")
            .title("Docs")
            .body("typo in README")
            .head("docs"),
    );
    let q = |f: fn(&mut HostedPrQuery)| {
        let mut q = HostedPrQuery::default();
        f(&mut q);
        numbers(&rig, &q)
    };
    assert_eq!(q(|q| q.author = Some("BOB".into())), [2]);
    assert_eq!(q(|q| q.assignee = Some("bob".into())), [1]);
    assert_eq!(q(|q| q.reviewer = Some("bob".into())), [1]);
    assert_eq!(q(|q| q.head = Some("docs".into())), [2]);
    assert_eq!(q(|q| q.head = Some("acme:docs".into())), [2]);
    assert_eq!(q(|q| q.head = Some("zed:docs".into())), [] as [u64; 0]);
    assert_eq!(q(|q| q.base = Some("main".into())), [2, 1]);
    assert_eq!(q(|q| q.base = Some("develop".into())), [] as [u64; 0]);
    assert_eq!(q(|q| q.search = Some("README".into())), [2]);
    assert_eq!(q(|q| q.search = Some("parser".into())), [1]);
}

#[test]
fn rejects_filter_values_that_are_not_safe_names() {
    let (rig, _) = seeded();
    let cases: [fn(&mut HostedPrQuery); 6] = [
        |q| q.author = Some("a b".into()),
        |q| q.assignee = Some("x&y=1".into()),
        |q| q.reviewer = Some("../x".into()),
        |q| q.head = Some("bad branch".into()),
        |q| q.head = Some("o/x:branch".into()),
        |q| q.base = Some("a..b".into()),
    ];
    for f in cases {
        let mut q = HostedPrQuery::default();
        f(&mut q);
        assert_eq!(
            code(&rig.run(rig.provider.pull_requests().list(&app(), &q, &none()))),
            "InvalidArgument",
            "{q:?}"
        );
    }
    assert!(rig.requests().is_empty());
}

#[test]
fn paginates_through_every_pull_request_without_overlap() {
    let (rig, repo) = seeded();
    for i in 1..=7 {
        rig.world.add_pull(&repo, PullSpec::number(i));
    }
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let q = HostedPrQuery {
            page: page(cursor.as_deref(), Some(3)),
            state: Some(HostedPrStateFilter::All),
            ..HostedPrQuery::default()
        };
        let p = val(rig.run(rig.provider.pull_requests().list(&app(), &q, &none())));
        all.extend(p.items.iter().map(|p| p.number));
        match p.next_cursor {
            None => break,
            Some(c) => cursor = Some(c),
        }
    }
    all.sort_unstable();
    assert_eq!(all, [1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn falls_back_to_x_total_count_when_the_server_sends_no_link_header() {
    let (rig, repo) = seeded();
    for i in 1..=4 {
        rig.world.add_pull(&repo, PullSpec::number(i));
    }
    let world = Arc::clone(&rig.world);
    rig.http.route(
        HttpMatcher::regex(r"/pulls\?"),
        HttpRouteAnswer::from_fn(move |req| {
            let mut r = world.handle(req);
            r.headers.retain(|(k, _)| k != "link");
            outcome(r)
        }),
    );
    let q = |cursor: Option<&str>| HostedPrQuery {
        page: page(cursor, Some(2)),
        ..HostedPrQuery::default()
    };
    let first = val(rig.run(rig.provider.pull_requests().list(&app(), &q(None), &none())));
    assert_eq!(first.next_cursor.as_deref(), Some("2"));
    let last = val(rig.run(
        rig.provider
            .pull_requests()
            .list(&app(), &q(Some("2")), &none()),
    ));
    assert_eq!(last.next_cursor, None);
}

#[test]
fn maps_wip_titles_to_drafts_and_strips_the_prefix() {
    let (rig, repo) = seeded();
    rig.world
        .add_pull(&repo, PullSpec::number(1).title("WIP: half done"));
    rig.world
        .add_pull(&repo, PullSpec::number(2).title("[wip] other"));
    rig.world
        .add_pull(&repo, PullSpec::number(3).title("WIPING the floor"));
    let items = val(rig.run(rig.provider.pull_requests().list(
        &app(),
        &pr_query(Some(HostedPrStateFilter::All)),
        &none(),
    )))
    .items;
    let by = |n: u64| items.iter().find(|p| p.number == n).unwrap();
    assert!(by(1).draft);
    assert_eq!(by(1).title, "half done");
    assert!(by(2).draft);
    assert_eq!(by(2).title, "other");
    assert!(!by(3).draft);
    assert_eq!(by(3).title, "WIPING the floor");
}

#[test]
fn get_derives_review_state_from_the_latest_decisive_review_of_each_reviewer() {
    let (rig, repo) = seeded();
    rig.world.add_pull(
        &repo,
        PullSpec::number(1).reviews(vec![
            FakeReview::new(1, "REQUEST_CHANGES", "bob"),
            FakeReview::new(2, "APPROVED", "bob"),
        ]),
    );
    rig.world.add_pull(
        &repo,
        PullSpec::number(2).reviews(vec![
            FakeReview::new(1, "APPROVED", "bob"),
            FakeReview::new(2, "REQUEST_CHANGES", "ann"),
        ]),
    );
    rig.world
        .add_pull(&repo, PullSpec::number(3).reviewers(&["bob"]));
    rig.world.add_pull(&repo, PullSpec::number(4));
    let state = |n| val(rig.run(rig.provider.pull_requests().get(&app(), n, &none()))).review_state;
    assert_eq!(state(1), HostedReviewState::Approved);
    assert_eq!(state(2), HostedReviewState::ChangesRequested);
    assert_eq!(state(3), HostedReviewState::ReviewRequired);
    assert_eq!(state(4), HostedReviewState::None);
}

#[test]
fn get_keeps_the_pull_request_when_the_review_list_fails_and_reports_cancellation() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    rig.world.fail(FailPath::new(
        |m, p| m == "GET" && p.ends_with("/reviews"),
        500,
        5,
    ));
    let pr = val(rig.run(rig.provider.pull_requests().get(&app(), 1, &none())));
    assert_eq!(pr.review_state, HostedReviewState::None);
    assert_eq!(rig.logger.find("gitea.reviewsUnavailable").len(), 1);
}

#[test]
fn get_reports_a_cancellation_that_hits_the_review_request_instead_of_hiding_it() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    let token = CancellationToken::new();
    let t = token.clone();
    rig.http.route(
        HttpMatcher::regex("/reviews"),
        HttpRouteAnswer::from_fn(move |_| {
            t.cancel();
            HttpOutcome::Error(ErrorCode::Cancelled.into())
        }),
    );
    let opts = CallOptions::with_cancel(token);
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().get(&app(), 1, &opts))),
        "Cancelled"
    );
}

#[test]
fn get_of_a_closed_pull_request_makes_a_single_request_mergeable_is_null_then() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1).closed());
    let pr = val(rig.run(rig.provider.pull_requests().get(&app(), 1, &none())));
    assert_eq!(pr.mergeable, None);
    assert_eq!(rig.requests().len(), 1);
}

#[test]
fn get_of_an_open_pull_request_exposes_mergeable_a_missing_number_is_not_found() {
    let (rig, repo) = seeded();
    rig.world
        .add_pull(&repo, PullSpec::number(1).mergeable(false));
    assert_eq!(
        val(rig.run(rig.provider.pull_requests().get(&app(), 1, &none()))).mergeable,
        Some(false)
    );
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().get(&app(), 99, &none()))),
        "NotFound"
    );
}

#[test]
fn a_pull_request_whose_fork_was_deleted_has_a_null_head_repository_and_clone_url() {
    let (rig, repo) = seeded();
    rig.world
        .add_pull(&repo, PullSpec::number(1).head_repo("gone/app"));
    let pr = val(rig.run(rig.provider.pull_requests().get(&app(), 1, &none())));
    assert_eq!(pr.head.repo, None);
    assert_eq!(pr.head.clone_url, None);
    assert_eq!(pr.checkout_ref.as_deref(), Some("refs/pull/1/head"));
    assert!(!rig.requests().is_empty());
}

#[test]
fn rejects_non_positive_and_fractional_numbers_before_any_request() {
    let (rig, _) = seeded();
    // TS also refuses -1, 1.5 and NaN, which `u64` cannot hold.
    for n in [0, (1u64 << 53)] {
        assert_eq!(
            code(&rig.run(rig.provider.pull_requests().get(&app(), n, &none()))),
            "InvalidArgument"
        );
        assert_eq!(
            code(&rig.run(rig.provider.issues().get(&app(), n, &none()))),
            "InvalidArgument"
        );
    }
    assert!(rig.requests().is_empty());
}

#[test]
fn diff_returns_the_unified_diff_text_exactly_crlf_unicode_no_trailing_newline() {
    let (rig, repo) = seeded();
    let diff = "diff --git a/é.txt b/é.txt\r\n--- a/é.txt\r\n+++ b/é.txt\r\n@@ -1 +1 @@\r\n-ü\r\n+日本語\r\n\\ No newline at end of file";
    rig.world.add_pull(&repo, PullSpec::number(1).diff(diff));
    assert_eq!(
        val(rig.run(rig.provider.pull_requests().diff(&app(), 1, &none()))),
        diff
    );
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().diff(&app(), 2, &none()))),
        "NotFound"
    );
}

#[test]
fn diff_handles_a_multi_megabyte_diff() {
    let (rig, repo) = seeded();
    let line = format!("+{}\n", "x".repeat(99));
    let diff = format!("diff --git a/f b/f\n{}", line.repeat(50_000));
    rig.world.add_pull(&repo, PullSpec::number(1).diff(&diff));
    let out = val(rig.run(rig.provider.pull_requests().diff(&app(), 1, &none())));
    assert_eq!(out.len(), diff.len());
}

// ---------------------------------------------------------------------------------------------
// pull requests: create
// ---------------------------------------------------------------------------------------------

fn posts(rig: &Rig) -> Vec<gitaverse_ports::HttpRequest> {
    rig.requests()
        .into_iter()
        .filter(|r| r.method == HttpMethod::Post)
        .collect()
}

#[test]
fn creates_a_pull_request_with_labels_resolved_to_ids_and_assignees() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    rig.world.add_label(&repo, "bug");
    rig.world.add_label(&repo, "Docs");
    let spec = gitaverse_ports::HostedPrSpec {
        labels: vec!["BUG".into(), "Docs".into(), "bug".into()],
        assignees: vec!["bob".into()],
        ..pr_spec()
    };
    let pr = val(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    assert_eq!(pr.title, "Add things");
    let mut labels = pr.labels.clone();
    labels.sort();
    assert_eq!(labels, ["Docs", "bug"]);
    assert_eq!(logins(&pr.assignees), ["bob"]);
    assert_eq!(pr.author.login, "ann");
    let post = rig
        .requests()
        .into_iter()
        .find(|r| r.method == HttpMethod::Post && r.url.ends_with("/pulls"))
        .unwrap();
    let body = body_of(&post);
    assert_eq!(body["head"], json!("topic"));
    assert_eq!(body["base"], json!("main"));
    assert_eq!(body["labels"], json!([1, 2]));
}

#[test]
fn an_unknown_label_is_invalid_argument_and_nothing_is_created() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    let spec = gitaverse_ports::HostedPrSpec {
        labels: vec!["nope".into()],
        ..pr_spec()
    };
    let e = fail(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(
        e.details().get("labels"),
        Some(&DetailValue::from(vec!["nope"]))
    );
    assert!(rig.world.repo(&repo).pulls.is_empty());
}

#[test]
fn creates_a_draft_with_the_wip_prefix_and_reads_it_back_as_a_draft_with_the_clean_title() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    let spec = gitaverse_ports::HostedPrSpec {
        draft: true,
        ..pr_spec()
    };
    let pr = val(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    assert!(pr.draft);
    assert_eq!(pr.title, "Add things");
    assert_eq!(rig.world.repo(&repo).pulls[0].title, "WIP: Add things");
    assert_eq!(body_of(&posts(&rig)[0])["title"], json!("WIP: Add things"));
}

#[test]
fn does_not_double_the_wip_prefix() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    let spec = gitaverse_ports::HostedPrSpec {
        title: "wip: x".into(),
        draft: true,
        ..pr_spec()
    };
    val(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    assert_eq!(rig.world.repo(&repo).pulls[0].title, "wip: x");
}

#[test]
fn a_duplicate_pull_request_is_precondition_failed_already_exists() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    val(rig.run(
        rig.provider
            .pull_requests()
            .create(&app(), &pr_spec(), &none()),
    ));
    let r = rig.run(
        rig.provider
            .pull_requests()
            .create(&app(), &pr_spec(), &none()),
    );
    assert_eq!(code(&r), "PreconditionFailed");
    assert_eq!(reason(&r).as_deref(), Some("alreadyExists"));
}

#[test]
fn a_missing_head_branch_is_not_found_same_head_and_base_is_invalid_argument() {
    let (rig, repo) = seeded();
    assert_eq!(
        code(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .create(&app(), &pr_spec(), &none())
            )
        ),
        "NotFound"
    );
    rig.world.add_branch(&repo, "main2");
    let spec = gitaverse_ports::HostedPrSpec {
        head: HostedPrHead {
            branch: "main".into(),
            repo: None,
        },
        ..pr_spec()
    };
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().create(&app(), &spec, &none()))),
        "InvalidArgument"
    );
}

#[test]
fn validates_the_input_before_any_request() {
    let (rig, _) = seeded();
    let bad = [
        gitaverse_ports::HostedPrSpec {
            title: "  ".into(),
            ..pr_spec()
        },
        gitaverse_ports::HostedPrSpec {
            head: HostedPrHead {
                branch: "a b".into(),
                repo: None,
            },
            ..pr_spec()
        },
        gitaverse_ports::HostedPrSpec {
            base: "../x".into(),
            ..pr_spec()
        },
        gitaverse_ports::HostedPrSpec {
            reviewers: vec!["x y".into()],
            ..pr_spec()
        },
        gitaverse_ports::HostedPrSpec {
            assignees: vec!["a&b".into()],
            ..pr_spec()
        },
        gitaverse_ports::HostedPrSpec {
            head: HostedPrHead {
                branch: "x".into(),
                repo: Some(repo_id("..", "a")),
            },
            ..pr_spec()
        },
    ];
    for spec in &bad {
        assert_eq!(
            code(&rig.run(rig.provider.pull_requests().create(&app(), spec, &none()))),
            "InvalidArgument"
        );
    }
    assert!(rig.requests().is_empty());
}

#[test]
fn a_head_in_a_fork_is_sent_as_owner_branch_the_same_repository_sends_the_bare_branch() {
    let (rig, repo) = seeded();
    let fork = rig.world.add_repo(
        "bob",
        "app",
        RepoOptions {
            parent: Some("acme/app".to_owned()),
            ..RepoOptions::default()
        },
    );
    rig.world.add_branch(&fork, "topic");
    let spec = gitaverse_ports::HostedPrSpec {
        head: HostedPrHead {
            branch: "topic".into(),
            repo: Some(repo_id("bob", "app")),
        },
        ..pr_spec()
    };
    let pr = val(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    assert_eq!(pr.head.repo, Some(repo_id("bob", "app")));
    assert_eq!(
        pr.head.clone_url.as_deref(),
        Some("https://git.example.test/bob/app.git")
    );
    assert_eq!(body_of(&posts(&rig)[0])["head"], json!("bob:topic"));
    rig.world.add_branch(&repo, "same");
    let spec = gitaverse_ports::HostedPrSpec {
        head: HostedPrHead {
            branch: "same".into(),
            repo: Some(repo_id("ACME", "APP")),
        },
        ..pr_spec()
    };
    val(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    let last = posts(&rig).last().cloned().unwrap();
    assert_eq!(body_of(&last)["head"], json!("same"));
}

#[test]
fn requests_reviewers_after_creation_and_returns_the_refreshed_pull_request() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    let spec = gitaverse_ports::HostedPrSpec {
        reviewers: vec!["bob".into()],
        ..pr_spec()
    };
    let pr = val(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    assert_eq!(logins(&pr.reviewers), ["bob"]);
    assert_eq!(pr.review_state, HostedReviewState::ReviewRequired);
    assert_eq!(rig.world.repo(&repo).pulls[0].state, "open");
}

#[test]
fn closes_the_new_pull_request_again_when_the_reviewer_request_fails_rollback() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    let ghost = gitaverse_ports::HostedPrSpec {
        reviewers: vec!["ghost".into()],
        ..pr_spec()
    };
    let r = rig.run(rig.provider.pull_requests().create(&app(), &ghost, &none()));
    assert_eq!(code(&r), "NotFound");
    let pulls = rig.world.repo(&repo).pulls;
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].state, "closed");
    // The slot is free again: a corrected retry succeeds.
    let bob = gitaverse_ports::HostedPrSpec {
        reviewers: vec!["bob".into()],
        ..pr_spec()
    };
    let retry = val(rig.run(rig.provider.pull_requests().create(&app(), &bob, &none())));
    assert_ne!(retry.number, pulls[0].number);
}

#[test]
fn logs_when_the_rollback_itself_fails_and_still_returns_the_original_error() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    rig.world.fail(FailPath::new(
        |m, p| {
            m == "PATCH"
                && p.rsplit_once("/pulls/")
                    .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        },
        500,
        9,
    ));
    let spec = gitaverse_ports::HostedPrSpec {
        reviewers: vec!["ghost".into()],
        ..pr_spec()
    };
    let r = rig.run(rig.provider.pull_requests().create(&app(), &spec, &none()));
    assert_eq!(code(&r), "NotFound");
    assert_eq!(rig.logger.find("gitea.rollbackFailed").len(), 1);
}

#[test]
fn rolls_back_even_when_the_caller_cancels_during_the_reviewer_request() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    let token = CancellationToken::new();
    let t = token.clone();
    rig.http.route(
        HttpMatcher::regex("requested_reviewers$"),
        HttpRouteAnswer::from_fn(move |_| {
            t.cancel();
            HttpOutcome::Error(ErrorCode::Cancelled.into())
        }),
    );
    let spec = gitaverse_ports::HostedPrSpec {
        reviewers: vec!["bob".into()],
        ..pr_spec()
    };
    let r = rig.run(rig.provider.pull_requests().create(
        &app(),
        &spec,
        &CallOptions::with_cancel(token),
    ));
    assert_eq!(code(&r), "Cancelled");
    assert_eq!(rig.world.repo(&repo).pulls[0].state, "closed");
}

#[test]
fn keeps_title_and_body_bytes_intact_unicode_crlf_emoji() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    let title = "Ünïcode 日本語 🚀";
    let body = "line1\r\nline2\r\n\r\n```\r\ncode\r\n```";
    let spec = gitaverse_ports::HostedPrSpec {
        title: title.into(),
        body: body.into(),
        ..pr_spec()
    };
    let pr = val(rig.run(rig.provider.pull_requests().create(&app(), &spec, &none())));
    assert_eq!(pr.title, title);
    assert_eq!(pr.body, body);
}

#[test]
fn create_requires_credentials() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "topic");
    assert_eq!(
        code(
            &rig.run(
                rig.connect(None, None)
                    .pull_requests()
                    .create(&app(), &pr_spec(), &none())
            )
        ),
        "AuthFailed"
    );
}

// ---------------------------------------------------------------------------------------------
// pull requests: merge
// ---------------------------------------------------------------------------------------------

fn merge_spec(method: HostedMergeMethod) -> HostedMergeSpec {
    HostedMergeSpec::new(method)
}

fn guarded(method: HostedMergeMethod, sha: &str) -> HostedMergeSpec {
    HostedMergeSpec {
        expected_head_sha: Some(sha.to_owned()),
        ..HostedMergeSpec::new(method)
    }
}

fn merge_post(rig: &Rig) -> Option<gitaverse_ports::HttpRequest> {
    rig.requests()
        .into_iter()
        .find(|r| r.url.ends_with("/merge"))
}

#[test]
fn merges_with_every_method_and_returns_the_merge_commit() {
    for (method, name) in [
        (HostedMergeMethod::Merge, "merge"),
        (HostedMergeMethod::Squash, "squash"),
        (HostedMergeMethod::Rebase, "rebase"),
    ] {
        let (rig, repo) = seeded();
        rig.world.add_pull(&repo, PullSpec::number(1));
        let m = val(rig.run(rig.provider.pull_requests().merge(
            &app(),
            1,
            &merge_spec(method),
            &none(),
        )));
        assert!(m.merged);
        let sha = rig.world.repo(&repo).pulls[0].merge_commit_sha.clone();
        assert_eq!(m.sha, sha);
        let sha = m.sha.unwrap();
        assert!(sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(body_of(&merge_post(&rig).unwrap()), json!({ "Do": name }));
    }
}

#[test]
fn passes_title_message_and_delete_branch_through() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    let spec = HostedMergeSpec {
        title: Some("T".into()),
        message: Some("M\r\nN".into()),
        delete_branch: Some(true),
        ..HostedMergeSpec::new(HostedMergeMethod::Squash)
    };
    val(rig.run(
        rig.provider
            .pull_requests()
            .merge(&app(), 1, &spec, &none()),
    ));
    assert_eq!(
        body_of(&merge_post(&rig).unwrap()),
        json!({
            "Do": "squash",
            "MergeTitleField": "T",
            "MergeMessageField": "M\r\nN",
            "delete_branch_after_merge": true,
        })
    );
    assert!(!rig.world.repo(&repo).has_branch("feature-1"));
}

/// Only `delete_branch: Some(true)` sends the flag (TS `spec.deleteBranch === true`).
#[test]
fn an_unset_or_false_delete_branch_sends_no_flag_and_keeps_the_branch() {
    for delete_branch in [None, Some(false)] {
        let (rig, repo) = seeded();
        rig.world.add_pull(&repo, PullSpec::number(1));
        let spec = HostedMergeSpec {
            delete_branch,
            ..HostedMergeSpec::new(HostedMergeMethod::Merge)
        };
        val(rig.run(
            rig.provider
                .pull_requests()
                .merge(&app(), 1, &spec, &none()),
        ));
        assert_eq!(
            body_of(&merge_post(&rig).unwrap()),
            json!({ "Do": "merge" }),
            "{delete_branch:?}"
        );
        assert!(rig.world.repo(&repo).has_branch("feature-1"));
    }
}

#[test]
fn a_moved_head_is_precondition_failed_head_changed_and_nothing_is_merged() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    let r = rig.run(rig.provider.pull_requests().merge(
        &app(),
        1,
        &guarded(HostedMergeMethod::Merge, &"f".repeat(40)),
        &none(),
    ));
    assert_eq!(code(&r), "PreconditionFailed");
    assert_eq!(reason(&r).as_deref(), Some("headChanged"));
    assert!(!rig.world.repo(&repo).pulls[0].merged);
    assert!(merge_post(&rig).is_none());
}

#[test]
fn accepts_an_abbreviated_expected_head_and_sends_the_full_head_commit_id_to_the_server() {
    let (rig, repo) = seeded();
    let p = rig.world.add_pull(&repo, PullSpec::number(1));
    let short = p.head.sha[..12].to_uppercase();
    val(rig.run(rig.provider.pull_requests().merge(
        &app(),
        1,
        &guarded(HostedMergeMethod::Merge, &short),
        &none(),
    )));
    assert_eq!(
        body_of(&merge_post(&rig).unwrap())["head_commit_id"],
        json!(p.head.sha)
    );
}

#[test]
fn a_server_side_head_mismatch_409_is_head_changed_other_409_is_conflict() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    let merge_path = |m: &str, p: &str| m == "POST" && p.ends_with("/merge");
    rig.world
        .fail(FailPath::new(merge_path, 409, 1).message("Head branch is out of date"));
    let spec = merge_spec(HostedMergeMethod::Merge);
    assert_eq!(
        reason(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .merge(&app(), 1, &spec, &none())
            )
        )
        .as_deref(),
        Some("headChanged")
    );
    rig.world
        .fail(FailPath::new(merge_path, 409, 1).message("Merge Conflict"));
    assert_eq!(
        reason(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .merge(&app(), 1, &spec, &none())
            )
        )
        .as_deref(),
        Some("conflict")
    );
}

#[test]
fn an_invalid_expected_sha_is_invalid_argument() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().merge(
            &app(),
            1,
            &guarded(HostedMergeMethod::Merge, "xyz"),
            &none()
        ))),
        "InvalidArgument"
    );
}

#[test]
fn refuses_a_draft_wip_and_a_conflicting_pull_request_with_a_reason() {
    let (rig, repo) = seeded();
    rig.world
        .add_pull(&repo, PullSpec::number(1).title("WIP: x"));
    rig.world
        .add_pull(&repo, PullSpec::number(2).mergeable(false));
    let spec = merge_spec(HostedMergeMethod::Merge);
    assert_eq!(
        reason(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .merge(&app(), 1, &spec, &none())
            )
        )
        .as_deref(),
        Some("draft")
    );
    assert_eq!(
        reason(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .merge(&app(), 2, &spec, &none())
            )
        )
        .as_deref(),
        Some("notMergeable")
    );
}

#[test]
fn a_closed_or_already_merged_pull_request_is_refused_before_the_merge_request() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1).closed());
    rig.world
        .add_pull(&repo, PullSpec::number(2).merged("2024-01-01T00:00:00Z"));
    let pulls = rig.world.repo(&repo).pulls;
    let spec = guarded(HostedMergeMethod::Merge, &pulls[0].head.sha);
    assert_eq!(
        reason(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .merge(&app(), 1, &spec, &none())
            )
        )
        .as_deref(),
        Some("closed")
    );
    let spec2 = guarded(HostedMergeMethod::Merge, &pulls[1].head.sha);
    assert_eq!(
        reason(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .merge(&app(), 2, &spec2, &none())
            )
        )
        .as_deref(),
        Some("alreadyMerged")
    );
}

#[test]
fn merging_a_missing_pull_request_is_not_found_anonymous_is_auth_failed() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    let spec = merge_spec(HostedMergeMethod::Merge);
    assert_eq!(
        code(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .merge(&app(), 9, &spec, &none())
            )
        ),
        "NotFound"
    );
    assert_eq!(
        code(
            &rig.run(
                rig.connect(None, None)
                    .pull_requests()
                    .merge(&app(), 1, &spec, &none())
            )
        ),
        "AuthFailed"
    );
}

#[test]
fn still_reports_the_merge_when_the_read_back_of_the_merge_commit_fails() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    rig.world.fail(FailPath::new(
        |m, p| m == "GET" && p.ends_with("/pulls/1"),
        404,
        1,
    ));
    let m = val(rig.run(rig.provider.pull_requests().merge(
        &app(),
        1,
        &merge_spec(HostedMergeMethod::Merge),
        &none(),
    )));
    assert!(m.merged);
    assert_eq!(m.sha, None);
}

// ---------------------------------------------------------------------------------------------
// pull requests: review
// ---------------------------------------------------------------------------------------------

fn comment(path: &str, line: u32, side: HostedDiffSide, body: &str) -> HostedReviewComment {
    HostedReviewComment {
        path: path.to_owned(),
        line,
        side,
        body: body.to_owned(),
        suggestion: None,
    }
}

fn review_spec(event: HostedReviewEvent, body: &str) -> HostedReviewSpec {
    HostedReviewSpec {
        event,
        body: body.to_owned(),
        comments: Vec::new(),
    }
}

#[test]
fn maps_events_and_line_comments_left_old_position_right_new_position() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1).user("bob"));
    let provider = rig.connect(Some(GOOD_TOKEN), None);
    let spec = HostedReviewSpec {
        event: HostedReviewEvent::RequestChanges,
        body: "Please fix".into(),
        comments: vec![
            comment("a.txt", 3, HostedDiffSide::Right, "nit"),
            HostedReviewComment {
                suggestion: Some("x = 1".into()),
                ..comment("b.txt", 7, HostedDiffSide::Left, "why")
            },
        ],
    };
    let r = val(rig.run(provider.pull_requests().review(&app(), 1, &spec, &none())));
    assert_eq!(r.state, HostedReviewEvent::RequestChanges);
    assert!(r.web_url.unwrap().contains("/pulls/1#review-"));
    let body = body_of(rig.requests().last().unwrap());
    assert_eq!(body["event"], json!("REQUEST_CHANGES"));
    assert_eq!(
        body["comments"][0],
        json!({ "path": "a.txt", "body": "nit", "new_position": 3 })
    );
    assert_eq!(
        body["comments"][1],
        json!({ "path": "b.txt", "body": "why\n\n```suggestion\nx = 1\n```", "old_position": 7 })
    );
}

#[test]
fn approves_approving_your_own_pull_request_is_invalid_argument() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1).user("bob"));
    rig.world.add_pull(&repo, PullSpec::number(2).user("ann"));
    let spec = review_spec(HostedReviewEvent::Approve, "");
    assert_eq!(
        val(rig.run(
            rig.provider
                .pull_requests()
                .review(&app(), 1, &spec, &none())
        ))
        .state,
        HostedReviewEvent::Approve
    );
    assert_eq!(
        code(
            &rig.run(
                rig.provider
                    .pull_requests()
                    .review(&app(), 2, &spec, &none())
            )
        ),
        "InvalidArgument"
    );
}

#[test]
fn an_empty_comment_review_is_refused_locally_bad_comment_positions_too() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().review(
            &app(),
            1,
            &review_spec(HostedReviewEvent::Comment, " "),
            &none()
        ))),
        "InvalidArgument"
    );
    // TS also refuses line 1.5, which `u32` cannot hold.
    for c in [
        comment("", 1, HostedDiffSide::Right, "x"),
        comment("a", 0, HostedDiffSide::Right, "x"),
        comment("a\0b", 1, HostedDiffSide::Left, "x"),
    ] {
        let spec = HostedReviewSpec {
            comments: vec![c],
            ..review_spec(HostedReviewEvent::Comment, "b")
        };
        assert_eq!(
            code(
                &rig.run(
                    rig.provider
                        .pull_requests()
                        .review(&app(), 1, &spec, &none())
                )
            ),
            "InvalidArgument"
        );
    }
    assert!(rig.requests().is_empty());
}

#[test]
fn review_of_a_missing_pull_request_is_not_found() {
    let (rig, _) = seeded();
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().review(
            &app(),
            5,
            &review_spec(HostedReviewEvent::Comment, "x"),
            &none()
        ))),
        "NotFound"
    );
}

// ---------------------------------------------------------------------------------------------
// issues
// ---------------------------------------------------------------------------------------------

fn issue_numbers(rig: &Rig, q: &HostedIssueQuery) -> Vec<u64> {
    val(rig.run(rig.provider.issues().list(&app(), q, &none())))
        .items
        .iter()
        .map(|i| i.number)
        .collect()
}

#[test]
fn lists_open_issues_only_no_pull_requests_with_filters() {
    let (rig, repo) = seeded();
    let bug = rig.world.add_label(&repo, "bug");
    rig.world.add_issue(
        &repo,
        IssueSpec::number(1)
            .title("Crash on start")
            .labels(&[bug])
            .user("bob")
            .assignees(&["ann"]),
    );
    rig.world
        .add_issue(&repo, IssueSpec::number(2).title("Typo").closed());
    rig.world.add_pull(&repo, PullSpec::number(3));
    let q = |f: fn(&mut HostedIssueQuery)| {
        let mut q = HostedIssueQuery::default();
        f(&mut q);
        issue_numbers(&rig, &q)
    };
    assert_eq!(q(|_| {}), [1]);
    assert_eq!(q(|q| q.state = Some(HostedIssueStateFilter::All)), [2, 1]);
    assert_eq!(q(|q| q.state = Some(HostedIssueStateFilter::Closed)), [2]);
    assert_eq!(q(|q| q.labels = vec!["bug".into()]), [1]);
    assert_eq!(q(|q| q.labels = vec!["other".into()]), [] as [u64; 0]);
    assert_eq!(q(|q| q.author = Some("bob".into())), [1]);
    assert_eq!(q(|q| q.assignee = Some("ann".into())), [1]);
    assert_eq!(q(|q| q.search = Some("crash".into())), [1]);
}

#[test]
fn filters_pull_requests_out_even_when_an_old_server_ignores_type_issues() {
    let (rig, repo) = seeded();
    rig.world.add_issue(&repo, IssueSpec::number(1));
    rig.world.add_pull(&repo, PullSpec::number(2));
    let world = Arc::clone(&rig.world);
    rig.http.route(
        HttpMatcher::regex(r"/issues\?"),
        HttpRouteAnswer::from_fn(move |req| {
            let mut u = url::Url::parse(&req.url).unwrap();
            let pairs: Vec<(String, String)> = u
                .query_pairs()
                .into_owned()
                .filter(|(k, _)| k != "type")
                .collect();
            u.query_pairs_mut().clear().extend_pairs(pairs);
            let mut stripped = req.clone();
            stripped.url = u.to_string();
            outcome(world.handle(&stripped))
        }),
    );
    assert_eq!(issue_numbers(&rig, &HostedIssueQuery::default()), [1]);
}

#[test]
fn rejects_label_filters_containing_commas_and_unsafe_logins() {
    let (rig, _) = seeded();
    let cases: [fn(&mut HostedIssueQuery); 3] = [
        |q| q.labels = vec!["a,b".into()],
        |q| q.author = Some("x y".into()),
        |q| q.assignee = Some("?".into()),
    ];
    for f in cases {
        let mut q = HostedIssueQuery::default();
        f(&mut q);
        assert_eq!(
            code(&rig.run(rig.provider.issues().list(&app(), &q, &none()))),
            "InvalidArgument"
        );
    }
}

#[test]
fn get_maps_key_labels_and_assignees_a_pull_request_number_is_not_found() {
    let (rig, repo) = seeded();
    let l = rig.world.add_label(&repo, "bug");
    rig.world.add_issue(
        &repo,
        IssueSpec::number(5)
            .labels(&[l])
            .assignees(&["bob"])
            .body("a\r\nb"),
    );
    rig.world.add_pull(&repo, PullSpec::number(6));
    let i = val(rig.run(rig.provider.issues().get(&app(), 5, &none())));
    assert_eq!(i.number, 5);
    assert_eq!(i.key, "#5");
    assert_eq!(i.labels, ["bug"]);
    assert_eq!(i.body, "a\r\nb");
    assert_eq!(i.state, HostedIssueState::Open);
    assert_eq!(logins(&i.assignees), ["bob"]);
    assert_eq!(i.web_url, "https://git.example.test/acme/app/issues/5");
    let e = fail(rig.run(rig.provider.issues().get(&app(), 6, &none())));
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert_eq!(
        code(&rig.run(rig.provider.issues().get(&app(), 77, &none()))),
        "NotFound"
    );
}

#[test]
fn creates_an_issue_with_labels_and_assignees_blank_title_and_unknown_assignee_are_invalid_argument()
 {
    let (rig, repo) = seeded();
    rig.world.add_label(&repo, "bug");
    let spec = HostedIssueSpec {
        title: "New 🐞".into(),
        body: "x".into(),
        labels: vec!["bug".into()],
        assignees: vec!["bob".into()],
    };
    let i = val(rig.run(rig.provider.issues().create(&app(), &spec, &none())));
    assert_eq!(i.title, "New 🐞");
    assert_eq!(i.labels, ["bug"]);
    assert_eq!(i.author.login, "ann");
    for spec in [
        HostedIssueSpec {
            title: " ".into(),
            ..HostedIssueSpec::default()
        },
        HostedIssueSpec {
            title: "t".into(),
            assignees: vec!["ghost".into()],
            ..HostedIssueSpec::default()
        },
        HostedIssueSpec {
            title: "t".into(),
            labels: vec!["zzz".into()],
            ..HostedIssueSpec::default()
        },
    ] {
        assert_eq!(
            code(&rig.run(rig.provider.issues().create(&app(), &spec, &none()))),
            "InvalidArgument"
        );
    }
}

#[test]
fn updates_fields_state_and_labels_an_empty_patch_only_reads() {
    let (rig, repo) = seeded();
    rig.world.add_label(&repo, "bug");
    rig.world.add_label(&repo, "ui");
    rig.world
        .add_issue(&repo, IssueSpec::number(1).title("Old").labels(&[1]));
    let patch = HostedIssuePatch {
        title: Some("New".into()),
        body: Some("b".into()),
        state: Some(HostedIssueState::Closed),
        labels: Some(vec!["ui".into()]),
        assignees: Some(vec!["bob".into()]),
    };
    let u = val(rig.run(rig.provider.issues().update(&app(), 1, &patch, &none())));
    assert_eq!(u.title, "New");
    assert_eq!(u.body, "b");
    assert_eq!(u.state, HostedIssueState::Closed);
    assert_eq!(u.labels, ["ui"]);
    assert_eq!(logins(&u.assignees), ["bob"]);
    let mark = rig.requests().len();
    val(rig.run(
        rig.provider
            .issues()
            .update(&app(), 1, &HostedIssuePatch::default(), &none()),
    ));
    let methods: Vec<_> = rig.requests()[mark..].iter().map(|r| r.method).collect();
    assert_eq!(methods, [HttpMethod::Get]);
}

#[test]
fn a_label_only_update_does_not_patch_the_issue_a_fields_only_update_does_not_read_labels() {
    let (rig, repo) = seeded();
    rig.world.add_label(&repo, "bug");
    rig.world.add_issue(&repo, IssueSpec::number(1));
    let labels_only = HostedIssuePatch {
        labels: Some(vec!["bug".into()]),
        ..HostedIssuePatch::default()
    };
    val(rig.run(
        rig.provider
            .issues()
            .update(&app(), 1, &labels_only, &none()),
    ));
    assert!(!rig.requests().iter().any(|r| r.method == HttpMethod::Patch));
    assert_eq!(rig.world.repo(&repo).issues[0].labels, [1]);
    let mark = rig.requests().len();
    let title_only = HostedIssuePatch {
        title: Some("x".into()),
        ..HostedIssuePatch::default()
    };
    val(rig.run(
        rig.provider
            .issues()
            .update(&app(), 1, &title_only, &none()),
    ));
    let sent: Vec<_> = rig.requests()[mark..]
        .iter()
        .map(|r| format!("{} {}", r.method.as_str(), path_of(r)))
        .collect();
    assert_eq!(sent, ["PATCH /api/v1/repos/acme/app/issues/1"]);
}

#[test]
fn an_unknown_label_in_an_update_changes_nothing() {
    let (rig, repo) = seeded();
    rig.world
        .add_issue(&repo, IssueSpec::number(1).title("Keep"));
    let patch = HostedIssuePatch {
        title: Some("Lost".into()),
        labels: Some(vec!["nope".into()]),
        ..HostedIssuePatch::default()
    };
    let r = rig.run(rig.provider.issues().update(&app(), 1, &patch, &none()));
    assert_eq!(code(&r), "InvalidArgument");
    assert_eq!(rig.world.repo(&repo).issues[0].title, "Keep");
}

#[test]
fn restores_title_body_state_and_assignees_when_the_label_write_fails_rollback() {
    let (rig, repo) = seeded();
    rig.world.add_label(&repo, "bug");
    rig.world.add_issue(
        &repo,
        IssueSpec::number(1)
            .title("Old")
            .body("old")
            .assignees(&["bob"]),
    );
    rig.world.fail(FailPath::new(
        |m, p| m == "PUT" && p.ends_with("/labels"),
        500,
        9,
    ));
    let patch = HostedIssuePatch {
        title: Some("New".into()),
        body: Some("new".into()),
        state: Some(HostedIssueState::Closed),
        assignees: Some(vec!["ann".into()]),
        labels: Some(vec!["bug".into()]),
    };
    let r = rig.run(rig.provider.issues().update(&app(), 1, &patch, &none()));
    assert_eq!(code(&r), "Io");
    let issue = &rig.world.repo(&repo).issues[0];
    assert_eq!(issue.title, "Old");
    assert_eq!(issue.body, "old");
    assert_eq!(issue.state, "open");
    assert_eq!(issue.assignees, ["bob"]);
    assert!(rig.logger.find("gitea.rollbackFailed").is_empty());
}

#[test]
fn updating_a_pull_request_number_as_an_issue_is_not_found() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(3));
    let patch = HostedIssuePatch {
        title: Some("x".into()),
        ..HostedIssuePatch::default()
    };
    assert_eq!(
        code(&rig.run(rig.provider.issues().update(&app(), 3, &patch, &none()))),
        "NotFound"
    );
}

#[test]
fn updating_a_missing_issue_is_not_found_and_blank_titles_are_refused_locally() {
    let (rig, repo) = seeded();
    rig.world.add_issue(&repo, IssueSpec::number(1));
    let title = |t: &str| HostedIssuePatch {
        title: Some(t.into()),
        ..HostedIssuePatch::default()
    };
    assert_eq!(
        code(
            &rig.run(
                rig.provider
                    .issues()
                    .update(&app(), 9, &title("x"), &none())
            )
        ),
        "NotFound"
    );
    assert_eq!(
        code(&rig.run(rig.provider.issues().update(&app(), 1, &title(""), &none()))),
        "InvalidArgument"
    );
    let bad = HostedIssuePatch {
        assignees: Some(vec!["a b".into()]),
        ..HostedIssuePatch::default()
    };
    assert_eq!(
        code(&rig.run(rig.provider.issues().update(&app(), 1, &bad, &none()))),
        "InvalidArgument"
    );
}

#[test]
fn organisation_labels_are_used_when_the_repository_does_not_have_the_label() {
    let (rig, repo) = seeded();
    rig.world.add_issue(&repo, IssueSpec::number(1));
    rig.http.route(
        HttpMatcher::regex("/orgs/acme/labels"),
        FakeHttpResponse::status(200).body(r#"[{"id":42,"name":"org-wide"}]"#),
    );
    rig.world.with_repo(&repo, |r| {
        r.labels.push(support::fake_gitea::FakeLabel {
            id: 42,
            name: "org-wide".into(),
        });
    });
    // The repository endpoint lacks it; the organisation endpoint has it.
    rig.http.route(
        HttpMatcher::regex("/repos/acme/app/labels"),
        FakeHttpResponse::status(200).body("[]"),
    );
    rig.http.route(
        HttpMatcher::method(
            HttpMethod::Put,
            gitaverse_testing::UrlPattern::regex("labels$"),
        ),
        FakeHttpResponse::status(200).body("[]"),
    );
    let patch = HostedIssuePatch {
        labels: Some(vec!["org-wide".into()]),
        ..HostedIssuePatch::default()
    };
    val(rig.run(rig.provider.issues().update(&app(), 1, &patch, &none())));
    let put = rig
        .requests()
        .into_iter()
        .find(|r| r.method == HttpMethod::Put)
        .unwrap();
    assert_eq!(body_of(&put), json!({ "labels": [42] }));
}

// ---------------------------------------------------------------------------------------------
// ciStatus
// ---------------------------------------------------------------------------------------------

#[test]
fn ci_status_maps_the_combined_state_and_every_check() {
    let (rig, repo) = seeded();
    let pr = rig.world.add_pull(&repo, PullSpec::number(1));
    rig.world.with_repo(&repo, |r| {
        r.statuses.insert(
            pr.head.sha.clone(),
            vec![
                FakeStatus {
                    target_url: Some("https://ci.example/1".into()),
                    description: Some("ok".into()),
                    ..FakeStatus::new("build", "success")
                },
                FakeStatus::new("lint", "warning"),
                FakeStatus::new("", "failure"),
            ],
        );
    });
    let ci = val(rig.run(rig.provider.ci_status(&app(), &pr.head.sha, &none())));
    assert_eq!(ci.state, HostedCiState::Failure);
    assert_eq!(ci.sha, pr.head.sha);
    assert_eq!(
        ci.url,
        Some(format!(
            "https://git.example.test/acme/app/commit/{}",
            pr.head.sha
        ))
    );
    let check = |name: &str, state, url: Option<&str>, description: Option<&str>| HostedCiCheck {
        name: name.to_owned(),
        state,
        url: url.map(str::to_owned),
        description: description.map(str::to_owned),
    };
    assert_eq!(
        ci.checks,
        [
            check(
                "build",
                HostedCiState::Success,
                Some("https://ci.example/1"),
                Some("ok")
            ),
            check("lint", HostedCiState::Pending, None, None),
            check("default", HostedCiState::Failure, None, None),
        ]
    );
}

#[test]
fn ci_status_no_statuses_is_none_a_branch_name_works_including_slashes() {
    let (rig, repo) = seeded();
    rig.world.add_branch(&repo, "feature/x y");
    assert_eq!(
        val(rig.run(rig.provider.ci_status(&app(), "main", &none()))).state,
        HostedCiState::None
    );
    assert_eq!(
        code(&rig.run(rig.provider.ci_status(&app(), "feature/x y", &none()))),
        "InvalidArgument"
    );
    rig.world.add_branch(&repo, "release/1.0");
    assert!(
        val(rig.run(rig.provider.ci_status(&app(), "release/1.0", &none())))
            .checks
            .is_empty()
    );
    assert!(
        rig.requests()
            .last()
            .unwrap()
            .url
            .contains("/commits/release/1.0/status")
    );
}

#[test]
fn ci_status_an_unknown_ref_is_not_found_invalid_refs_never_reach_the_server() {
    let (rig, _) = seeded();
    assert_eq!(
        code(&rig.run(rig.provider.ci_status(&app(), "nope", &none()))),
        "NotFound"
    );
    let mark = rig.requests().len();
    for r in ["", "a..b", "x\ny", "a?b", "/abs", "trail/", "a b"] {
        assert_eq!(
            code(&rig.run(rig.provider.ci_status(&app(), r, &none()))),
            "InvalidArgument",
            "{r:?}"
        );
    }
    assert_eq!(rig.requests().len(), mark);
}

// ---------------------------------------------------------------------------------------------
// templates
// ---------------------------------------------------------------------------------------------

fn template(name: &str, body: &str) -> HostedPrTemplate {
    HostedPrTemplate {
        name: name.to_owned(),
        body: body.to_owned(),
    }
}

#[test]
fn templates_finds_the_default_template_and_a_template_directory() {
    let (rig, repo) = seeded();
    rig.world.with_repo(&repo, |r| {
        r.set_file("README.md", "x");
        r.set_file(
            ".gitea/PULL_REQUEST_TEMPLATE.md",
            "Default body\r\n- [ ] tests",
        );
        r.set_file(
            ".github/PULL_REQUEST_TEMPLATE.md",
            "ignored: second default",
        );
        r.set_file(".github/PULL_REQUEST_TEMPLATE/bugfix.md", "## Bug");
        r.set_file(".github/PULL_REQUEST_TEMPLATE/feature.md", "## Feature");
        r.set_file(".github/PULL_REQUEST_TEMPLATE/config.yml", "x");
    });
    assert_eq!(
        val(rig.run(rig.provider.templates(&app(), &none()))),
        [
            template("default", "Default body\r\n- [ ] tests"),
            template("bugfix.md", "## Bug"),
            template("feature.md", "## Feature"),
        ]
    );
}

#[test]
fn templates_a_repository_without_templates_or_without_files_has_none() {
    let (rig, repo) = seeded();
    assert!(val(rig.run(rig.provider.templates(&app(), &none()))).is_empty());
    rig.world.with_repo(&repo, |r| r.set_file("src/a.ts", "x"));
    assert!(val(rig.run(rig.provider.templates(&app(), &none()))).is_empty());
}

#[test]
fn templates_recognises_lower_case_and_txt_template_names_caps_the_number_of_templates() {
    let (rig, repo) = seeded();
    rig.world.with_repo(&repo, |r| {
        r.set_file("pull_request_template.txt", "txt body");
        for i in 0..30 {
            r.set_file(
                &format!("docs/PULL_REQUEST_TEMPLATE/t{i:02}.md"),
                &format!("b{i}"),
            );
        }
    });
    let t = val(rig.run(rig.provider.templates(&app(), &none())));
    assert_eq!(t[0], template("default", "txt body"));
    assert_eq!(t.len(), 20);
}

#[test]
fn templates_propagates_server_failures_other_than_not_found_and_honours_cancellation() {
    let (rig, _) = seeded();
    rig.world
        .fail(FailPath::new(|_, p| p.contains("contents"), 403, 1));
    assert_eq!(
        code(&rig.run(rig.provider.templates(&app(), &none()))),
        "AuthFailed"
    );
    assert_eq!(
        code(&rig.run(rig.provider.templates(&app(), &cancelled()))),
        "Cancelled"
    );
}

// ---------------------------------------------------------------------------------------------
// uploadSshKey
// ---------------------------------------------------------------------------------------------

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeFakeFakeFakeFakeFakeFakeFakeFakeFakeFake me@laptop";

#[test]
fn upload_ssh_key_uploads_and_returns_the_id_and_title() {
    let (rig, _) = seeded();
    let k = val(rig.run(rig.provider.upload_ssh_key("Laptop", KEY, &none())));
    assert_eq!(
        k,
        HostedSshKey {
            id: "1".into(),
            title: "Laptop".into(),
        }
    );
    assert_eq!(
        body_of(&rig.requests()[0]),
        json!({ "title": "Laptop", "key": KEY, "read_only": false })
    );
}

#[test]
fn upload_ssh_key_a_key_already_on_the_account_is_precondition_failed_already_exists() {
    let (rig, _) = seeded();
    val(rig.run(rig.provider.upload_ssh_key("A", KEY, &none())));
    assert_eq!(
        reason(&rig.run(rig.provider.upload_ssh_key("B", KEY, &none()))).as_deref(),
        Some("alreadyExists")
    );
}

#[test]
fn upload_ssh_key_validates_title_and_key_format_locally() {
    let (rig, _) = seeded();
    let long_title = "x".repeat(256);
    let two_keys = format!("{KEY}\nssh-rsa AAAA");
    let huge = format!("ssh-ed25519 {}", "A".repeat(20_000));
    for (t, k) in [
        ("", KEY),
        (long_title.as_str(), KEY),
        ("a\nb", KEY),
        ("T", "not a key"),
        ("T", two_keys.as_str()),
        ("T", "ssh-rsa"),
        ("T", "ssh-ed25519 !!!"),
        ("T", huge.as_str()),
    ] {
        assert_eq!(
            code(&rig.run(rig.provider.upload_ssh_key(t, k, &none()))),
            "InvalidArgument",
            "{t:?} {k:?}"
        );
    }
    assert!(rig.requests().is_empty());
}

#[test]
fn upload_ssh_key_accepts_a_key_without_comment_and_trims_whitespace_anonymous_is_auth_failed() {
    let (rig, _) = seeded();
    assert_eq!(
        code(&rig.run(rig.provider.upload_ssh_key(
            "T",
            "  ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQ==  \n",
            &none()
        ))),
        "ok"
    );
    assert_eq!(
        code(&rig.run(rig.connect(None, None).upload_ssh_key("T", KEY, &none()))),
        "AuthFailed"
    );
}

// ---------------------------------------------------------------------------------------------
// errors, retries and cancellation through the provider
// ---------------------------------------------------------------------------------------------

#[test]
fn a_rate_limit_is_retryable_io_with_reason_and_retry_after_ms() {
    let (rig, repo) = seeded();
    rig.world.add_pull(&repo, PullSpec::number(1));
    rig.world.set_rate_limit_next(3600);
    let e = fail(rig.run(rig.provider.pull_requests().list(
        &app(),
        &HostedPrQuery::default(),
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("rateLimited")
    );
    assert_eq!(detail_i64(&e, "retryAfterMs"), Some(3_600_000));
}

#[test]
fn a_cancelled_token_is_cancelled_without_a_request() {
    let (rig, _) = seeded();
    assert_eq!(
        code(&rig.run(rig.provider.pull_requests().list(
            &app(),
            &HostedPrQuery::default(),
            &cancelled()
        ))),
        "Cancelled"
    );
    assert_eq!(
        code(&rig.run(rig.provider.repo(&app(), &cancelled()))),
        "Cancelled"
    );
    assert!(rig.requests().is_empty());
}

#[test]
fn server_errors_are_retryable_io_after_the_retries() {
    let (rig, _) = seeded();
    rig.world.fail(FailPath::new(
        |m, p| m == "GET" && p.ends_with("/repos/acme/app"),
        500,
        99,
    ));
    let e = fail(rig.run(rig.provider.repo(&app(), &none())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}

#[test]
fn the_token_never_appears_in_errors_or_log_records() {
    let (rig, _) = seeded();
    rig.world
        .fail(FailPath::new(|_, _| true, 401, 1).message(&format!("bad token {GOOD_TOKEN}")));
    let e = fail(rig.run(rig.provider.repo(&app(), &none())));
    assert!(
        !serde_json::to_string(e.message())
            .unwrap()
            .contains(GOOD_TOKEN)
    );
    assert!(
        !serde_json::to_string(e.details())
            .unwrap()
            .contains(GOOD_TOKEN)
    );
    assert!(!format!("{:?}", rig.logger.records()).contains(GOOD_TOKEN));
}

#[test]
fn a_malformed_json_body_is_parse_error() {
    let (rig, _) = seeded();
    rig.http.route(
        HttpMatcher::regex("/repos/acme/app$"),
        FakeHttpResponse::status(200).body("<html>proxy login</html>"),
    );
    assert_eq!(
        code(&rig.run(rig.provider.repo(&app(), &none()))),
        "ParseError"
    );
}

#[test]
fn a_payload_of_the_wrong_shape_is_parse_error_not_an_exception() {
    let (rig, _) = seeded();
    rig.http.route(
        HttpMatcher::regex(r"/pulls\?"),
        FakeHttpResponse::status(200).body(r#"{"not":"a list"}"#),
    );
    let list = || {
        rig.run(
            rig.provider
                .pull_requests()
                .list(&app(), &HostedPrQuery::default(), &none()),
        )
    };
    assert_eq!(code(&list()), "ParseError");
    rig.http.route(
        HttpMatcher::regex(r"/pulls\?"),
        FakeHttpResponse::status(200).body("[1,2]"),
    );
    assert_eq!(code(&list()), "ParseError");
    rig.http.route(
        HttpMatcher::regex("/user$"),
        FakeHttpResponse::status(200).body("{}"),
    );
    assert_eq!(
        code(&rig.run(rig.provider.current_user(&none()))),
        "ParseError"
    );
}

// ---------------------------------------------------------------------------------------------
// sub-path installations
// ---------------------------------------------------------------------------------------------

#[test]
fn serves_gitea_api_v1_and_keeps_every_request_under_the_base_url() {
    let rig = make_rig_with(Some("https://git.example.test/gitea"), Some(GOOD_TOKEN));
    rig.world.add_repo("acme", "app", RepoOptions::default());
    let r = val(rig.run(rig.provider.repo(&app(), &none())));
    assert_eq!(r.web_url, "https://git.example.test/gitea/acme/app");
    assert_eq!(
        rig.requests()[0].url,
        "https://git.example.test/gitea/api/v1/repos/acme/app"
    );
}
