//! Port of `provider.test.ts`: the provider over the `FakeBitbucket` imitation through
//! `FakeHttpClient`, on the virtual `InstantClock`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_hosting_common::js::{date_parse, encode_uri_component};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, Priority, Result};
use gitaverse_ports::{
    HostedAffiliation, HostedDiffSide, HostedForkSpec, HostedIssuePatch, HostedIssueQuery,
    HostedIssueSpec, HostedIssueState, HostedIssueStateFilter, HostedMergeMethod, HostedMergeSpec,
    HostedPageQuery, HostedPrHead, HostedPrQuery, HostedPrSpec, HostedPrState, HostedPrStateFilter,
    HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReviewComment, HostedReviewEvent,
    HostedReviewSpec, HostedReviewState, HostedUser, HttpClientPort, HttpRequest, HttpResponse,
};
use gitaverse_testing::{FakeHttpResponse, capture_raw_logs};
use serde_json::{Value, json};
use support::*;

fn world() -> FakeBitbucket {
    let w = FakeBitbucket::new();
    w.add_repo("acme", "app");
    w
}

fn pr_spec() -> HostedPrSpec {
    HostedPrSpec {
        title: "Add thing".into(),
        body: "Body".into(),
        head: HostedPrHead {
            branch: "feature".into(),
            repo: None,
        },
        base: "main".into(),
        draft: false,
        reviewers: Vec::new(),
        assignees: Vec::new(),
        labels: Vec::new(),
    }
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn cancel_opts(token: &CancellationToken) -> CallOptions {
    CallOptions::with_cancel(token.clone())
}

fn timeout_opts(ms: u64) -> CallOptions {
    CallOptions {
        timeout: Some(Duration::from_millis(ms)),
        ..CallOptions::default()
    }
}

fn status(s: u16) -> FakeHttpResponse {
    FakeHttpResponse::status(s)
}

fn secs(iso: &str) -> i64 {
    date_parse(iso).unwrap() / 1000
}

fn repo_query() -> HostedRepoQuery {
    HostedRepoQuery::default()
}

fn pr_query() -> HostedPrQuery {
    HostedPrQuery::default()
}

fn issue_query() -> HostedIssueQuery {
    HostedIssueQuery::default()
}

fn per_page(n: Option<u32>, cursor: Option<String>) -> HostedPageQuery {
    HostedPageQuery {
        cursor,
        per_page: n,
    }
}

// ---------------------------------------------------------------------------------------------
// authentication
// ---------------------------------------------------------------------------------------------

#[test]
fn sends_http_basic_for_an_app_password_and_bearer_for_an_oauth_token() {
    let w = world();
    let c = connect_as(&w, Some(token(&ann(), TokenKind::App)));
    c.run(c.provider.current_user(&none())).unwrap();
    assert_eq!(
        w.last().auth,
        Some(format!("Basic {}", btoa("ann:fake-app-password")))
    );
    let c = connect_as(&w, Some(token(&ann(), TokenKind::Oauth)));
    c.run(c.provider.current_user(&none())).unwrap();
    assert_eq!(
        w.last().auth.as_deref(),
        Some("Bearer fake-oauth-access-token")
    );
}

#[test]
fn sends_no_authorization_header_when_anonymous_and_answers_current_user_locally() {
    let w = world();
    let c = connect_as(&w, None);
    assert_eq!(code(&c.run(c.provider.current_user(&none()))), "AuthFailed");
    assert_eq!(w.log().len(), 0);
    w.world().repo_mut("acme/app").unwrap()["is_private"] = json!(false);
    val(c.run(c.provider.repo(&repo(), &none())));
    assert_eq!(w.last().auth, None);
}

#[test]
fn passes_a_token_lookup_failure_through_without_any_request() {
    let w = world();
    let c = connect_with_token_error(&w);
    assert_eq!(
        code(&c.run(c.provider.repo(&repo(), &none()))),
        "AuthFailed"
    );
    assert_eq!(w.log().len(), 0);
}

#[test]
fn maps_current_user_fields() {
    let c = connect(&world());
    let u = val(c.run(c.provider.current_user(&none())));
    assert_eq!(
        u,
        HostedUser {
            login: "ann".into(),
            name: Some("Ann Example".into()),
            avatar_url: Some("https://secure.gravatar.com/avatar/ann".into()),
        }
    );
}

#[test]
fn never_leaks_the_credentials_into_errors_or_logs() {
    let w = world();
    let user = FakeUser {
        app_password: "sup3r-s3cret-pw".into(),
        ..ann()
    };
    let c = connect_as(&w, Some(token(&user, TokenKind::App)));
    let (result, logs) = capture_raw_logs(|| c.run(c.provider.current_user(&none())));
    let e = bad(result);
    let text = format!("{} {e:?} {logs:?}", serde_json::to_string(&e).unwrap());
    assert!(!text.contains("sup3r-s3cret-pw"));
    assert!(!text.contains(&btoa("ann:sup3r-s3cret-pw")));
}

#[test]
fn refuses_to_match_foreign_hosts_and_matches_case_insensitively() {
    let c = connect_with(
        &world(),
        None,
        &ConnectOptions {
            host: Some("bitbucket.example".into()),
            ..ConnectOptions::default()
        },
    );
    assert!(c.provider.matches("BITBUCKET.ORG"));
    assert!(c.provider.matches("www.bitbucket.org"));
    assert!(c.provider.matches("bitbucket.example"));
    assert!(!c.provider.matches("github.com"));
}

// ---------------------------------------------------------------------------------------------
// repositories
// ---------------------------------------------------------------------------------------------

#[test]
fn maps_a_repository_strips_user_info_from_the_clone_url_reports_forks() {
    let w = world();
    w.add_repo_with(
        "bob",
        "app",
        json!({ "parent": { "full_name": "acme/app" }, "is_private": false }),
    );
    let c = connect(&w);
    let r = val(c.run(c.provider.repo(&repo_id("bob", "app"), &none())));
    assert_eq!(r.https_clone_url, "https://bitbucket.org/bob/app.git");
    assert_eq!(
        r.ssh_clone_url.as_deref(),
        Some("git@bitbucket.org:bob/app.git")
    );
    assert!(r.fork);
    assert_eq!(r.parent, Some(repo()));
    assert!(!r.private);
    assert_eq!(r.default_branch.as_deref(), Some("main"));
    assert_eq!(r.updated_at, secs("2024-05-01T10:00:00Z"));
}

#[test]
fn builds_a_clone_url_when_the_links_are_missing() {
    let w = world();
    w.world().repo_mut("acme/app").unwrap()["links"] = json!({});
    let c = connect(&w);
    let r = val(c.run(c.provider.repo(&repo(), &none())));
    assert_eq!(r.https_clone_url, "https://bitbucket.org/acme/app.git");
    assert_eq!(r.web_url, "https://bitbucket.org/acme/app");
    assert_eq!(r.ssh_clone_url, None);
}

/// TS `it.each` `rejects %s before any request` (6 rows).
#[test]
fn rejects_malformed_ids_before_any_request() {
    let rows = [
        (
            "dot segment",
            HostedRepoId {
                owner: "..".into(),
                ..repo()
            },
        ),
        (
            "slash",
            HostedRepoId {
                name: "a/b".into(),
                ..repo()
            },
        ),
        (
            "empty",
            HostedRepoId {
                name: String::new(),
                ..repo()
            },
        ),
        (
            "space",
            HostedRepoId {
                owner: "a b".into(),
                ..repo()
            },
        ),
        (
            "query",
            HostedRepoId {
                name: "a?x=1".into(),
                ..repo()
            },
        ),
        (
            "foreign host",
            HostedRepoId {
                host: "github.com".into(),
                ..repo()
            },
        ),
    ];
    for (label, id) in rows {
        let w = world();
        let c = connect(&w);
        assert_eq!(
            code(&c.run(c.provider.repo(&id, &none()))),
            "InvalidArgument",
            "{label}"
        );
        assert_eq!(
            code(&c.run(c.provider.pull_requests().list(&id, &pr_query(), &none()))),
            "InvalidArgument",
            "{label}"
        );
        assert_eq!(
            code(&c.run(c.provider.ci_status(&id, "main", &none()))),
            "InvalidArgument",
            "{label}"
        );
        assert_eq!(w.log().len(), 0, "{label}");
    }
}

#[test]
fn lists_with_member_role_by_default_owner_role_for_mine_a_workspace_path_and_a_search() {
    let w = world();
    let c = connect(&w);
    val(c.run(c.provider.repos(&repo_query(), &none())));
    assert_eq!(w.last().query_get("role"), Some("member"));
    let query = HostedRepoQuery {
        affiliation: Some(HostedAffiliation::Mine),
        owner: Some("acme".into()),
        search: Some("a\"b\\c\nd".into()),
        ..HostedRepoQuery::default()
    };
    val(c.run(c.provider.repos(&query, &none())));
    let r = w.last();
    assert_eq!(r.path, "/2.0/repositories/acme");
    assert_eq!(r.query_get("role"), Some("owner"));
    assert_eq!(r.query_get("q"), Some(r#"name ~ "a\"b\\c d""#));
}

#[test]
fn clamps_per_page_and_paginates_with_opaque_cursors() {
    let w = FakeBitbucket::new();
    for i in 0..25 {
        w.add_repo("acme", &format!("r{i}"));
    }
    let c = connect(&w);
    let with_page = |page: HostedPageQuery| HostedRepoQuery {
        page,
        ..HostedRepoQuery::default()
    };
    val(c.run(
        c.provider
            .repos(&with_page(per_page(Some(0), None)), &none()),
    ));
    assert_eq!(w.last().query_get("pagelen"), Some("1"));
    val(c.run(
        c.provider
            .repos(&with_page(per_page(Some(1000), None)), &none()),
    ));
    assert_eq!(w.last().query_get("pagelen"), Some("100"));
    // TS passed `perPage: NaN`; the Rust field is a `u32`, so the default comes from `None`.
    val(c.run(c.provider.repos(&with_page(per_page(None, None)), &none())));
    assert_eq!(w.last().query_get("pagelen"), Some("30"));
    let mut names = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let page = val(c.run(
            c.provider
                .repos(&with_page(per_page(Some(10), cursor.clone())), &none()),
        ));
        names.extend(page.items.into_iter().map(|x| x.id.name));
        match page.next_cursor {
            None => break,
            Some(next) => cursor = Some(next),
        }
    }
    assert_eq!(names.len(), 25);
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 25);
}

#[test]
fn refuses_a_cursor_that_points_off_the_api_token_exfiltration() {
    let w = world();
    let c = connect(&w);
    let before = w.log().len();
    for cursor in [
        "https://evil.example/2.0/repositories",
        "https://api.bitbucket.org.evil.example/2.0/repositories",
        "https://api.bitbucket.org@evil.example/2.0/repositories",
        "http://api.bitbucket.org/2.0/repositories",
        "https://api.bitbucket.org/20/repositories",
        "not a url",
    ] {
        let query = HostedRepoQuery {
            page: per_page(None, Some(cursor.into())),
            ..HostedRepoQuery::default()
        };
        assert_eq!(
            code(&c.run(c.provider.repos(&query, &none()))),
            "InvalidArgument",
            "{cursor}"
        );
    }
    assert_eq!(w.log().len(), before);
}

#[test]
fn refuses_a_server_provided_next_link_that_points_off_the_api() {
    let w = world();
    w.on_request(|_, _| {
        Some(json_response(
            200,
            &json!({ "values": [], "next": "https://evil.example/steal" }),
        ))
    });
    let c = connect(&w);
    assert_eq!(
        code(&c.run(c.provider.repos(&repo_query(), &none()))),
        "ParseError"
    );
}

#[test]
fn skips_records_that_are_not_repositories() {
    let w = world();
    let app = w.world().repo("acme/app").cloned().unwrap();
    w.on_request(move |_, _| {
        Some(json_response(
            200,
            &json!({ "values": [{ "nonsense": true }, 3, null, app] }),
        ))
    });
    let c = connect(&w);
    assert_eq!(
        val(c.run(c.provider.repos(&repo_query(), &none())))
            .items
            .len(),
        1
    );
}

#[test]
fn creates_a_repository_in_a_workspace_duplicates_are_precondition_failed() {
    let w = world();
    let c = connect(&w);
    let spec = HostedRepoSpec {
        name: "My New Repo!".into(),
        owner: Some("acme".into()),
        description: Some("d".into()),
        private: false,
        initialize: false,
    };
    let r = val(c.run(c.provider.create_repo(&spec, &none())));
    assert_eq!(r.id.name, "my-new-repo");
    let post = w.log().into_iter().find(|x| x.method == "POST").unwrap();
    assert_eq!(post.path, "/2.0/repositories/acme/my-new-repo");
    let body = post.body.unwrap();
    assert_eq!(body["scm"], "git");
    assert_eq!(body["is_private"], false);
    assert_eq!(body["description"], "d");
    assert_eq!(body["name"], "My New Repo!");
    let dup = HostedRepoSpec {
        name: "app".into(),
        owner: Some("acme".into()),
        private: true,
        ..HostedRepoSpec::default()
    };
    let e = bad(c.run(c.provider.create_repo(&dup, &none())));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&e, "reason"), Some("alreadyExists"));
}

