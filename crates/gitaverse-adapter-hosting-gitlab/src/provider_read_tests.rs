//! Port of `provider.read.test.ts`: users, repositories, merge request reads, diffs, issues, CI
//! and templates.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{
    HostedAffiliation, HostedCiState, HostedIssueQuery, HostedIssueStateFilter, HostedPageQuery,
    HostedPrQuery, HostedPrStateFilter, HostedRepoId, HostedRepoQuery, HostedReviewState,
    HttpMethod,
};
use gitaverse_testing::{FakeHttpResponse, HttpRouteAnswer};
use serde_json::{Value, json};

use crate::test_harness::{
    Harness, Opts, PROJECT_API, code, detail_int, detail_str, error, harness, harness_with, json,
    json_text, payload, payload_text, repo_id, run, value, with,
};

const SHA: &str = "b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3";

fn none() -> CallOptions {
    CallOptions::default()
}

fn with_mr(h: &Harness) {
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests/7"),
        json_text(200, &payload_text("mr-open")),
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests/7/approvals"),
        json(200, &json!({ "approved_by": [], "approvals_left": 1 })),
    );
}

fn page(cursor: Option<&str>, per_page: Option<u32>) -> HostedPageQuery {
    HostedPageQuery {
        cursor: cursor.map(str::to_owned),
        per_page,
    }
}

fn repo_with(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        owner: owner.to_owned(),
        name: name.to_owned(),
        ..repo_id()
    }
}

fn path_of(seen: &str) -> &str {
    seen.split('?').next().unwrap()
}

// --- currentUser and repositories -----------------------------------------------------------------

#[test]
fn maps_the_user() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        "user",
        json_text(200, &payload_text("user")),
    );
    assert_eq!(value(run(h.provider.current_user(&none()))).login, "ann");
    h.route(HttpMethod::Get, "user", json(200, &json!({ "nope": 1 })));
    assert_eq!(code(&run(h.provider.current_user(&none()))), "ParseError");
    h.route(
        HttpMethod::Get,
        "user",
        json(401, &json!({ "message": "401 Unauthorized" })),
    );
    assert_eq!(code(&run(h.provider.current_user(&none()))), "AuthFailed");
}

#[test]
fn repo_maps_a_nested_group_project_and_errors() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        PROJECT_API,
        json_text(200, &payload_text("project")),
    );
    let r = value(run(h.provider.repo(&repo_id(), &none())));
    assert_eq!(r.id, repo_id());
    assert_eq!(
        h.requests()[0].url,
        "https://gitlab.com/api/v4/projects/acme%2Fplatform%2Fapp"
    );
    h.route(
        HttpMethod::Get,
        PROJECT_API,
        json(404, &json!({ "message": "404 Project Not Found" })),
    );
    assert_eq!(code(&run(h.provider.repo(&repo_id(), &none()))), "NotFound");
    h.route(HttpMethod::Get, PROJECT_API, json(200, &json!([])));
    assert_eq!(
        code(&run(h.provider.repo(&repo_id(), &none()))),
        "ParseError"
    );
    assert_eq!(
        code(&run(h
            .provider
            .repo(&repo_with("acme/platform", ".."), &none()))),
        "InvalidArgument"
    );
}

#[test]
fn repos_lists_owned_mine_and_member_projects_with_paging() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        "projects",
        json(200, &json!([payload("project")])).header("x-next-page", "2"),
    );
    let mine = value(run(h.provider.repos(
        &HostedRepoQuery {
            affiliation: Some(HostedAffiliation::Mine),
            page: page(None, Some(50)),
            search: Some("ap p".to_owned()),
            ..HostedRepoQuery::default()
        },
        &none(),
    )));
    assert_eq!(mine.items.len(), 1);
    assert_eq!(mine.next_cursor.as_deref(), Some("p2"));
    let q = h.query_of(0);
    assert_eq!(q["owned"], "true");
    assert_eq!(q["per_page"], "50");
    assert_eq!(q["search"], "ap p");
    let _ = run(h.provider.repos(
        &HostedRepoQuery {
            affiliation: Some(HostedAffiliation::Member),
            page: page(Some("p2"), None),
            ..HostedRepoQuery::default()
        },
        &none(),
    ));
    let member = h.query_of(1);
    assert_eq!(member["membership"], "true");
    assert_eq!(member["page"], "2");
    assert!(!member.contains_key("owned"));
}

