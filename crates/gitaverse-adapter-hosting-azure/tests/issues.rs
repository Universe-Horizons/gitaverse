//! Port of `issues.test.ts` (the provider-level cases; the WIQL builder is tested next to the
//! code in `src/issues_tests.rs`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::collections::HashSet;

use gitaverse_ports::{
    HostedIssue, HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedIssueState,
    HostedIssueStateFilter, HostedPageQuery, HostedRepoId, HostingProviderPort,
};
use serde_json::{Value, json};
use smol::block_on;
use support::{Harness, code, make_harness, must, none, reason, repo};

fn query(state: Option<HostedIssueStateFilter>) -> HostedIssueQuery {
    HostedIssueQuery {
        state,
        ..HostedIssueQuery::default()
    }
}

fn numbers(items: &[HostedIssue]) -> Vec<u64> {
    items.iter().map(|i| i.number).collect()
}

fn spec() -> HostedIssueSpec {
    HostedIssueSpec {
        title: "New bug".into(),
        body: "Line 1\nLine <2>".into(),
        labels: vec!["bug".into(), "p1".into()],
        assignees: vec!["grace@example.com".into()],
    }
}

fn titled(title: &str) -> HostedIssueSpec {
    HostedIssueSpec {
        title: title.into(),
        ..HostedIssueSpec::default()
    }
}

fn first_body(h: &Harness, method: &str, pred: impl Fn(&str) -> bool) -> Option<Value> {
    h.azure
        .log()
        .into_iter()
        .find(|l| l.method == method && pred(&l.path))
        .and_then(|l| l.body)
}

fn first_path(h: &Harness, method: &str, pred: impl Fn(&str) -> bool) -> Option<String> {
    h.azure
        .log()
        .into_iter()
        .find(|l| l.method == method && pred(&l.path))
        .map(|l| l.path)
}

#[test]
fn lists_open_issues_of_the_project_only_newest_change_first_in_wiql_order() {
    block_on(async {
        let h = make_harness();
        let page = must(
            h.provider
                .issues()
                .list(&repo(), &query(None), &none())
                .await,
        );
        assert_eq!(numbers(&page.items), [12]);
        let first = &page.items[0];
        assert_eq!(first.key, "#12");
        assert_eq!(first.title, "Crash on start");
        assert_eq!(first.state, HostedIssueState::Open);
        assert_eq!(first.body, "It crashes\nalways & ever");
        assert_eq!(first.labels, ["bug", "urgent"]);
        assert_eq!(
            first.web_url,
            "https://dev.azure.com/acme/Web/_workitems/edit/12"
        );
        assert_eq!(h.azure.log()[0].path, "/acme/Web/_apis/wit/wiql");
    });
}

#[test]
fn supports_closed_and_all() {
    block_on(async {
        let h = make_harness();
        let closed = must(
            h.provider
                .issues()
                .list(
                    &repo(),
                    &query(Some(HostedIssueStateFilter::Closed)),
                    &none(),
                )
                .await,
        );
        assert_eq!(numbers(&closed.items), [13]);
        let all = must(
            h.provider
                .issues()
                .list(&repo(), &query(Some(HostedIssueStateFilter::All)), &none())
                .await,
        );
        let mut n = numbers(&all.items);
        n.sort_unstable();
        assert_eq!(n, [12, 13]);
    });
}

#[test]
fn filters_by_assignee_labels_and_title_text() {
    block_on(async {
        let h = make_harness();
        let count = |q: HostedIssueQuery| {
            let issues = h.provider.issues();
            async move { must(issues.list(&repo(), &q, &none()).await).items.len() }
        };
        let assignee = |a: &str| HostedIssueQuery {
            assignee: Some(a.into()),
            ..HostedIssueQuery::default()
        };
        let labels = |l: &[&str]| HostedIssueQuery {
            labels: l.iter().map(|s| (*s).to_owned()).collect(),
            ..HostedIssueQuery::default()
        };
        let search = |s: &str| HostedIssueQuery {
            search: Some(s.into()),
            ..HostedIssueQuery::default()
        };
        assert_eq!(count(assignee("grace@example.com")).await, 1);
        assert_eq!(count(assignee("nobody")).await, 0);
        assert_eq!(count(labels(&["bug", "urgent"])).await, 1);
        assert_eq!(count(labels(&["bug", "other"])).await, 0);
        assert_eq!(count(search("crash")).await, 1);
        assert_eq!(count(search("it's")).await, 0);
    });
}