#[test]
fn creates_in_the_user_workspace_without_an_owner_and_validates_the_name() {
    let w = world();
    let c = connect(&w);
    let mine = HostedRepoSpec {
        name: "mine".into(),
        private: true,
        ..HostedRepoSpec::default()
    };
    assert_eq!(
        val(c.run(c.provider.create_repo(&mine, &none()))).id.owner,
        "ann"
    );
    let blank = HostedRepoSpec {
        name: " !! ".into(),
        private: true,
        ..HostedRepoSpec::default()
    };
    assert_eq!(
        code(&c.run(c.provider.create_repo(&blank, &none()))),
        "InvalidArgument"
    );
}

#[test]
fn uses_the_account_username_personal_workspace_slug_when_it_differs_from_the_nickname() {
    let w = world();
    w.add_repo("ann-ws", "seed");
    w.on_request(|r, _| {
        (r.path == "/2.0/user" && r.method == "GET").then(|| {
            json_response(
                200,
                &json!({
                    "type": "user",
                    "nickname": "ann",
                    "username": "ann-ws",
                    "account_id": "0123456789abcdef01234567",
                }),
            )
        })
    });
    let c = connect(&w);
    let spec = HostedRepoSpec {
        name: "mine".into(),
        private: true,
        ..HostedRepoSpec::default()
    };
    let created = val(c.run(c.provider.create_repo(&spec, &none())));
    assert_eq!(created.id.owner, "ann-ws");
    assert_eq!(w.last().path, "/2.0/repositories/ann-ws/mine");
}

#[test]
fn initialises_with_a_readme_commit_and_reports_a_partial_failure() {
    let w = world();
    let c = connect(&w);
    let spec = HostedRepoSpec {
        name: "init".into(),
        owner: Some("acme".into()),
        private: true,
        initialize: true,
        ..HostedRepoSpec::default()
    };
    val(c.run(c.provider.create_repo(&spec, &none())));
    let src = w
        .log()
        .into_iter()
        .find(|x| x.path.ends_with("/src"))
        .unwrap();
    assert!(src.body.unwrap().as_str().unwrap().contains("README.md="));

    let w2 = world();
    let c2 = connect(&w2);
    w2.on_request(|r, _| {
        r.path
            .ends_with("/src")
            .then(|| json_response(403, &json!({ "error": { "message": "no write" } })))
    });
    let spec2 = HostedRepoSpec {
        name: "init2".into(),
        ..spec
    };
    let e = bad(c2.run(c2.provider.create_repo(&spec2, &none())));
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    assert_eq!(detail_bool(&e, "partial"), Some(true));
    assert_eq!(detail_bool(&e, "repoCreated"), Some(true));
    assert!(w2.world().repo("acme/init2").is_some());
}