#[test]
fn repos_for_an_owner_uses_the_group_then_falls_back_to_the_user() {
    let by_owner = |owner: &str| HostedRepoQuery {
        owner: Some(owner.to_owned()),
        ..HostedRepoQuery::default()
    };
    let h = harness();
    h.route(
        HttpMethod::Get,
        "groups/acme%2Fplatform/projects",
        json(200, &json!([payload("project")])),
    );
    let r = value(run(h.provider.repos(&by_owner("acme/platform"), &none())));
    assert_eq!(r.next_cursor, None);
    assert_eq!(h.query_of(0)["include_subgroups"], "true");

    let u = harness();
    u.route(
        HttpMethod::Get,
        "groups/ann/projects",
        json(404, &json!({})),
    );
    u.route(
        HttpMethod::Get,
        "users/ann/projects",
        json(200, &json!([payload("project-fork")])),
    );
    assert!(value(run(u.provider.repos(&by_owner("ann"), &none()))).items[0].fork);
    let paths: Vec<String> = u.seen().iter().map(|s| path_of(s).to_owned()).collect();
    assert_eq!(paths, ["GET groups/ann/projects", "GET users/ann/projects"]);

    let f = harness();
    f.route(
        HttpMethod::Get,
        "groups/ann/projects",
        json(500, &json!({})),
    );
    assert_eq!(
        code(&run(f.provider.repos(&by_owner("ann"), &none()))),
        "Io"
    );
    assert_eq!(
        code(&run(f.provider.repos(&by_owner("../x"), &none()))),
        "InvalidArgument"
    );
}

#[test]
fn repos_rejects_a_foreign_cursor_and_a_malformed_list() {
    let h = harness();
    assert_eq!(
        code(&run(h.provider.repos(
            &HostedRepoQuery {
                page: page(Some("zzz"), None),
                ..HostedRepoQuery::default()
            },
            &none()
        ))),
        "InvalidArgument"
    );
    h.route(
        HttpMethod::Get,
        "projects",
        json(200, &json!({ "not": "a list" })),
    );
    assert_eq!(
        code(&run(h.provider.repos(&HostedRepoQuery::default(), &none()))),
        "ParseError"
    );
    assert_eq!(h.requests().len(), 1);
}

#[test]
fn forks_list_pages_through_forks() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/forks"),
        json(200, &json!([payload("project-fork")])),
    );
    let forks = h.provider.forks();
    let p = value(run(forks.list(&repo_id(), &page(None, Some(5)), &none())));
    assert_eq!(p.items[0].parent, Some(repo_id()));
    assert_eq!(
        code(&run(forks.list(
            &repo_id(),
            &page(Some("x"), None),
            &none()
        ))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(forks.list(
            &repo_with("", "app"),
            &page(None, None),
            &none()
        ))),
        "InvalidArgument"
    );
}

// --- merge requests -------------------------------------------------------------------------------

#[test]
fn list_maps_merge_requests_resolves_fork_sources_once_and_passes_filters() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests"),
        json(
            200,
            &json!([
                payload("mr-open"),
                payload("mr-fork-draft"),
                with("mr-fork-draft", &[("iid", json!(9))])
            ]),
        )
        .header("x-next-page", "3"),
    );
    h.route(
        HttpMethod::Get,
        "projects/77",
        json_text(200, &payload_text("project-fork")),
    );
    let p = value(run(h.provider.pull_requests().list(
        &repo_id(),
        &HostedPrQuery {
            state: Some(HostedPrStateFilter::All),
            author: Some("ann".to_owned()),
            assignee: Some("bob".to_owned()),
            reviewer: Some("cy".to_owned()),
            head: Some("bob:typo".to_owned()),
            base: Some("main".to_owned()),
            search: Some("fix".to_owned()),
            page: page(Some("p2"), Some(10)),
        },
        &none(),
    )));
    let numbers: Vec<u64> = p.items.iter().map(|x| x.number).collect();
    assert_eq!(numbers, [7, 8, 9]);
    assert_eq!(p.next_cursor.as_deref(), Some("p3"));
    assert_eq!(p.items[1].head.repo.as_ref().unwrap().owner, "bob");
    assert_eq!(
        h.seen()
            .iter()
            .filter(|s| s.starts_with("GET projects/77"))
            .count(),
        1
    );
    let q = h.query_of(0);
    for (k, v) in [
        ("state", "all"),
        ("author_username", "ann"),
        ("assignee_username", "bob"),
        ("reviewer_username", "cy"),
        ("source_branch", "typo"),
        ("target_branch", "main"),
        ("search", "fix"),
        ("per_page", "10"),
        ("page", "2"),
    ] {
        assert_eq!(q[k], v, "{k}");
    }
}