#[test]
fn pages_over_the_wiql_result_fetching_details_only_for_the_page() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            for i in 0..25 {
                let item = s.make_item(
                    600 + i,
                    "Issue",
                    json!({
                        "System.Title": format!("Item {i}"),
                        "System.State": "To Do",
                        "System.StateCategory": "Proposed",
                    }),
                    "Web",
                );
                s.work_items.push(item);
            }
        }
        let paged = |cursor: Option<String>| HostedIssueQuery {
            page: HostedPageQuery {
                cursor,
                per_page: Some(10),
            },
            ..HostedIssueQuery::default()
        };
        let issues = h.provider.issues();
        let first = must(issues.list(&repo(), &paged(None), &none()).await);
        assert_eq!(first.items.len(), 10);
        assert_eq!(first.next_cursor.as_deref(), Some("skip:10"));
        let wiql = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.path.ends_with("/wiql"))
            .unwrap();
        assert_eq!(wiql.q("$top"), Some("11"));
        let batch = first_body(&h, "POST", |p| p.ends_with("/workitemsbatch")).unwrap();
        assert_eq!(batch["ids"].as_array().unwrap().len(), 10);
        let second = must(
            issues
                .list(&repo(), &paged(first.next_cursor.clone()), &none())
                .await,
        );
        let third = must(
            issues
                .list(&repo(), &paged(second.next_cursor.clone()), &none())
                .await,
        );
        assert_eq!(third.next_cursor, None);
        let all: Vec<u64> = [first.items, second.items, third.items]
            .concat()
            .iter()
            .map(|i| i.number)
            .collect();
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
        assert_eq!(all.len(), 26);
    });
}

#[test]
fn keeps_the_wiql_order_even_if_the_batch_api_returns_another_one_and_drops_vanished_items() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, p| m == "POST" && p.ends_with("/wiql"),
            200,
            r#"{"workItems":[{"id":13},{"id":12},{"id":999}]}"#,
            true,
        );
        let page = must(
            h.provider
                .issues()
                .list(&repo(), &query(Some(HostedIssueStateFilter::All)), &none())
                .await,
        );
        assert_eq!(numbers(&page.items), [13, 12]);
    });
}

#[test]
fn batches_in_chunks_of_200() {
    block_on(async {
        let h = make_harness();
        let ids: Vec<Value> = (1..=100).map(|i| json!({ "id": i })).collect();
        let body = json!({ "workItems": ids }).to_string();
        h.azure
            .inject_status(|m, p| m == "POST" && p.ends_with("/wiql"), 200, &body, true);
        let q = HostedIssueQuery {
            page: HostedPageQuery {
                cursor: None,
                per_page: Some(100),
            },
            ..HostedIssueQuery::default()
        };
        must(h.provider.issues().list(&repo(), &q, &none()).await);
        assert_eq!(h.azure.count("POST", |p| p.ends_with("workitemsbatch")), 1);
    });
}

#[test]
fn validates_the_cursor_and_the_owner() {
    block_on(async {
        let h = make_harness();
        let bad_cursor = HostedIssueQuery {
            page: HostedPageQuery {
                cursor: Some("x".into()),
                per_page: None,
            },
            ..HostedIssueQuery::default()
        };
        assert_eq!(
            code(
                &h.provider
                    .issues()
                    .list(&repo(), &bad_cursor, &none())
                    .await
            ),
            "InvalidArgument"
        );
        let bad_owner = HostedRepoId {
            owner: "acme".into(),
            ..repo()
        };
        assert_eq!(
            code(
                &h.provider
                    .issues()
                    .list(&bad_owner, &query(None), &none())
                    .await
            ),
            "InvalidArgument"
        );
    });
}