#[test]
fn forks_with_and_without_owner_name_and_lists_forks() {
    let w = world();
    let c = connect(&w);
    let a = val(c.run(
        c.provider
            .forks()
            .create(&repo(), &HostedForkSpec::default(), &none()),
    ));
    assert_eq!(a.id.owner, "ann");
    assert_eq!(w.last().body, Some(json!({})));
    let spec = HostedForkSpec {
        owner: Some("bobs".into()),
        name: Some("copy".into()),
    };
    let b = val(c.run(c.provider.forks().create(&repo(), &spec, &none())));
    assert_eq!(
        w.last().body,
        Some(json!({ "name": "copy", "workspace": { "slug": "bobs" } }))
    );
    assert_eq!(b.id, repo_id("bobs", "copy"));
    let forks = val(c.run(
        c.provider
            .forks()
            .list(&repo(), &HostedPageQuery::default(), &none()),
    ));
    assert_eq!(forks.items.len(), 2);
    let bad_name = HostedForkSpec {
        name: Some("!!".into()),
        ..HostedForkSpec::default()
    };
    assert_eq!(
        code(&c.run(c.provider.forks().create(&repo(), &bad_name, &none()))),
        "InvalidArgument"
    );
    let bad_owner = HostedForkSpec {
        owner: Some("a/b".into()),
        ..HostedForkSpec::default()
    };
    assert_eq!(
        code(&c.run(c.provider.forks().create(&repo(), &bad_owner, &none()))),
        "InvalidArgument"
    );
}

// ---------------------------------------------------------------------------------------------
// pull requests: reading
// ---------------------------------------------------------------------------------------------

#[test]
fn maps_a_pull_request_including_participants_drafts_and_states() {
    let w = world();
    w.add_pull_with(
        "acme/app",
        json!({
            "draft": true,
            "reviewers": [{ "nickname": "bob", "display_name": "Bob Builder" }],
            "participants": [{
                "user": { "nickname": "bob" },
                "role": "REVIEWER",
                "approved": false,
                "state": "changes_requested",
            }],
        }),
    );
    let c = connect(&w);
    let pr = val(c.run(c.provider.pull_requests().get(&repo(), 1, &none())));
    assert_eq!(pr.number, 1);
    assert!(pr.draft);
    assert_eq!(pr.state, HostedPrState::Open);
    assert_eq!(pr.review_state, HostedReviewState::ChangesRequested);
    assert_eq!(pr.mergeable, None);
    assert_eq!(pr.merged_at, None);
    assert_eq!(pr.labels.len(), 0);
    assert_eq!(pr.assignees.len(), 0);
    assert_eq!(pr.author.login, "ann");
    assert_eq!(
        pr.reviewers,
        [HostedUser {
            login: "bob".into(),
            name: Some("Bob Builder".into()),
            avatar_url: None,
        }]
    );
    assert_eq!(pr.base.ref_name, "main");
    assert_eq!(pr.base.repo, Some(repo()));
    assert_eq!(pr.head.ref_name, "feature-1");
    assert_eq!(pr.head.repo, Some(repo()));
    assert_eq!(
        pr.head.clone_url.as_deref(),
        Some("https://bitbucket.org/acme/app.git")
    );
    assert_eq!(pr.web_url, "https://bitbucket.org/acme/app/pull-requests/1");
    assert_eq!(pr.checkout_ref, None);
}

#[test]
fn resolves_the_12_character_head_hash_to_the_full_sha() {
    let w = world();
    w.add_pull("acme/app");
    let c = connect(&w);
    let pr = val(c.run(c.provider.pull_requests().get(&repo(), 1, &none())));
    assert_eq!(pr.head.sha, full_sha("pr1"));
    // The list keeps what Bitbucket sent: no extra request per item.
    let before = w.log().len();
    let page = val(c.run(
        c.provider
            .pull_requests()
            .list(&repo(), &pr_query(), &none()),
    ));
    assert_eq!(page.items[0].head.sha, full_sha("pr1")[..12]);
    assert_eq!(w.log().len() - before, 1);
}

#[test]
fn keeps_the_short_hash_when_it_cannot_be_resolved() {
    let w = world();
    w.add_pull("acme/app");
    w.on_request(|r, _| {
        r.path
            .contains("/commit/")
            .then(|| json_response(500, &json!({})))
    });
    let c = connect(&w);
    w.world().failures.clear();
    let pr = val(c.run(c.provider.pull_requests().get(&repo(), 1, &none())));
    assert_eq!(pr.head.sha, full_sha("pr1")[..12]);
}

#[test]
fn keeps_the_short_hash_when_the_commit_endpoint_lies() {
    let w = world();
    w.add_pull("acme/app");
    w.on_request(|r, _| {
        r.path
            .contains("/commit/")
            .then(|| json_response(200, &json!({ "hash": "f".repeat(40) })))
    });
    let c = connect(&w);
    let pr = val(c.run(c.provider.pull_requests().get(&repo(), 1, &none())));
    assert_eq!(pr.head.sha.len(), 12);
}

#[test]
fn handles_a_deleted_fork_no_source_repository() {
    let w = world();
    w.add_pull_with(
        "acme/app",
        json!({
            "source": {
                "branch": { "name": "gone" },
                "commit": { "hash": "abcdef123456" },
                "repository": null,
            },
        }),
    );
    let c = connect(&w);
    let pr = val(c.run(c.provider.pull_requests().get(&repo(), 1, &none())));
    assert_eq!(pr.head.repo, None);
    assert_eq!(pr.head.clone_url, None);
}

/// TS `it.each` `state %s asks for %j` (4 rows).
#[test]
fn state_filter_asks_for_the_bitbucket_states() {
    let rows: [(HostedPrStateFilter, &[&str]); 4] = [
        (HostedPrStateFilter::Open, &["OPEN"]),
        (HostedPrStateFilter::Merged, &["MERGED"]),
        (HostedPrStateFilter::Closed, &["DECLINED", "SUPERSEDED"]),
        (
            HostedPrStateFilter::All,
            &["OPEN", "MERGED", "DECLINED", "SUPERSEDED"],
        ),
    ];
    for (state, expected) in rows {
        let w = world();
        let c = connect(&w);
        let query = HostedPrQuery {
            state: Some(state),
            ..HostedPrQuery::default()
        };
        c.run(c.provider.pull_requests().list(&repo(), &query, &none()))
            .unwrap();
        assert_eq!(w.last().query_all("state"), expected, "{state:?}");
    }
}

#[test]
fn builds_a_query_from_filters_quoting_every_value() {
    let w = world();
    let c = connect(&w);
    let query = HostedPrQuery {
        author: Some("a\"nn".into()),
        reviewer: Some("bob".into()),
        head: Some("fork:feat\\x".into()),
        base: Some("main".into()),
        search: Some("fix \"it\"".into()),
        ..HostedPrQuery::default()
    };
    val(c.run(c.provider.pull_requests().list(&repo(), &query, &none())));
    assert_eq!(
        w.last().query_get("q"),
        Some(
            r#"author.nickname = "a\"nn" AND reviewers.nickname = "bob" AND source.branch.name = "feat\\x" AND destination.branch.name = "main" AND title ~ "fix \"it\"""#
        )
    );
}

#[test]
fn assignee_filters_are_unsupported() {
    let c = connect(&world());
    let query = HostedPrQuery {
        assignee: Some("x".into()),
        ..HostedPrQuery::default()
    };
    let e = bad(c.run(c.provider.pull_requests().list(&repo(), &query, &none())));
    assert_eq!(e.code(), ErrorCode::Unsupported);
    assert_eq!(detail_str(&e, "feature"), Some("assignees"));
}

#[test]
fn walks_25_pull_requests_in_pages_without_duplicates() {
    let w = world();
    for _ in 0..25 {
        w.add_pull("acme/app");
    }
    let c = connect(&w);
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..5 {
        let query = HostedPrQuery {
            page: per_page(Some(10), cursor.clone()),
            ..HostedPrQuery::default()
        };
        let page = val(c.run(c.provider.pull_requests().list(&repo(), &query, &none())));
        seen.extend(page.items.iter().map(|p| p.number));
        match page.next_cursor {
            None => break,
            Some(next) => cursor = Some(next),
        }
    }
    assert_eq!(seen, (1..=25).collect::<Vec<u64>>());
}