#[test]
fn list_defaults_to_open_merge_requests_and_maps_state_filters() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests"),
        json(200, &json!([])),
    );
    let pulls = h.provider.pull_requests();
    let list = |state: Option<HostedPrStateFilter>, head: Option<&str>| {
        let query = HostedPrQuery {
            state,
            head: head.map(str::to_owned),
            ..HostedPrQuery::default()
        };
        value(run(pulls.list(&repo_id(), &query, &none())));
    };
    list(None, None);
    list(Some(HostedPrStateFilter::Closed), None);
    list(Some(HostedPrStateFilter::Merged), Some("plain"));
    let states: Vec<String> = (0..3).map(|i| h.query_of(i)["state"].clone()).collect();
    assert_eq!(states, ["opened", "closed", "merged"]);
    assert_eq!(h.query_of(2)["source_branch"], "plain");
}

#[test]
fn a_deleted_or_private_fork_leaves_head_repo_null_other_failures_propagate() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests"),
        json(200, &json!([payload("mr-fork-draft")])),
    );
    h.route(HttpMethod::Get, "projects/77", json(404, &json!({})));
    let q = HostedPrQuery::default();
    let pr = value(run(h.provider.pull_requests().list(
        &repo_id(),
        &q,
        &none(),
    )))
    .items
    .remove(0);
    assert_eq!(pr.head.repo, None);
    // The negative answer is cached for five minutes.
    h.clock.advance(Duration::from_mins(6));
    h.route(HttpMethod::Get, "projects/77", json(500, &json!({})));
    assert_eq!(
        code(&run(h.provider.pull_requests().list(
            &repo_id(),
            &q,
            &none()
        ))),
        "Io"
    );
}

#[test]
fn caches_fork_lookups_and_caps_the_number_of_lookups_per_page() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests"),
        json(200, &json!([payload("mr-fork-draft")])),
    );
    h.route(
        HttpMethod::Get,
        "projects/77",
        json_text(200, &payload_text("project-fork")),
    );
    let q = HostedPrQuery::default();
    let lookups = |h: &Harness| h.seen().iter().filter(|s| *s == "GET projects/77").count();
    value(run(h.provider.pull_requests().list(
        &repo_id(),
        &q,
        &none(),
    )));
    value(run(h.provider.pull_requests().list(
        &repo_id(),
        &q,
        &none(),
    )));
    assert_eq!(lookups(&h), 1);
    h.clock.advance(Duration::from_mins(6));
    value(run(h.provider.pull_requests().list(
        &repo_id(),
        &q,
        &none(),
    )));
    assert_eq!(lookups(&h), 2);

    let many = harness();
    let mrs: Vec<Value> = (0..25)
        .map(|i| {
            with(
                "mr-fork-draft",
                &[
                    ("iid", json!(i + 1)),
                    ("source_project_id", json!(1000 + i)),
                ],
            )
        })
        .collect();
    many.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests"),
        json(200, &Value::Array(mrs)),
    );
    many.route_regex(r"/projects/\d+$", json(404, &json!({})));
    let items = value(run(many.provider.pull_requests().list(
        &repo_id(),
        &q,
        &none(),
    )))
    .items;
    assert_eq!(items.len(), 25);
    let project_lookups = many
        .seen()
        .iter()
        .filter(|s| {
            s.strip_prefix("GET projects/")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .count();
    assert_eq!(project_lookups, 20);
}

#[test]
fn list_reports_a_malformed_page() {
    let h = harness();
    let path = format!("{PROJECT_API}/merge_requests");
    let q = HostedPrQuery::default();
    h.route(HttpMethod::Get, &path, json(200, &json!({ "x": 1 })));
    assert_eq!(
        code(&run(h.provider.pull_requests().list(
            &repo_id(),
            &q,
            &none()
        ))),
        "ParseError"
    );
    h.route(HttpMethod::Get, &path, json(200, &json!([{ "iid": 1 }])));
    assert_eq!(
        code(&run(h.provider.pull_requests().list(
            &repo_id(),
            &q,
            &none()
        ))),
        "ParseError"
    );
    let bad = HostedPrQuery {
        page: page(Some("bad"), None),
        ..HostedPrQuery::default()
    };
    assert_eq!(
        code(&run(h.provider.pull_requests().list(
            &repo_id(),
            &bad,
            &none()
        ))),
        "InvalidArgument"
    );
}

#[test]
fn get_adds_the_review_state_from_approvals() {
    let h = harness();
    with_mr(&h);
    let pr = value(run(h.provider.pull_requests().get(&repo_id(), 7, &none())));
    assert_eq!(pr.review_state, HostedReviewState::ReviewRequired);
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/merge_requests/7/approvals"),
        json(
            200,
            &json!({ "approved_by": [{ "user": {} }], "approvals_left": 0 }),
        ),
    );
    assert_eq!(
        value(run(h.provider.pull_requests().get(&repo_id(), 7, &none()))).review_state,
        HostedReviewState::Approved
    );
}