#[test]
fn does_not_repeat_a_failed_query_body_twice_more_than_the_retry_budget() {
    block_on(async {
        let h = make_harness();
        h.azure
            .inject_status(|m, p| m == "POST" && p.ends_with("/wiql"), 503, "{}", true);
        // The read-only POST is retried and then succeeds.
        must(
            h.provider
                .issues()
                .list(&repo(), &query(None), &none())
                .await,
        );
        assert_eq!(h.azure.count("POST", |p| p.ends_with("wiql")), 2);
    });
}

#[test]
fn maps_a_work_item() {
    block_on(async {
        let h = make_harness();
        let issue = must(h.provider.issues().get(&repo(), 12, &none()).await);
        assert_eq!(issue.number, 12);
        assert_eq!(issue.state, HostedIssueState::Open);
        assert_eq!(issue.author.login, "ada@example.com");
        assert_eq!(issue.assignees.len(), 1);
        assert_eq!(issue.assignees[0].login, "grace@example.com");
        assert!(issue.created_at > 0);
    });
}

#[test]
fn hides_work_items_of_other_projects_and_unknown_ones() {
    block_on(async {
        let h = make_harness();
        let issues = h.provider.issues();
        assert_eq!(code(&issues.get(&repo(), 14, &none()).await), "NotFound");
        assert_eq!(
            code(&issues.get(&repo(), 999_999, &none()).await),
            "NotFound"
        );
        // TS also refuses -1 and 1.2, which a `u64` cannot hold.
        assert_eq!(
            code(&issues.get(&repo(), 0, &none()).await),
            "InvalidArgument"
        );
    });
}

#[test]
fn creates_a_work_item_of_the_discovered_type_with_json_patch() {
    block_on(async {
        let h = make_harness();
        let issue = must(h.provider.issues().create(&repo(), &spec(), &none()).await);
        assert_eq!(issue.title, "New bug");
        assert_eq!(issue.body, "Line 1\nLine <2>");
        assert_eq!(issue.labels, ["bug", "p1"]);
        assert_eq!(issue.state, HostedIssueState::Open);
        let post = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.method == "POST" && l.path.contains("/workitems/"))
            .unwrap();
        assert_eq!(post.path, "/acme/Web/_apis/wit/workitems/$Issue");
        assert_eq!(
            post.header("content-type"),
            Some("application/json-patch+json")
        );
        assert_eq!(
            post.body,
            Some(json!([
                { "op": "add", "path": "/fields/System.Title", "value": "New bug" },
                { "op": "add", "path": "/fields/System.Description", "value": "<div>Line 1<br>Line &lt;2&gt;</div>" },
                { "op": "add", "path": "/fields/System.Tags", "value": "bug; p1" },
                { "op": "add", "path": "/fields/System.AssignedTo", "value": "grace@example.com" },
            ]))
        );
    });
}

#[test]
fn omits_empty_optional_fields_and_caches_the_discovered_type() {
    block_on(async {
        let h = make_harness();
        must(
            h.provider
                .issues()
                .create(&repo(), &titled("A"), &none())
                .await,
        );
        must(
            h.provider
                .issues()
                .create(&repo(), &titled("B"), &none())
                .await,
        );
        assert_eq!(
            first_body(&h, "POST", |p| p.contains("/workitems/")),
            Some(json!([{ "op": "add", "path": "/fields/System.Title", "value": "A" }]))
        );
        assert_eq!(h.azure.count("GET", |p| p.ends_with("workitemtypes")), 1);
    });
}

#[test]
fn prefers_the_first_known_type_and_fails_when_none_fits() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |_, p| p.ends_with("/workitemtypes"),
            200,
            r#"{"value":[{"name":"Task"},{"name":"User Story"},{"name":"Issue"}]}"#,
            true,
        );
        must(
            h.provider
                .issues()
                .create(&repo(), &titled("A"), &none())
                .await,
        );
        assert!(
            first_path(&h, "POST", |p| p.contains("/workitems/"))
                .unwrap()
                .contains("$Issue")
        );
        let none_fits = make_harness();
        none_fits.azure.inject_status(
            |_, p| p.ends_with("/workitemtypes"),
            200,
            r#"{"value":[{"name":"Epic"}]}"#,
            true,
        );
        assert_eq!(
            reason(
                &none_fits
                    .provider
                    .issues()
                    .create(&repo(), &titled("A"), &none())
                    .await
            )
            .as_deref(),
            Some("noIssueType")
        );
        let scrum = make_harness();
        scrum.azure.inject_status(
            |_, p| p.ends_with("/workitemtypes"),
            200,
            r#"{"value":[{"name":"Product Backlog Item"}]}"#,
            true,
        );
        must(
            scrum
                .provider
                .issues()
                .create(&repo(), &titled("A"), &none())
                .await,
        );
        assert!(
            first_path(&scrum, "POST", |p| p.contains("/workitems/"))
                .unwrap()
                .contains("Product Backlog Item")
        );
    });
}