/// TS `it.each` `rejects the pull request number %s`: the rows 0 and
/// `Number.MAX_SAFE_INTEGER + 2`; -1, 1.5 and NaN are not `u64` values (waived in
/// `PARITY.md`).
#[test]
fn rejects_the_pull_request_number() {
    for n in [0, (1u64 << 53) + 1] {
        let w = world();
        let c = connect(&w);
        assert_eq!(
            code(&c.run(c.provider.pull_requests().get(&repo(), n, &none()))),
            "InvalidArgument",
            "{n}"
        );
        assert_eq!(w.log().len(), 0);
    }
}

#[test]
fn maps_declined_and_superseded_to_closed_merged_with_a_timestamp() {
    let w = world();
    w.add_pull_with("acme/app", json!({ "state": "SUPERSEDED" }));
    w.add_pull_with(
        "acme/app",
        json!({ "state": "MERGED", "updated_on": "2024-06-01T00:00:00Z" }),
    );
    let c = connect(&w);
    assert_eq!(
        val(c.run(c.provider.pull_requests().get(&repo(), 1, &none()))).state,
        HostedPrState::Closed
    );
    let merged = val(c.run(c.provider.pull_requests().get(&repo(), 2, &none())));
    assert_eq!(merged.state, HostedPrState::Merged);
    assert_eq!(merged.merged_at, Some(secs("2024-06-01T00:00:00Z")));
}

#[test]
fn returns_a_unified_diff_through_a_same_origin_redirect_byte_for_byte() {
    let w = world();
    w.add_pull("acme/app");
    let text = format!(
        "diff --git a/é.txt b/é.txt\r\n+héllo \u{1F600}\r\n{}",
        "x".repeat(3_000_000)
    );
    w.world().diff_text = text.clone();
    let c = connect(&w);
    let diff = val(c.run(c.provider.pull_requests().diff(&repo(), 1, &none())));
    assert_eq!(diff, text);
    assert_eq!(
        w.log().iter().filter(|r| r.path.contains("diff")).count(),
        2
    );
}

#[test]
fn a_diff_of_a_missing_pull_request_is_not_found() {
    let c = connect(&world());
    assert_eq!(
        code(&c.run(c.provider.pull_requests().diff(&repo(), 9, &none()))),
        "NotFound"
    );
}

#[test]
fn a_diff_above_the_size_cap_is_an_error_not_a_truncation() {
    let w = world();
    w.add_pull("acme/app");
    let c = connect(&w);
    w.world().diff_text = "x".repeat(100);
    val(c.run(c.provider.pull_requests().diff(&repo(), 1, &none())));
    assert!(
        c.http
            .requests()
            .iter()
            .any(|r| r.max_response_bytes == Some(64 * 1024 * 1024))
    );
}

// ---------------------------------------------------------------------------------------------
// pull requests: creating
// ---------------------------------------------------------------------------------------------

#[test]
fn creates_with_reviewers_resolved_from_nicknames_uuids_and_account_ids() {
    let w = world();
    let c = connect(&w);
    let spec = HostedPrSpec {
        draft: true,
        reviewers: vec!["bob".into(), bob().uuid, ann().account_id],
        ..pr_spec()
    };
    let pr = val(c.run(c.provider.pull_requests().create(&repo(), &spec, &none())));
    assert!(pr.draft);
    assert_eq!(pr.title, "Add thing");
    let post = w
        .log()
        .into_iter()
        .find(|x| x.method == "POST" && x.path.ends_with("/pullrequests"))
        .unwrap();
    let body = post.body.unwrap();
    assert_eq!(body["title"], "Add thing");
    assert_eq!(body["description"], "Body");
    assert_eq!(body["draft"], true);
    assert_eq!(body["source"]["branch"]["name"], "feature");
    assert_eq!(body["destination"]["branch"]["name"], "main");
    assert_eq!(
        body["reviewers"],
        json!([
            { "account_id": bob().account_id },
            { "uuid": bob().uuid },
            { "account_id": ann().account_id },
        ])
    );
}

#[test]
fn fetches_the_workspace_members_once_per_operation_and_refuses_an_ambiguous_display_name() {
    let w = world();
    let c = connect(&w);
    let spec = HostedPrSpec {
        reviewers: vec!["bob".into(), "Ann Example".into()],
        ..pr_spec()
    };
    val(c.run(c.provider.pull_requests().create(&repo(), &spec, &none())));
    assert_eq!(
        w.log()
            .iter()
            .filter(|r| r.path.ends_with("/members"))
            .count(),
        1
    );
    w.world().users.push(FakeUser {
        nickname: "bob2".into(),
        display: "Ann Example".into(),
        ..bob()
    });
    let ambiguous = HostedPrSpec {
        reviewers: vec!["Ann Example".into()],
        ..pr_spec()
    };
    assert_eq!(
        code(
            &c.run(
                c.provider
                    .pull_requests()
                    .create(&repo(), &ambiguous, &none())
            )
        ),
        "InvalidArgument"
    );
}

#[test]
fn is_invalid_argument_for_an_unknown_reviewer() {
    let w = world();
    let c = connect(&w);
    let spec = HostedPrSpec {
        reviewers: vec!["nobody".into()],
        ..pr_spec()
    };
    let e = bad(c.run(c.provider.pull_requests().create(&repo(), &spec, &none())));
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert!(!w.log().iter().any(|r| r.method == "POST"));
}

#[test]
fn names_the_fork_repository_of_the_head() {
    let w = world();
    w.add_repo("bob", "app");
    let c = connect(&w);
    let spec = HostedPrSpec {
        head: HostedPrHead {
            branch: "f".into(),
            repo: Some(repo_id("bob", "app")),
        },
        ..pr_spec()
    };
    val(c.run(c.provider.pull_requests().create(&repo(), &spec, &none())));
    let post = w.log().into_iter().find(|r| r.method == "POST").unwrap();
    let body = post.body.unwrap();
    assert_eq!(body["source"]["branch"]["name"], "f");
    assert_eq!(body["source"]["repository"]["full_name"], "bob/app");
}

#[test]
fn refuses_labels_assignees_blank_titles_and_branches_without_a_request() {
    let w = world();
    let c = connect(&w);
    let create =
        |spec: &HostedPrSpec| c.run(c.provider.pull_requests().create(&repo(), spec, &none()));
    let labels = bad(create(&HostedPrSpec {
        labels: vec!["x".into()],
        ..pr_spec()
    }));
    assert_eq!(labels.code(), ErrorCode::Unsupported);
    assert_eq!(detail_str(&labels, "feature"), Some("labels"));
    let assignees = bad(create(&HostedPrSpec {
        assignees: vec!["x".into()],
        ..pr_spec()
    }));
    assert_eq!(detail_str(&assignees, "feature"), Some("assignees"));
    assert_eq!(
        code(&create(&HostedPrSpec {
            title: "  ".into(),
            ..pr_spec()
        })),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(&HostedPrSpec {
            base: String::new(),
            ..pr_spec()
        })),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(&HostedPrSpec {
            head: HostedPrHead {
                branch: " ".into(),
                repo: None
            },
            ..pr_spec()
        })),
        "InvalidArgument"
    );
    assert_eq!(w.log().len(), 0);
}

#[test]
fn a_duplicate_is_precondition_failed_already_exists_same_branches_are_invalid_argument() {
    let w = world();
    let c = connect(&w);
    val(c.run(
        c.provider
            .pull_requests()
            .create(&repo(), &pr_spec(), &none()),
    ));
    let dup = bad(c.run(
        c.provider
            .pull_requests()
            .create(&repo(), &pr_spec(), &none()),
    ));
    assert_eq!(dup.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&dup, "reason"), Some("alreadyExists"));
    let same = HostedPrSpec {
        head: HostedPrHead {
            branch: "main".into(),
            repo: None,
        },
        ..pr_spec()
    };
    assert_eq!(
        code(&c.run(c.provider.pull_requests().create(&repo(), &same, &none()))),
        "InvalidArgument"
    );
}