#[test]
fn get_survives_a_failing_approvals_endpoint_but_not_cancellation_or_a_missing_merge_request() {
    let h = harness();
    let mr = format!("{PROJECT_API}/merge_requests");
    h.route(
        HttpMethod::Get,
        &format!("{mr}/7"),
        json_text(200, &payload_text("mr-open")),
    );
    h.route(
        HttpMethod::Get,
        &format!("{mr}/7/approvals"),
        json(403, &json!({})),
    );
    let pulls = h.provider.pull_requests();
    assert_eq!(
        value(run(pulls.get(&repo_id(), 7, &none()))).review_state,
        HostedReviewState::ReviewRequired
    );
    h.route(
        HttpMethod::Get,
        &format!("{mr}/7/approvals"),
        HttpRouteAnswer::error(ErrorCode::Timeout),
    );
    assert_eq!(code(&run(pulls.get(&repo_id(), 7, &none()))), "Timeout");
    h.route(HttpMethod::Get, &format!("{mr}/404"), json(404, &json!({})));
    assert_eq!(code(&run(pulls.get(&repo_id(), 404, &none()))), "NotFound");
    // TS also refuses 1.5, which a Rust `u64` cannot hold.
    assert_eq!(
        code(&run(pulls.get(&repo_id(), 0, &none()))),
        "InvalidArgument"
    );
    h.route(HttpMethod::Get, &format!("{mr}/5"), json(200, &json!([])));
    assert_eq!(code(&run(pulls.get(&repo_id(), 5, &none()))), "ParseError");
}

#[test]
fn get_resolves_a_fork_head() {
    let h = harness();
    let mr = format!("{PROJECT_API}/merge_requests");
    h.route(
        HttpMethod::Get,
        &format!("{mr}/8"),
        json_text(200, &payload_text("mr-fork-draft")),
    );
    h.route(
        HttpMethod::Get,
        &format!("{mr}/8/approvals"),
        json(200, &json!({})),
    );
    h.route(
        HttpMethod::Get,
        "projects/77",
        json_text(200, &payload_text("project-fork")),
    );
    let pr = value(run(h.provider.pull_requests().get(&repo_id(), 8, &none())));
    assert_eq!(
        pr.head.clone_url.as_deref(),
        Some("https://gitlab.com/bob/app.git")
    );
    assert!(pr.draft);
}

#[test]
fn clone_urls_of_same_repository_sides_follow_the_self_managed_base_url() {
    let h = harness_with(Opts {
        host: "git.corp".to_owned(),
        base_url: Some("https://git.corp/gitlab".to_owned()),
        ..Opts::default()
    });
    with_mr(&h);
    let repo = HostedRepoId {
        host: "git.corp".to_owned(),
        owner: "acme/platform".to_owned(),
        name: "app".to_owned(),
    };
    let pr = value(run(h.provider.pull_requests().get(&repo, 7, &none())));
    assert_eq!(
        pr.base.clone_url.as_deref(),
        Some("https://git.corp/gitlab/acme/platform/app.git")
    );
}

// `state filters: refuses states outside the port (no prototype lookups)` is waived: the state
// filters are Rust enums, so a state outside the port cannot be passed (PARITY.md).

// --- diff -----------------------------------------------------------------------------------------