#[test]
fn validates_the_title_assignees_and_owner_without_sending_anything() {
    block_on(async {
        let h = make_harness();
        let issues = h.provider.issues();
        let cases = [
            HostedIssueSpec {
                title: "   ".into(),
                ..spec()
            },
            HostedIssueSpec {
                title: "x".repeat(256),
                ..spec()
            },
            HostedIssueSpec {
                assignees: vec!["a".into(), "b".into()],
                ..spec()
            },
        ];
        for s in &cases {
            assert_eq!(
                code(&issues.create(&repo(), s, &none()).await),
                "InvalidArgument"
            );
        }
        let bad_owner = HostedRepoId {
            owner: "x".into(),
            ..repo()
        };
        assert_eq!(
            code(&issues.create(&bad_owner, &spec(), &none()).await),
            "InvalidArgument"
        );
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn trims_the_title_and_keeps_unicode() {
    block_on(async {
        let h = make_harness();
        let issue = must(
            h.provider
                .issues()
                .create(&repo(), &titled("  Ünïcode 日本  "), &none())
                .await,
        );
        assert_eq!(issue.title, "Ünïcode 日本");
    });
}

#[test]
fn does_not_repeat_a_creation_on_503() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, p| m == "POST" && p.contains("/workitems/"),
            503,
            "{}",
            true,
        );
        assert_eq!(
            code(&h.provider.issues().create(&repo(), &spec(), &none()).await),
            "Io"
        );
        assert_eq!(h.azure.count("POST", |p| p.contains("workitems/")), 1);
    });
}

fn patch_ops(h: &Harness) -> Option<Value> {
    first_body(h, "PATCH", |_| true)
}

#[test]
fn changes_title_body_labels_and_assignee() {
    block_on(async {
        let h = make_harness();
        let patch = HostedIssuePatch {
            title: Some(" New title ".into()),
            body: Some("x\ny".into()),
            labels: Some(vec!["a".into(), "b".into()]),
            assignees: Some(vec!["ada@example.com".into()]),
            state: None,
        };
        let issue = must(
            h.provider
                .issues()
                .update(&repo(), 12, &patch, &none())
                .await,
        );
        assert_eq!(issue.title, "New title");
        assert_eq!(issue.body, "x\ny");
        assert_eq!(issue.labels, ["a", "b"]);
        assert_eq!(
            issue
                .assignees
                .iter()
                .map(|a| a.login.as_str())
                .collect::<Vec<_>>(),
            ["ada@example.com"]
        );
        assert_eq!(
            patch_ops(&h),
            Some(json!([
                { "op": "add", "path": "/fields/System.Title", "value": "New title" },
                { "op": "add", "path": "/fields/System.Description", "value": "<div>x<br>y</div>" },
                { "op": "add", "path": "/fields/System.Tags", "value": "a; b" },
                { "op": "add", "path": "/fields/System.AssignedTo", "value": "ada@example.com" },
            ]))
        );
    });
}

#[test]
fn clears_labels_and_the_assignee_with_empty_lists() {
    block_on(async {
        let h = make_harness();
        let patch = HostedIssuePatch {
            labels: Some(Vec::new()),
            assignees: Some(Vec::new()),
            ..HostedIssuePatch::default()
        };
        let issue = must(
            h.provider
                .issues()
                .update(&repo(), 12, &patch, &none())
                .await,
        );
        assert!(issue.labels.is_empty());
        assert!(issue.assignees.is_empty());
    });
}