#[test]
fn does_not_retry_a_write_that_failed_with_503() {
    let w = world();
    w.world().failures.push_back(json_response(503, &json!({})));
    let c = connect(&w);
    assert_eq!(
        code(
            &c.run(
                c.provider
                    .pull_requests()
                    .create(&repo(), &pr_spec(), &none())
            )
        ),
        "Io"
    );
    assert_eq!(w.log().iter().filter(|r| r.method == "POST").count(), 1);
    assert_eq!(c.clock.waits().len(), 0);
}

// ---------------------------------------------------------------------------------------------
// pull requests: merging
// ---------------------------------------------------------------------------------------------

fn merge_spec() -> HostedMergeSpec {
    HostedMergeSpec::new(HostedMergeMethod::Merge)
}

fn merge(
    w: &FakeBitbucket,
    spec: &HostedMergeSpec,
    n: u64,
) -> Result<gitaverse_ports::HostedMergeResult> {
    let c = connect(w);
    c.run(c.provider.pull_requests().merge(&repo(), n, spec, &none()))
}

/// TS `it.each` `%s uses the %s strategy` (3 rows).
#[test]
fn merge_method_uses_the_bitbucket_strategy() {
    let rows = [
        (HostedMergeMethod::Merge, "merge_commit"),
        (HostedMergeMethod::Squash, "squash"),
        (HostedMergeMethod::Rebase, "rebase_merge"),
    ];
    for (method, strategy) in rows {
        let w = world();
        w.add_pull("acme/app");
        let spec = HostedMergeSpec {
            title: Some("T".into()),
            message: Some("M".into()),
            delete_branch: Some(true),
            ..HostedMergeSpec::new(method)
        };
        let m = val(merge(&w, &spec, 1));
        assert!(m.merged);
        assert_eq!(m.sha.as_deref(), Some(&full_sha("merge1")[..12]));
        assert_eq!(
            w.last().body,
            Some(json!({
                "type": "pullrequest",
                "merge_strategy": strategy,
                "close_source_branch": true,
                "message": "T\n\nM",
            })),
            "{method:?}"
        );
    }
}

/// `deleteBranch` unset or `false` keeps the source branch (TS `spec.deleteBranch === true`).
#[test]
fn keeps_the_source_branch_unless_delete_branch_is_true() {
    for delete_branch in [None, Some(false)] {
        let w = world();
        w.add_pull("acme/app");
        let spec = HostedMergeSpec {
            delete_branch,
            ..merge_spec()
        };
        val(merge(&w, &spec, 1));
        assert_eq!(
            w.last().body.unwrap()["close_source_branch"],
            json!(false),
            "{delete_branch:?}"
        );
    }
}

#[test]
fn omits_the_message_when_neither_title_nor_message_is_given() {
    let w = world();
    w.add_pull("acme/app");
    val(merge(&w, &merge_spec(), 1));
    assert!(w.last().body.unwrap().get("message").is_none());
}

#[test]
fn refuses_drafts_and_pull_requests_that_are_not_open() {
    let w = world();
    w.add_pull_with("acme/app", json!({ "draft": true }));
    w.add_pull_with("acme/app", json!({ "state": "MERGED" }));
    let d = bad(merge(&w, &merge_spec(), 1));
    assert_eq!(detail_str(&d, "reason"), Some("draft"));
    let m = bad(merge(&w, &merge_spec(), 2));
    assert_eq!(detail_str(&m, "reason"), Some("notMergeable"));
    assert!(!w.log().iter().any(|r| r.method == "POST"));
}

#[test]
fn guards_on_the_expected_head_sha_full_or_abbreviated() {
    let w = world();
    w.add_pull("acme/app");
    w.add_pull("acme/app");
    let guarded = |sha: String| HostedMergeSpec {
        expected_head_sha: Some(sha),
        ..merge_spec()
    };
    let stale = bad(merge(&w, &guarded("f".repeat(40)), 1));
    assert_eq!(stale.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&stale, "reason"), Some("headChanged"));
    assert!(val(merge(&w, &guarded(full_sha("pr1")), 1)).merged);
    assert!(val(merge(&w, &guarded(full_sha("pr2")[..7].to_owned()), 2)).merged);
    assert_eq!(
        code(&merge(&w, &guarded(String::new()), 2)),
        "PreconditionFailed"
    );
}

#[test]
fn merge_conflicts_are_precondition_failed_not_mergeable() {
    let w = world();
    w.add_pull("acme/app");
    w.world().merge_conflict = true;
    let e = bad(merge(&w, &merge_spec(), 1));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&e, "reason"), Some("notMergeable"));
}

#[test]
fn other_merge_failures_keep_their_mapping() {
    let w = world();
    w.add_pull("acme/app");
    w.on_request(|r, _| {
        r.path
            .ends_with("/merge")
            .then(|| json_response(403, &json!({})))
    });
    assert_eq!(code(&merge(&w, &merge_spec(), 1)), "AuthFailed");
}

#[test]
fn waits_for_an_asynchronous_merge_task() {
    let w = world();
    w.add_pull("acme/app");
    w.world().async_merge_polls = Some(3);
    let c = connect(&w);
    let m = val(c.run(
        c.provider
            .pull_requests()
            .merge(&repo(), 1, &merge_spec(), &none()),
    ));
    assert!(m.merged);
    assert_eq!(c.clock.waits(), [1000, 1000, 1000, 1000]);
}

#[test]
fn reports_a_failed_merge_task_and_a_task_that_never_finishes() {
    let w = world();
    w.add_pull("acme/app");
    w.world().async_merge_polls = Some(0);
    w.world().async_merge_fails = true;
    assert_eq!(
        detail_str(&bad(merge(&w, &merge_spec(), 1)), "reason"),
        Some("notMergeable")
    );
    let w2 = world();
    w2.add_pull("acme/app");
    w2.world().async_merge_polls = Some(10_000);
    assert_eq!(code(&merge(&w2, &merge_spec(), 1)), "Timeout");
}

fn task_polls(world: &World) -> usize {
    world
        .log
        .iter()
        .filter(|r| r.path.contains("task-status"))
        .count()
}

#[test]
fn cancelling_while_waiting_stops_the_polling() {
    let w = world();
    w.add_pull("acme/app");
    w.world().async_merge_polls = Some(10_000);
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let c = connect(&w);
    w.on_request(move |r, world| {
        if r.path.contains("task-status") && task_polls(world) == 2 {
            trigger.cancel();
        }
        None
    });
    let res = c.run(c.provider.pull_requests().merge(
        &repo(),
        1,
        &merge_spec(),
        &cancel_opts(&cancel),
    ));
    assert_eq!(code(&res), "Cancelled");
    assert_eq!(task_polls(&w.world()), 2);
}

#[test]
fn timeout_ms_bounds_the_whole_merge_every_poll_not_each_request() {
    let w = world();
    w.add_pull("acme/app");
    w.world().async_merge_polls = Some(10_000);
    let c = connect(&w);
    let e = bad(c.run(c.provider.pull_requests().merge(
        &repo(),
        1,
        &merge_spec(),
        &timeout_opts(3500),
    )));
    assert_eq!(e.code(), ErrorCode::Timeout);
    assert_eq!(detail_i64(&e, "timeoutMs"), Some(3500));
    assert_eq!(task_polls(&w.world()), 3);
}

#[test]
fn timeout_ms_bounds_get_retries_as_one_deadline() {
    let w = world();
    let calls = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&calls);
    w.on_request(move |_, _| {
        *counter.lock().unwrap() += 1;
        Some(status(503))
    });
    let c = connect(&w);
    assert_eq!(
        code(&c.run(c.provider.repo(&repo(), &timeout_opts(500)))),
        "Timeout"
    );
    assert_eq!(*calls.lock().unwrap(), 2);
}