fn diff_path() -> String {
    format!("{PROJECT_API}/merge_requests/7")
}

#[test]
fn returns_the_raw_diff() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/raw_diffs", diff_path()),
        FakeHttpResponse::status(200).body("diff --git a/x b/x\n+ü\r\n"),
    );
    assert_eq!(
        value(run(h.provider.pull_requests().diff(&repo_id(), 7, &none()))),
        "diff --git a/x b/x\n+ü\r\n"
    );
    let req = &h.requests()[0];
    assert!(crate::test_harness::headers_of(req)["accept"].contains("text/plain"));
    assert!(req.max_response_bytes.unwrap() > 16 * 1024 * 1024);
}

#[test]
fn falls_back_to_changes_on_servers_without_raw_diffs() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/raw_diffs", diff_path()),
        json(404, &json!({})),
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/changes", diff_path()),
        json_text(200, &payload_text("changes")),
    );
    let text = value(run(h.provider.pull_requests().diff(&repo_id(), 7, &none())));
    assert!(text.contains("diff --git a/src/a.ts b/src/a.ts"));
    assert!(text.starts_with("diff --git"));
}

#[test]
fn is_not_found_when_both_endpoints_are_404_and_parse_error_for_a_bad_changes() {
    let h = harness();
    let changes = format!("{}/changes", diff_path());
    h.route(
        HttpMethod::Get,
        &format!("{}/raw_diffs", diff_path()),
        json(404, &json!({})),
    );
    h.route(HttpMethod::Get, &changes, json(404, &json!({})));
    let pulls = h.provider.pull_requests();
    assert_eq!(code(&run(pulls.diff(&repo_id(), 7, &none()))), "NotFound");
    h.route(
        HttpMethod::Get,
        &changes,
        json(200, &json!({ "changes": "x" })),
    );
    assert_eq!(code(&run(pulls.diff(&repo_id(), 7, &none()))), "ParseError");
    h.route(
        HttpMethod::Get,
        &changes,
        json(200, &json!({ "changes": [1] })),
    );
    assert_eq!(code(&run(pulls.diff(&repo_id(), 7, &none()))), "ParseError");
}

#[test]
fn propagates_other_errors_and_validates_input() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/raw_diffs", diff_path()),
        json(403, &json!({})),
    );
    let pulls = h.provider.pull_requests();
    assert_eq!(code(&run(pulls.diff(&repo_id(), 7, &none()))), "AuthFailed");
    // TS `-1`: the smallest invalid Rust number is 0.
    assert_eq!(
        code(&run(pulls.diff(&repo_id(), 0, &none()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(pulls.diff(
            &repo_with("acme/platform", ""),
            7,
            &none()
        ))),
        "InvalidArgument"
    );
}

// --- issues ---------------------------------------------------------------------------------------

#[test]
fn list_maps_issues_and_filters() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/issues"),
        json(200, &json!([payload("issue")])).header("x-next-page", "2"),
    );
    let p = value(run(h.provider.issues().list(
        &repo_id(),
        &HostedIssueQuery {
            state: Some(HostedIssueStateFilter::Closed),
            assignee: Some("ann".to_owned()),
            author: Some("bob".to_owned()),
            labels: vec!["bug".to_owned(), "p1".to_owned()],
            search: Some("retry".to_owned()),
            ..HostedIssueQuery::default()
        },
        &none(),
    )));
    assert_eq!(p.items[0].key, "#3");
    assert_eq!(p.next_cursor.as_deref(), Some("p2"));
    let q = h.query_of(0);
    for (k, v) in [
        ("state", "closed"),
        ("assignee_username", "ann"),
        ("author_username", "bob"),
        ("labels", "bug,p1"),
        ("search", "retry"),
    ] {
        assert_eq!(q[k], v, "{k}");
    }
    value(run(h.provider.issues().list(
        &repo_id(),
        &HostedIssueQuery::default(),
        &none(),
    )));
    assert_eq!(h.query_of(1)["state"], "opened");
    assert!(!h.query_of(1).contains_key("labels"));
}