#[test]
fn closes_by_the_completed_state_category_and_reopens_by_proposed() {
    block_on(async {
        let h = make_harness();
        let state = |s| HostedIssuePatch {
            state: Some(s),
            ..HostedIssuePatch::default()
        };
        let issues = h.provider.issues();
        assert_eq!(
            must(
                issues
                    .update(&repo(), 12, &state(HostedIssueState::Closed), &none())
                    .await
            )
            .state,
            HostedIssueState::Closed
        );
        assert_eq!(
            patch_ops(&h),
            Some(json!([{ "op": "add", "path": "/fields/System.State", "value": "Done" }]))
        );
        assert_eq!(
            must(
                issues
                    .update(&repo(), 12, &state(HostedIssueState::Open), &none())
                    .await
            )
            .state,
            HostedIssueState::Open
        );
        let last = h
            .azure
            .log()
            .into_iter()
            .rfind(|l| l.method == "PATCH")
            .and_then(|l| l.body);
        assert_eq!(
            last,
            Some(json!([{ "op": "add", "path": "/fields/System.State", "value": "To Do" }]))
        );
    });
}

#[test]
fn does_not_touch_the_state_when_it_already_matches_and_sends_nothing_for_an_empty_patch() {
    block_on(async {
        let h = make_harness();
        let issues = h.provider.issues();
        let open = HostedIssuePatch {
            state: Some(HostedIssueState::Open),
            ..HostedIssuePatch::default()
        };
        must(issues.update(&repo(), 12, &open, &none()).await);
        must(
            issues
                .update(&repo(), 12, &HostedIssuePatch::default(), &none())
                .await,
        );
        assert_eq!(h.azure.count("PATCH", |_| true), 0);
        assert_eq!(
            h.azure.count("GET", |p| p.contains("workitemtypes/")
                && p.ends_with("/states")),
            0
        );
    });
}

#[test]
fn fails_clearly_when_the_type_has_no_suitable_state() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |_, p| p.ends_with("/states"),
            200,
            r#"{"value":[{"name":"Weird","category":"InProgress"}]}"#,
            true,
        );
        let close = HostedIssuePatch {
            state: Some(HostedIssueState::Closed),
            ..HostedIssuePatch::default()
        };
        assert_eq!(
            reason(
                &h.provider
                    .issues()
                    .update(&repo(), 12, &close, &none())
                    .await
            )
            .as_deref(),
            Some("noState")
        );
        assert_eq!(h.azure.count("PATCH", |_| true), 0);
    });
}

#[test]
fn validates_input_and_reports_missing_or_foreign_work_items() {
    block_on(async {
        let h = make_harness();
        let issues = h.provider.issues();
        let title = |t: &str| HostedIssuePatch {
            title: Some(t.into()),
            ..HostedIssuePatch::default()
        };
        assert_eq!(
            code(&issues.update(&repo(), 12, &title("  "), &none()).await),
            "InvalidArgument"
        );
        assert_eq!(
            code(
                &issues
                    .update(&repo(), 12, &title(&"x".repeat(256)), &none())
                    .await
            ),
            "InvalidArgument"
        );
        let two = HostedIssuePatch {
            assignees: Some(vec!["a".into(), "b".into()]),
            ..HostedIssuePatch::default()
        };
        assert_eq!(
            code(&issues.update(&repo(), 12, &two, &none()).await),
            "InvalidArgument"
        );
        assert_eq!(
            code(
                &issues
                    .update(&repo(), 0, &HostedIssuePatch::default(), &none())
                    .await
            ),
            "InvalidArgument"
        );
        assert_eq!(
            code(&issues.update(&repo(), 14, &title("x"), &none()).await),
            "NotFound"
        );
        assert_eq!(
            code(&issues.update(&repo(), 888, &title("x"), &none()).await),
            "NotFound"
        );
        assert_eq!(h.azure.count("PATCH", |_| true), 0);
    });
}

#[test]
fn propagates_server_rule_violations_as_invalid_argument() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, _| m == "PATCH",
            400,
            r#"{"message":"TF401320: Rule Error for field State."}"#,
            true,
        );
        let title = HostedIssuePatch {
            title: Some("x".into()),
            ..HostedIssuePatch::default()
        };
        assert_eq!(
            code(
                &h.provider
                    .issues()
                    .update(&repo(), 12, &title, &none())
                    .await
            ),
            "InvalidArgument"
        );
    });
}