#[test]
fn refuses_a_task_link_that_leaves_the_api() {
    let w = world();
    w.add_pull("acme/app");
    w.on_request(|r, _| {
        (r.path.ends_with("/merge") && r.method == "POST")
            .then(|| status(202).header("location", "https://evil.example/task"))
    });
    assert_eq!(code(&merge(&w, &merge_spec(), 1)), "ParseError");
}

#[test]
fn a_202_without_a_task_link_is_reported_as_not_merged_yet() {
    let w = world();
    w.add_pull("acme/app");
    w.on_request(|r, _| (r.path.ends_with("/merge") && r.method == "POST").then(|| status(202)));
    let m = val(merge(&w, &merge_spec(), 1));
    assert!(!m.merged);
    assert_eq!(m.sha, None);
}

// ---------------------------------------------------------------------------------------------
// pull requests: reviewing
// ---------------------------------------------------------------------------------------------

fn review_spec(
    event: HostedReviewEvent,
    body: &str,
    comments: Vec<HostedReviewComment>,
) -> HostedReviewSpec {
    HostedReviewSpec {
        event,
        body: body.into(),
        comments,
    }
}

fn line_comment(path: &str, line: u32, side: HostedDiffSide, body: &str) -> HostedReviewComment {
    HostedReviewComment {
        path: path.into(),
        line,
        side,
        body: body.into(),
        suggestion: None,
    }
}

#[test]
fn approves_and_requests_changes_posting_the_body_as_a_comment_first() {
    let w = world();
    w.add_pull("acme/app");
    let c = connect(&w);
    let a = val(c.run(c.provider.pull_requests().review(
        &repo(),
        1,
        &review_spec(HostedReviewEvent::Approve, "LGTM", Vec::new()),
        &none(),
    )));
    assert_eq!(a.state, HostedReviewEvent::Approve);
    assert!(a.web_url.unwrap().contains("comment-"));
    let last_segments: Vec<String> = w
        .log()
        .iter()
        .map(|r| r.last_segment().to_owned())
        .collect();
    assert_eq!(last_segments, ["comments", "approve"]);
    let r = val(c.run(c.provider.pull_requests().review(
        &repo(),
        1,
        &review_spec(HostedReviewEvent::RequestChanges, "", Vec::new()),
        &none(),
    )));
    assert_eq!(r.id, "requestChanges");
    assert_eq!(r.web_url, None);
    assert!(w.last().path.ends_with("request-changes"));
}

#[test]
fn maps_line_comments_left_from_right_to_and_suggestions() {
    let w = world();
    w.add_pull("acme/app");
    let c = connect(&w);
    let comments = vec![
        HostedReviewComment {
            suggestion: Some("let x = 1;".into()),
            ..line_comment("a.ts", 3, HostedDiffSide::Right, "nit")
        },
        line_comment("b ü.ts", 9, HostedDiffSide::Left, "why"),
    ];
    val(c.run(c.provider.pull_requests().review(
        &repo(),
        1,
        &review_spec(HostedReviewEvent::Comment, "LGTM", comments),
        &none(),
    )));
    let posts: Vec<Value> = w
        .log()
        .into_iter()
        .filter(|r| r.path.ends_with("/comments"))
        .map(|r| r.body.unwrap())
        .collect();
    assert_eq!(
        posts[0],
        json!({
            "content": { "raw": "nit\n\n```suggestion\nlet x = 1;\n```" },
            "inline": { "path": "a.ts", "to": 3 },
        })
    );
    assert_eq!(
        posts[1],
        json!({ "content": { "raw": "why" }, "inline": { "path": "b ü.ts", "from": 9 } })
    );
    assert_eq!(posts[2], json!({ "content": { "raw": "LGTM" } }));
}