#[test]
fn list_validates_labels_cursor_and_payload() {
    let h = harness();
    let issues = h.provider.issues();
    let comma = HostedIssueQuery {
        labels: vec!["a,b".to_owned()],
        ..HostedIssueQuery::default()
    };
    assert_eq!(
        code(&run(issues.list(&repo_id(), &comma, &none()))),
        "InvalidArgument"
    );
    let cursor = HostedIssueQuery {
        page: page(Some("x"), None),
        ..HostedIssueQuery::default()
    };
    assert_eq!(
        code(&run(issues.list(&repo_id(), &cursor, &none()))),
        "InvalidArgument"
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/issues"),
        json(200, &json!({})),
    );
    assert_eq!(
        code(&run(issues.list(
            &repo_id(),
            &HostedIssueQuery::default(),
            &none()
        ))),
        "ParseError"
    );
}

#[test]
fn get_maps_an_issue_missing_is_not_found() {
    let h = harness();
    let issues = h.provider.issues();
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/issues/3"),
        json_text(200, &payload_text("issue")),
    );
    assert_eq!(
        value(run(issues.get(&repo_id(), 3, &none()))).title,
        "Retries missing"
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/issues/9"),
        json(404, &json!({})),
    );
    assert_eq!(code(&run(issues.get(&repo_id(), 9, &none()))), "NotFound");
    assert_eq!(
        code(&run(issues.get(&repo_id(), 0, &none()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(issues.get(&repo_with("", "app"), 1, &none()))),
        "InvalidArgument"
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/issues/4"),
        json_text(200, "null"),
    );
    assert_eq!(code(&run(issues.get(&repo_id(), 4, &none()))), "ParseError");
}

// --- ciStatus -------------------------------------------------------------------------------------

fn commit() -> String {
    format!("{PROJECT_API}/repository/commits")
}

#[test]
fn resolves_a_ref_merges_statuses_and_the_pipeline_url() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/feature%2Fretry", commit()),
        json(200, &json!({ "id": SHA })),
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/{SHA}/statuses", commit()),
        json(200, &payload("statuses")),
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/pipelines"),
        json(
            200,
            &json!([{ "id": 9, "status": "running", "web_url": "https://gitlab.com/p/-/pipelines/9" }]),
        ),
    );
    let ci = value(run(h.provider.ci_status(
        &repo_id(),
        "feature/retry",
        &none(),
    )));
    assert_eq!(ci.sha, SHA);
    assert_eq!(ci.state, HostedCiState::Pending);
    assert_eq!(
        ci.url.as_deref(),
        Some("https://gitlab.com/p/-/pipelines/9")
    );
    assert_eq!(ci.checks.len(), 4);
}

#[test]
fn pages_through_statuses_at_most_five_pages() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/{SHA}", commit()),
        json(200, &json!({ "id": SHA })),
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/{SHA}/statuses", commit()),
        json(200, &payload("statuses")).header("x-next-page", "2"),
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/pipelines"),
        json(200, &json!([])),
    );
    let ci = value(run(h.provider.ci_status(&repo_id(), SHA, &none())));
    assert_eq!(
        h.seen().iter().filter(|s| s.contains("/statuses")).count(),
        5
    );
    assert_eq!(ci.checks.len(), 20);
    assert_eq!(ci.url, None);
}

#[test]
fn tolerates_missing_pipelines_access_propagates_other_failures() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/{SHA}", commit()),
        json(200, &json!({ "id": SHA })),
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/{SHA}/statuses", commit()),
        json(200, &json!([])),
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/pipelines"),
        json(403, &json!({})),
    );
    assert_eq!(
        value(run(h.provider.ci_status(&repo_id(), SHA, &none()))).state,
        HostedCiState::None
    );
    h.route(
        HttpMethod::Get,
        &format!("{PROJECT_API}/pipelines"),
        json(500, &json!({})),
    );
    assert_eq!(
        code(&run(h.provider.ci_status(&repo_id(), SHA, &none()))),
        "Io"
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/{SHA}/statuses", commit()),
        json(403, &json!({})),
    );
    assert_eq!(
        code(&run(h.provider.ci_status(&repo_id(), SHA, &none()))),
        "AuthFailed"
    );
}

#[test]
fn validates_the_ref_and_reports_unknown_refs_and_bad_payloads() {
    let h = harness();
    assert_eq!(
        code(&run(h.provider.ci_status(&repo_id(), "  ", &none()))),
        "InvalidArgument"
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/nope", commit()),
        json(404, &json!({})),
    );
    assert_eq!(
        code(&run(h.provider.ci_status(&repo_id(), "nope", &none()))),
        "NotFound"
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/odd", commit()),
        json(200, &json!({ "id": 5 })),
    );
    assert_eq!(
        code(&run(h.provider.ci_status(&repo_id(), "odd", &none()))),
        "ParseError"
    );
    assert_eq!(
        code(&run(h.provider.ci_status(
            &repo_with("acme/platform", ""),
            "x",
            &none()
        ))),
        "InvalidArgument"
    );
}

// --- templates ------------------------------------------------------------------------------------

fn templates() -> String {
    format!("{PROJECT_API}/templates/merge_requests")
}

#[test]
fn lists_and_fetches_templates_naming_the_default_one() {
    let h = harness();
    let t = templates();
    h.route(
        HttpMethod::Get,
        &t,
        json(
            200,
            &json!([{ "key": "Default", "name": "Default" }, { "key": "Bug fix", "name": "Bug fix" }]),
        ),
    );
    h.route(
        HttpMethod::Get,
        &format!("{t}/Default"),
        json(
            200,
            &json!({ "name": "Default", "content": "## Summary\r\n" }),
        ),
    );
    h.route(
        HttpMethod::Get,
        &format!("{t}/Bug%20fix"),
        json(200, &json!({ "name": "Bug fix", "content": "Steps" })),
    );
    let out = value(run(h.provider.templates(&repo_id(), &none())));
    let pairs: Vec<(&str, &str)> = out
        .iter()
        .map(|t| (t.name.as_str(), t.body.as_str()))
        .collect();
    assert_eq!(pairs, [("default", "## Summary\r\n"), ("Bug fix", "Steps")]);
}

#[test]
fn is_empty_without_templates_skips_vanished_ones_propagates_failures() {
    let h = harness();
    let t = templates();
    h.route(HttpMethod::Get, &t, json(200, &json!([])));
    assert_eq!(
        value(run(h.provider.templates(&repo_id(), &none()))).len(),
        0
    );
    h.route(
        HttpMethod::Get,
        &t,
        json(
            200,
            &json!([{ "key": "a" }, { "name": "no key" }, { "key": "b" }]),
        ),
    );
    h.route(HttpMethod::Get, &format!("{t}/a"), json(404, &json!({})));
    h.route(
        HttpMethod::Get,
        &format!("{t}/b"),
        json(200, &json!({ "content": "B" })),
    );
    let out = value(run(h.provider.templates(&repo_id(), &none())));
    assert_eq!(out.len(), 1);
    assert_eq!((out[0].name.as_str(), out[0].body.as_str()), ("b", "B"));
    h.route(HttpMethod::Get, &format!("{t}/b"), json(500, &json!({})));
    assert_eq!(code(&run(h.provider.templates(&repo_id(), &none()))), "Io");
    h.route(
        HttpMethod::Get,
        &format!("{t}/b"),
        json(200, &json!({ "nope": true })),
    );
    assert_eq!(
        code(&run(h.provider.templates(&repo_id(), &none()))),
        "ParseError"
    );
    h.route(HttpMethod::Get, &t, json(404, &json!({})));
    assert_eq!(
        code(&run(h.provider.templates(&repo_id(), &none()))),
        "NotFound"
    );
    assert_eq!(
        code(&run(h.provider.templates(&repo_with("", "app"), &none()))),
        "InvalidArgument"
    );
}

#[test]
fn reads_at_most_20_templates() {
    let h = harness();
    let keys: Vec<Value> = (0..30).map(|i| json!({ "key": format!("t{i}") })).collect();
    h.route(
        HttpMethod::Get,
        &templates(),
        json(200, &Value::Array(keys)),
    );
    let fetched = AtomicUsize::new(0);
    h.route_regex(
        r"templates/merge_requests/t\d+$",
        HttpRouteAnswer::from_fn(move |_| {
            fetched.fetch_add(1, Ordering::SeqCst);
            json(200, &json!({ "content": "x" })).into()
        }),
    );
    assert_eq!(
        value(run(h.provider.templates(&repo_id(), &none()))).len(),
        20
    );
}

#[test]
fn error_helper_sanity_failures_carry_provider_details() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        PROJECT_API,
        json(404, &json!({ "message": "404 Project Not Found" })),
    );
    let e = error(run(h.provider.repo(&repo_id(), &none())));
    assert_eq!(detail_str(&e, "provider"), Some("gitlab"));
    assert_eq!(detail_int(&e, "status"), Some(404));
}