#[test]
fn rolls_back_posted_comments_when_the_approval_fails() {
    let w = world();
    w.add_pull("acme/app");
    w.on_request(|r, _| {
        r.path.ends_with("/approve").then(|| {
            json_response(
                400,
                &json!({ "error": { "message": "You can't approve your own pull request" } }),
            )
        })
    });
    let c = connect(&w);
    let e = bad(c.run(c.provider.pull_requests().review(
        &repo(),
        1,
        &review_spec(
            HostedReviewEvent::Approve,
            "LGTM",
            vec![line_comment("a", 1, HostedDiffSide::Right, "x")],
        ),
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(detail_bool(&e, "partial"), Some(true));
    assert_eq!(detail_i64(&e, "commentsPosted"), Some(2));
    assert_eq!(detail_i64(&e, "commentsRolledBack"), Some(2));
    assert_eq!(w.world().comments.get("acme/app#1"), Some(&Vec::new()));
}

#[test]
fn rolls_back_when_a_later_comment_fails() {
    let w = world();
    w.add_pull("acme/app");
    let c = connect(&w);
    w.world().comment_failures = 1;
    // The summary comment fails, inline ones succeed.
    w.world().fail_inline = false;
    let e = bad(c.run(c.provider.pull_requests().review(
        &repo(),
        1,
        &review_spec(
            HostedReviewEvent::Comment,
            "LGTM",
            vec![line_comment("a", 1, HostedDiffSide::Right, "x")],
        ),
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(detail_bool(&e, "partial"), Some(true));
    assert_eq!(detail_i64(&e, "commentsPosted"), Some(1));
    assert_eq!(detail_i64(&e, "commentsRolledBack"), Some(1));
    assert_eq!(w.world().comments.get("acme/app#1"), Some(&Vec::new()));
}

#[test]
fn cleans_up_even_when_the_caller_cancelled() {
    let w = world();
    w.add_pull("acme/app");
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    w.on_request(move |r, _| {
        if r.path.ends_with("/approve") {
            trigger.cancel();
            return Some(json_response(500, &json!({})));
        }
        None
    });
    let c = connect(&w);
    let e = bad(c.run(c.provider.pull_requests().review(
        &repo(),
        1,
        &review_spec(HostedReviewEvent::Approve, "LGTM", Vec::new()),
        &cancel_opts(&cancel),
    )));
    assert_eq!(detail_i64(&e, "commentsRolledBack"), Some(1));
}

#[test]
fn validates_the_review_before_sending_anything() {
    let w = world();
    let c = connect(&w);
    let review = |spec: HostedReviewSpec| {
        c.run(
            c.provider
                .pull_requests()
                .review(&repo(), 1, &spec, &none()),
        )
    };
    assert_eq!(
        code(&review(review_spec(
            HostedReviewEvent::Comment,
            " ",
            Vec::new()
        ))),
        "InvalidArgument"
    );
    // TS also tried lines -1, 1.5 and NaN, which a `u32` cannot hold.
    assert_eq!(
        code(&review(review_spec(
            HostedReviewEvent::Comment,
            "LGTM",
            vec![line_comment("a", 0, HostedDiffSide::Right, "x")],
        ))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&review(review_spec(
            HostedReviewEvent::Comment,
            "LGTM",
            vec![line_comment("", 1, HostedDiffSide::Right, "x")],
        ))),
        "InvalidArgument"
    );
    assert_eq!(w.log().len(), 0);
}

#[test]
fn a_review_of_a_missing_pull_request_is_not_found() {
    let c = connect(&world());
    assert_eq!(
        code(&c.run(c.provider.pull_requests().review(
            &repo(),
            5,
            &review_spec(HostedReviewEvent::Comment, "LGTM", Vec::new()),
            &none(),
        ))),
        "NotFound"
    );
}

// ---------------------------------------------------------------------------------------------
// issues
// ---------------------------------------------------------------------------------------------

fn user_of(u: &FakeUser) -> Value {
    json!({ "nickname": u.nickname, "account_id": u.account_id })
}

#[test]
fn maps_issues_and_their_states() {
    let w = world();
    w.add_issue_with(
        "acme/app",
        json!({ "state": "on hold", "assignee": { "nickname": "bob" } }),
    );
    w.add_issue_with("acme/app", json!({ "state": "wontfix" }));
    let c = connect(&w);
    let one = val(c.run(c.provider.issues().get(&repo(), 1, &none())));
    assert_eq!(one.number, 1);
    assert_eq!(one.key, "#1");
    assert_eq!(one.state, HostedIssueState::Open);
    assert_eq!(one.body, "issue body");
    assert_eq!(
        one.assignees
            .iter()
            .map(|a| a.login.as_str())
            .collect::<Vec<_>>(),
        ["bob"]
    );
    assert_eq!(one.labels.len(), 0);
    assert_eq!(one.web_url, "https://bitbucket.org/acme/app/issues/1");
    assert_eq!(
        val(c.run(c.provider.issues().get(&repo(), 2, &none()))).state,
        HostedIssueState::Closed
    );
}

#[test]
fn filters_by_state_author_assignee_and_search() {
    let w = world();
    w.add_issue_with(
        "acme/app",
        json!({ "state": "new", "title": "crash on start" }),
    );
    w.add_issue_with("acme/app", json!({ "state": "resolved", "title": "typo" }));
    let c = connect(&w);
    let list = |query: &HostedIssueQuery| c.run(c.provider.issues().list(&repo(), query, &none()));
    let numbers = |query: &HostedIssueQuery| {
        val(list(query))
            .items
            .iter()
            .map(|i| i.number)
            .collect::<Vec<_>>()
    };
    assert_eq!(numbers(&issue_query()), [1]);
    let closed = HostedIssueQuery {
        state: Some(HostedIssueStateFilter::Closed),
        ..issue_query()
    };
    assert_eq!(numbers(&closed), [2]);
    let all = HostedIssueQuery {
        state: Some(HostedIssueStateFilter::All),
        ..issue_query()
    };
    assert_eq!(numbers(&all).len(), 2);
    let search = HostedIssueQuery {
        search: Some("crash".into()),
        ..all.clone()
    };
    assert_eq!(numbers(&search).len(), 1);
    let people = HostedIssueQuery {
        author: Some("a\"".into()),
        assignee: Some("b".into()),
        ..all
    };
    let _ = list(&people);
    assert_eq!(
        w.last().query_get("q"),
        Some(r#"assignee.nickname = "b" AND reporter.nickname = "a\"""#)
    );
    let labels = HostedIssueQuery {
        labels: vec!["x".into()],
        ..issue_query()
    };
    assert_eq!(code(&list(&labels)), "Unsupported");
}

#[test]
fn a_repository_without_a_tracker_is_unsupported_feature_issues() {
    let w = world();
    w.world().tracker_enabled = false;
    let c = connect(&w);
    let e = bad(c.run(c.provider.issues().list(&repo(), &issue_query(), &none())));
    assert_eq!(e.code(), ErrorCode::Unsupported);
    assert_eq!(detail_str(&e, "feature"), Some("issues"));
}

#[test]
fn creates_with_one_assignee_and_rejects_what_bitbucket_cannot_represent() {
    let w = world();
    let c = connect(&w);
    let create = |spec: &HostedIssueSpec| c.run(c.provider.issues().create(&repo(), spec, &none()));
    let i = val(create(&HostedIssueSpec {
        title: "T".into(),
        body: "B".into(),
        labels: Vec::new(),
        assignees: vec!["bob".into()],
    }));
    assert_eq!(i.assignees[0].login, "bob");
    assert_eq!(
        w.last().body,
        Some(json!({
            "title": "T",
            "content": { "raw": "B" },
            "assignee": { "account_id": bob().account_id },
        }))
    );
    assert_eq!(
        code(&create(&HostedIssueSpec {
            title: "T".into(),
            labels: vec!["x".into()],
            ..HostedIssueSpec::default()
        })),
        "Unsupported"
    );
    let many = bad(create(&HostedIssueSpec {
        title: "T".into(),
        assignees: vec!["a".into(), "b".into()],
        ..HostedIssueSpec::default()
    }));
    assert_eq!(detail_str(&many, "feature"), Some("multipleAssignees"));
    assert_eq!(
        code(&create(&HostedIssueSpec::default())),
        "InvalidArgument"
    );
}

#[test]
fn updates_fields_closed_means_resolved_open_means_open_empty_patch_only_reads() {
    let w = world();
    w.add_issue_with("acme/app", json!({ "assignee": user_of(&bob()) }));
    let c = connect(&w);
    let update = |n: u64, patch: &HostedIssuePatch| {
        c.run(c.provider.issues().update(&repo(), n, patch, &none()))
    };
    let closed = val(update(
        1,
        &HostedIssuePatch {
            state: Some(HostedIssueState::Closed),
            title: Some("New".into()),
            body: Some("b2".into()),
            ..HostedIssuePatch::default()
        },
    ));
    assert_eq!(closed.state, HostedIssueState::Closed);
    assert_eq!(closed.title, "New");
    assert_eq!(closed.body, "b2");
    assert_eq!(
        w.last().body,
        Some(json!({ "title": "New", "content": { "raw": "b2" }, "state": "resolved" }))
    );
    let open = HostedIssuePatch {
        state: Some(HostedIssueState::Open),
        ..HostedIssuePatch::default()
    };
    assert_eq!(val(update(1, &open)).state, HostedIssueState::Open);
    let unassign = HostedIssuePatch {
        assignees: Some(Vec::new()),
        ..HostedIssuePatch::default()
    };
    assert_eq!(val(update(1, &unassign)).assignees.len(), 0);
    let n = w.log().len();
    val(update(1, &HostedIssuePatch::default()));
    let methods: Vec<String> = w.log()[n..].iter().map(|r| r.method.clone()).collect();
    assert_eq!(methods, ["GET"]);
    let blank = HostedIssuePatch {
        title: Some(" ".into()),
        ..HostedIssuePatch::default()
    };
    assert_eq!(code(&update(1, &blank)), "InvalidArgument");
    let labels = HostedIssuePatch {
        labels: Some(vec!["x".into()]),
        ..HostedIssuePatch::default()
    };
    assert_eq!(code(&update(1, &labels)), "Unsupported");
    let title = HostedIssuePatch {
        title: Some("x".into()),
        ..HostedIssuePatch::default()
    };
    assert_eq!(code(&update(99, &title)), "NotFound");
    assert_eq!(
        code(&c.run(c.provider.issues().get(&repo(), 0, &none()))),
        "InvalidArgument"
    );
}

// ---------------------------------------------------------------------------------------------
// CI status
// ---------------------------------------------------------------------------------------------

fn ci(key: &str, state: &str, at: &str, extra: Value) -> Value {
    let mut s = json!({
        "key": key,
        "name": key,
        "state": state,
        "url": format!("https://ci.example/{key}"),
        "updated_on": at,
    });
    if let (Some(s), Value::Object(extra)) = (s.as_object_mut(), extra) {
        s.extend(extra);
    }
    s
}

#[test]
fn combines_the_latest_status_per_key_with_failure_error_pending_success() {
    let w = world();
    let sha = full_sha("c");
    let key = format!("acme/app#{sha}");
    w.world().statuses.insert(
        key.clone(),
        vec![
            ci("build", "FAILED", "2024-01-01T00:00:00Z", json!({})),
            ci(
                "build",
                "SUCCESSFUL",
                "2024-01-02T00:00:00Z",
                json!({ "description": "ok now" }),
            ),
            ci("lint", "INPROGRESS", "2024-01-01T00:00:00Z", json!({})),
        ],
    );
    let c = connect(&w);
    let status_of = || val(c.run(c.provider.ci_status(&repo(), &sha, &none())));
    let s = status_of();
    assert_eq!(s.state, gitaverse_ports::HostedCiState::Pending);
    assert_eq!(
        serde_json::to_value(&s.checks).unwrap(),
        json!([
            { "name": "build", "state": "success", "url": "https://ci.example/build", "description": "ok now" },
            { "name": "lint", "state": "pending", "url": "https://ci.example/lint" },
        ])
    );
    assert_eq!(
        s.url.as_deref(),
        Some(format!("https://bitbucket.org/acme/app/commits/{sha}").as_str())
    );
    w.world().statuses.insert(
        key.clone(),
        vec![
            ci("a", "STOPPED", "2024-01-01T00:00:00Z", json!({})),
            ci("b", "FAILED", "2024-01-01T00:00:00Z", json!({})),
        ],
    );
    assert_eq!(status_of().state, gitaverse_ports::HostedCiState::Failure);
    w.world().statuses.insert(
        key.clone(),
        vec![
            ci("a", "STOPPED", "2024-01-01T00:00:00Z", json!({})),
            ci("b", "INPROGRESS", "2024-01-01T00:00:00Z", json!({})),
        ],
    );
    assert_eq!(status_of().state, gitaverse_ports::HostedCiState::Error);
    w.world().statuses.insert(
        key,
        vec![ci("a", "WEIRD", "2024-01-01T00:00:00Z", json!({}))],
    );
    assert_eq!(status_of().state, gitaverse_ports::HostedCiState::Error);
}

#[test]
fn no_statuses_is_none() {
    let c = connect(&world());
    assert_eq!(
        val(c.run(c.provider.ci_status(&repo(), &full_sha("x"), &none()))).state,
        gitaverse_ports::HostedCiState::None
    );
}

#[test]
fn resolves_a_branch_name_including_names_with_slashes() {
    let w = world();
    w.world()
        .branches
        .insert("acme/app#feature/x y".into(), full_sha("feat"));
    w.world().statuses.insert(
        format!("acme/app#{}", full_sha("feat")),
        vec![ci("ci", "SUCCESSFUL", "2024-01-01T00:00:00Z", json!({}))],
    );
    let c = connect(&w);
    let status_of = |reference: &str| c.run(c.provider.ci_status(&repo(), reference, &none()));
    let s = val(status_of("refs/heads/feature/x y"));
    assert_eq!(s.sha, full_sha("feat"));
    assert_eq!(s.state, gitaverse_ports::HostedCiState::Success);
    assert_eq!(code(&status_of("nope")), "NotFound");
    assert_eq!(code(&status_of("a/../b")), "InvalidArgument");
    assert_eq!(code(&status_of("")), "InvalidArgument");
}

#[test]
fn reads_every_page_of_statuses() {
    let w = world();
    let sha = full_sha("many");
    w.world().statuses.insert(
        format!("acme/app#{sha}"),
        (0..230)
            .map(|i| {
                ci(
                    &format!("job{i}"),
                    "SUCCESSFUL",
                    "2024-01-01T00:00:00Z",
                    json!({}),
                )
            })
            .collect(),
    );
    let c = connect(&w);
    assert_eq!(
        val(c.run(c.provider.ci_status(&repo(), &sha, &none())))
            .checks
            .len(),
        230
    );
}

// ---------------------------------------------------------------------------------------------
// templates and SSH keys
// ---------------------------------------------------------------------------------------------

#[test]
fn has_no_templates_but_still_validates_the_repository() {
    let c = connect(&world());
    assert_eq!(val(c.run(c.provider.templates(&repo(), &none()))).len(), 0);
    let dots = HostedRepoId {
        owner: "..".into(),
        ..repo()
    };
    assert_eq!(
        code(&c.run(c.provider.templates(&dots, &none()))),
        "InvalidArgument"
    );
}

#[test]
fn uploads_a_key_through_the_account_id() {
    let w = world();
    let c = connect(&w);
    let k = val(c.run(c.provider.upload_ssh_key(
        " laptop ",
        " ssh-ed25519 AAAAC3Nza comment here \n",
        &none(),
    )));
    assert_eq!(k.id, "{key-1}");
    assert_eq!(k.title, "laptop");
    let post = w.last();
    assert_eq!(
        post.path,
        format!(
            "/2.0/users/{}/ssh-keys",
            encode_uri_component(&ann().account_id)
        )
    );
    assert_eq!(
        post.body,
        Some(json!({ "key": "ssh-ed25519 AAAAC3Nza comment here", "label": "laptop" }))
    );
    let dup = bad(c.run(c.provider.upload_ssh_key(
        "again",
        "ssh-ed25519 AAAAC3Nza comment here",
        &none(),
    )));
    assert_eq!(dup.code(), ErrorCode::PreconditionFailed);
}

/// TS `it.each` `rejects a %s key and a bad title` (6 rows).
#[test]
fn rejects_a_malformed_key_and_a_bad_title() {
    let rows = [
        ("empty", ""),
        ("two lines", "ssh-ed25519 AAAA\nssh-rsa BBBB"),
        ("private key", "-----BEGIN OPENSSH PRIVATE KEY-----"),
        ("unknown type", "ssh-foo AAAA"),
        ("no data", "ssh-ed25519"),
        ("bad base64", "ssh-ed25519 AA$$"),
    ];
    for (label, key) in rows {
        let w = world();
        let c = connect(&w);
        let upload = |title: &str, key: &str| c.run(c.provider.upload_ssh_key(title, key, &none()));
        assert_eq!(code(&upload("t", key)), "InvalidArgument", "{label}");
        assert_eq!(code(&upload("", "ssh-ed25519 AAAA")), "InvalidArgument");
        assert_eq!(code(&upload("a\nb", "ssh-ed25519 AAAA")), "InvalidArgument");
        assert_eq!(w.log().len(), 0, "{label}");
    }
}

// ---------------------------------------------------------------------------------------------
// request hygiene
// ---------------------------------------------------------------------------------------------

#[test]
fn every_request_stays_on_the_api_origin_with_the_expected_headers() {
    let w = world();
    w.add_pull("acme/app");
    w.add_issue("acme/app");
    let c = connect(&w);
    c.run(c.provider.pull_requests().get(&repo(), 1, &none()))
        .unwrap();
    c.run(c.provider.issues().list(&repo(), &issue_query(), &none()))
        .unwrap();
    c.run(c.provider.repos(&repo_query(), &none())).unwrap();
    let reqs = c.http.requests();
    assert!(reqs.len() > 2);
    for r in reqs {
        assert!(
            r.url.starts_with("https://api.bitbucket.org/2.0/"),
            "{}",
            r.url
        );
        assert!(!r.follow_redirects);
        assert_eq!(
            r.headers.get("accept"),
            Some(&gitaverse_ports::HeaderValue::from("application/json"))
        );
        assert_eq!(
            r.headers.get("user-agent"),
            Some(&gitaverse_ports::HeaderValue::from("gitaverse"))
        );
    }
}

#[test]
fn honours_a_custom_base_url() {
    let w = world();
    w.on_request(|r, _| {
        (r.path == "/v2/user").then(|| json_response(200, &json!({ "nickname": "ann" })))
    });
    let c = connect_with(
        &w,
        Some(token(&ann(), TokenKind::App)),
        &ConnectOptions {
            base_url: Some("https://proxy.example/v2/".into()),
            ..ConnectOptions::default()
        },
    );
    assert_eq!(val(c.run(c.provider.current_user(&none()))).login, "ann");
    assert_eq!(c.http.requests()[0].url, "https://proxy.example/v2/user");
}

/// Records the call options the provider passes to the HTTP client.
struct SpyHttp {
    inner: Arc<dyn HttpClientPort>,
    seen: Mutex<Vec<(Option<Duration>, Option<Priority>)>>,
}

impl HttpClientPort for SpyHttp {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        self.seen
            .lock()
            .unwrap()
            .push((opts.timeout, opts.priority));
        self.inner.request(request, opts)
    }
}

#[test]
fn passes_call_options_timeout_priority_to_the_http_client() {
    let w = world();
    let base = connect(&w);
    let spy = Arc::new(SpyHttp {
        inner: Arc::clone(&base.http) as Arc<dyn HttpClientPort>,
        seen: Mutex::new(Vec::new()),
    });
    let clock = InstantClock::new();
    let provider = create(
        Arc::clone(&spy) as Arc<dyn HttpClientPort>,
        Arc::new(clock.clone()),
        Arc::new(StaticToken(Some(token(&ann(), TokenKind::App)))),
        &ConnectOptions::default(),
    );
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(1234)),
        priority: Some(Priority::Visible),
        ..CallOptions::default()
    };
    val(run(&clock, provider.current_user(&opts)));
    assert_eq!(
        spy.seen.lock().unwrap()[0],
        (Some(Duration::from_millis(1234)), Some(Priority::Visible))
    );
}
