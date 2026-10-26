//! Port of `mappers.test.ts`; the golden cases compare with `src/__golden__` of the TypeScript
//! package (read in place).

use gitaverse_hosting_common::js::date_parse;
use gitaverse_test_support::golden::{assert_json_matches, read_json};
use serde_json::json;

use super::*;
use crate::test_harness::{code, golden_path, payload, value, with, without};

fn base() -> HostedRepoId {
    HostedRepoId {
        host: "gitlab.com".to_owned(),
        owner: "acme/platform".to_owned(),
        name: "app".to_owned(),
    }
}

const BASE_CLONE: &str = "https://gitlab.com/acme/platform/app.git";

fn mr(x: &Value) -> HostedPullRequest {
    mr_with(x, None)
}

fn mr_with(x: &Value, source: Option<&ResolvedSource>) -> HostedPullRequest {
    let base = base();
    value(mapped("mr", || {
        map_merge_request(
            x,
            &MrContext {
                base: &base,
                base_clone_url: BASE_CLONE,
                source,
                approvals: None,
            },
        )
    }))
}

fn obj(v: &Value) -> JsonObject {
    v.as_object().unwrap().clone()
}

fn golden(name: &str, actual: &impl serde::Serialize) {
    assert_json_matches(name, actual, &read_json(&golden_path(name)));
}

// --- mapUser --------------------------------------------------------------------------------------

#[test]
fn maps_login_name_and_avatar_drops_null_avatars() {
    assert_eq!(
        value(mapped("user", || map_user(&payload("user")))),
        HostedUser {
            login: "ann".to_owned(),
            name: Some("Ann Álvarez".to_owned()),
            avatar_url: Some(
                "https://gitlab.com/uploads/-/system/user/avatar/1/avatar.png".to_owned()
            ),
        }
    );
    assert_eq!(
        value(mapped("user", || map_user(
            &json!({ "username": "x", "name": "", "avatar_url": null })
        ))),
        HostedUser {
            login: "x".to_owned(),
            ..HostedUser::default()
        }
    );
}

#[test]
fn fails_without_a_username() {
    assert_eq!(code(&mapped("user", || map_user(&json!({})))), "ParseError");
    assert_eq!(
        code(&mapped("user", || map_user(&json!("x")))),
        "ParseError"
    );
}

// --- mapRepo --------------------------------------------------------------------------------------

#[test]
fn maps_a_project_of_a_nested_group() {
    let r = value(mapped("project", || {
        map_repo(&payload("project"), "gitlab.com")
    }));
    golden("project.json", &r);
    assert_eq!(r.id, base());
    assert!(r.private);
    assert_eq!(
        r.updated_at,
        date_parse("2024-03-05T12:30:45.123Z")
            .unwrap()
            .div_euclid(1000)
    );
}

#[test]
fn maps_a_public_fork_with_a_parent_null_branch_and_no_ssh_url() {
    let r = value(mapped("project", || {
        map_repo(&payload("project-fork"), "gitlab.com")
    }));
    golden("project-fork.json", &r);
    assert!(r.fork);
    assert_eq!(r.parent, Some(base()));
    assert_eq!(r.default_branch, None);
    assert_eq!(r.ssh_clone_url, None);
    assert!(!r.private);
}

#[test]
fn internal_visibility_is_private_missing_dates_are_0() {
    let o = without(
        with(
            "project",
            &[
                ("visibility", json!("internal")),
                ("created_at", json!("x")),
            ],
        ),
        &["last_activity_at"],
    );
    let r = value(mapped("p", || map_repo(&o, "h")));
    assert!(r.private);
    assert_eq!(r.updated_at, 0);
}

#[test]
fn rejects_payloads_without_a_namespace_or_required_fields() {
    let solo = with("project", &[("path_with_namespace", json!("solo"))]);
    assert_eq!(code(&mapped("p", || map_repo(&solo, "h"))), "ParseError");
    assert_eq!(
        code(&mapped("p", || map_repo(&json!({}), "h"))),
        "ParseError"
    );
    let bad_url = with("project", &[("web_url", json!(1))]);
    assert_eq!(code(&mapped("p", || map_repo(&bad_url, "h"))), "ParseError");
}

// --- mapMergeRequest ------------------------------------------------------------------------------

#[test]
fn maps_an_open_merge_request_golden() {
    let pr = mr(&payload("mr-open"));
    golden("mr-open.json", &pr);
    assert_eq!(pr.head.repo, Some(base()));
    assert_eq!(
        pr.checkout_ref.as_deref(),
        Some("refs/merge-requests/7/head")
    );
    assert!(pr.body.contains("\r\n"));
    assert_eq!(pr.labels, ["backend", "needs-review"]);
    assert_eq!(pr.base.sha, "2".repeat(40));
}

#[test]
fn maps_a_draft_from_a_fork_prefix_stripped_source_resolved_or_null() {
    let source = ResolvedSource {
        repo: Some(HostedRepoId {
            host: "gitlab.com".to_owned(),
            owner: "bob".to_owned(),
            name: "app".to_owned(),
        }),
        clone_url: Some("https://gitlab.com/bob/app.git".to_owned()),
    };
    let pr = mr_with(&payload("mr-fork-draft"), Some(&source));
    golden("mr-fork-draft.json", &pr);
    assert_eq!(pr.title, "Fix typo");
    assert!(pr.draft);
    assert_eq!(pr.head.repo.as_ref().unwrap().owner, "bob");
    assert_eq!(pr.mergeable, None);
    let deleted = mr(&payload("mr-fork-draft"));
    assert_eq!(deleted.head.repo, None);
    assert_eq!(deleted.head.clone_url, None);
    assert_eq!(deleted.base.sha, "");
}

#[test]
fn maps_a_merged_merge_request_with_object_labels_and_a_ghost_author() {
    let pr = mr(&payload("mr-merged"));
    golden("mr-merged.json", &pr);
    assert_eq!(pr.state, HostedPrState::Merged);
    assert_eq!(pr.labels, ["done"]);
    assert_eq!(pr.author.login, "ghost");
    assert_eq!(pr.mergeable, None);
    assert_eq!(
        pr.merged_at,
        Some(date_parse("2024-01-02T00:00:00Z").unwrap() / 1000)
    );
}

#[test]
fn maps_states_locked_is_open_closed_stays_closed_unknown_is_open() {
    let st = |state: &str| mr(&with("mr-open", &[("state", json!(state))])).state;
    assert_eq!(st("locked"), HostedPrState::Open);
    assert_eq!(st("closed"), HostedPrState::Closed);
    assert_eq!(st("weird"), HostedPrState::Open);
    // Prototype names are unknown states, not functions picked up from Object.prototype.
    assert_eq!(st("toString"), HostedPrState::Open);
    assert_eq!(st("__proto__"), HostedPrState::Open);
}

#[test]
fn keeps_the_title_of_a_non_draft_that_merely_starts_with_draft() {
    assert_eq!(
        mr(&with("mr-open", &[("title", json!("Draft design notes"))])).title,
        "Draft design notes"
    );
    assert_eq!(
        mr(&with(
            "mr-open",
            &[
                ("title", json!("[WIP] x")),
                ("work_in_progress", json!(true))
            ]
        ))
        .title,
        "x"
    );
}

#[test]
fn falls_back_to_diff_refs_for_the_head_sha_and_to_empty_strings() {
    let o = without(payload("mr-open"), &["sha"]);
    assert_eq!(mr(&o).head.sha, "b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3");
    assert_eq!(mr(&without(o, &["diff_refs"])).head.sha, "");
}

#[test]
fn rejects_a_payload_without_iid() {
    let base = base();
    let o = with("mr-open", &[("iid", json!("x"))]);
    let r = mapped("mr", || {
        map_merge_request(
            &o,
            &MrContext {
                base: &base,
                base_clone_url: BASE_CLONE,
                source: None,
                approvals: None,
            },
        )
    });
    assert_eq!(code(&r), "ParseError");
}

#[test]
fn fork_source_id_only_differs_for_forks() {
    assert_eq!(fork_source_id(&payload("mr-open")), None);
    assert_eq!(
        fork_source_id(&payload("mr-fork-draft")).map(|s| s.text),
        Some("77".to_owned())
    );
    assert_eq!(fork_source_id(&Value::Null), None);
}

// --- review and merge status ----------------------------------------------------------------------

#[test]
fn derives_the_review_state() {
    let state = |o: Value, a: Option<Value>| {
        review_state_of(&obj(&o), a.as_ref().map(|a| a.as_object().unwrap()))
    };
    assert_eq!(
        state(
            json!({ "detailed_merge_status": "requested_changes" }),
            None
        ),
        HostedReviewState::ChangesRequested
    );
    assert_eq!(
        state(
            json!({}),
            Some(json!({ "approved_by": [{}], "approvals_left": 0 }))
        ),
        HostedReviewState::Approved
    );
    assert_eq!(
        state(json!({}), Some(json!({ "approved_by": [{}] }))),
        HostedReviewState::Approved
    );
    assert_eq!(
        state(
            json!({}),
            Some(json!({ "approved_by": [{}], "approvals_left": 1 }))
        ),
        HostedReviewState::ReviewRequired
    );
    assert_eq!(
        state(
            json!({ "detailed_merge_status": "not_approved" }),
            Some(json!({ "approved_by": [] }))
        ),
        HostedReviewState::ReviewRequired
    );
    assert_eq!(
        state(json!({ "detailed_merge_status": "mergeable" }), None),
        HostedReviewState::None
    );
}

#[test]
fn derives_mergeability() {
    let m = |o: Value| mergeable_of(&obj(&o));
    assert_eq!(
        m(json!({ "detailed_merge_status": "mergeable" })),
        Some(true)
    );
    assert_eq!(m(json!({ "detailed_merge_status": "checking" })), None);
    assert_eq!(
        m(json!({ "detailed_merge_status": "conflict" })),
        Some(false)
    );
    assert_eq!(
        m(json!({ "detailed_merge_status": "ci_must_pass" })),
        Some(false)
    );
    assert_eq!(m(json!({ "has_conflicts": true })), Some(false));
    assert_eq!(m(json!({ "merge_status": "can_be_merged" })), Some(true));
    assert_eq!(
        m(json!({ "merge_status": "cannot_be_merged" })),
        Some(false)
    );
    assert_eq!(m(json!({ "merge_status": "checking" })), None);
    assert_eq!(m(json!({})), None);
}

// --- mapIssue -------------------------------------------------------------------------------------

#[test]
fn maps_an_issue_golden() {
    let issue = value(mapped("issue", || map_issue(&payload("issue"))));
    golden("issue.json", &issue);
    assert_eq!(issue.key, "#3");
    let closed = with("issue", &[("state", json!("closed"))]);
    assert_eq!(
        value(mapped("issue", || map_issue(&closed))).state,
        HostedIssueState::Closed
    );
}

#[test]
fn fails_without_title() {
    assert_eq!(
        code(&mapped("issue", || map_issue(
            &json!({ "iid": 1, "web_url": "x" })
        ))),
        "ParseError"
    );
}

// --- CI mapping -----------------------------------------------------------------------------------

#[test]
fn maps_job_statuses() {
    assert_eq!(ci_state_of("success"), HostedCiState::Success);
    assert_eq!(ci_state_of("failed"), HostedCiState::Failure);
    assert_eq!(ci_state_of("canceled"), HostedCiState::Error);
    for s in [
        "created",
        "pending",
        "running",
        "preparing",
        "scheduled",
        "waiting_for_resource",
    ] {
        assert_eq!(ci_state_of(s), HostedCiState::Pending, "{s}");
    }
    for s in ["skipped", "manual", "brand-new"] {
        assert_eq!(ci_state_of(s), HostedCiState::None, "{s}");
    }
}

#[test]
fn combines_states_with_failure_first() {
    use HostedCiState::{Error, Failure, Pending, Success};
    assert_eq!(combine_ci(&[Success, Pending, Failure]), Failure);
    assert_eq!(combine_ci(&[Success, Error]), Error);
    assert_eq!(
        combine_ci(&[Success, Pending, HostedCiState::None]),
        Pending
    );
    assert_eq!(combine_ci(&[HostedCiState::None, Success]), Success);
    assert_eq!(combine_ci(&[]), HostedCiState::None);
}

#[test]
fn allowed_failures_are_warnings_that_do_not_fail_the_commit() {
    let list = payload("statuses");
    let list = list.as_array().unwrap();
    let lint = value(mapped("s", || map_check(&list[2])));
    assert!(lint.allowed_failure);
    assert_eq!(lint.check.state, HostedCiState::Error);
    let pipeline = obj(&json!({
        "web_url": "https://gitlab.com/p/-/pipelines/9",
        "status": "running"
    }));
    let ci = value(mapped("ci", || {
        map_ci_status(&"a".repeat(40), list, Some(&pipeline))
    }));
    assert_eq!(ci.state, HostedCiState::Pending);
    assert_eq!(
        ci.url.as_deref(),
        Some("https://gitlab.com/p/-/pipelines/9")
    );
    let names: Vec<&str> = ci.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["build", "test", "lint", "deploy"]);
    assert_eq!(ci.checks[1].description.as_deref(), Some("3 of 9"));
    assert_eq!(ci.checks[2].url, None);
}

#[test]
fn without_statuses_the_pipeline_decides_without_both_it_is_none() {
    let failed = obj(&json!({ "status": "failed", "web_url": "u" }));
    assert_eq!(
        value(mapped("ci", || map_ci_status("s", &[], Some(&failed)))).state,
        HostedCiState::Failure
    );
    assert_eq!(
        value(mapped("ci", || map_ci_status("s", &[], None))),
        HostedCiStatus {
            sha: "s".to_owned(),
            state: HostedCiState::None,
            checks: vec![],
            url: None,
        }
    );
    let success = obj(&json!({ "status": "success" }));
    assert_eq!(
        value(mapped("ci", || map_ci_status("s", &[], Some(&success)))).url,
        None
    );
}

#[test]
fn names_a_status_after_its_ref_when_it_has_no_name() {
    assert_eq!(
        value(mapped("s", || map_check(
            &json!({ "status": "success", "ref": "main" })
        )))
        .check
        .name,
        "main"
    );
    assert_eq!(
        value(mapped("s", || map_check(&json!({ "status": "success" }))))
            .check
            .name,
        "status"
    );
}

// --- templates, lists and helpers -----------------------------------------------------------------

#[test]
fn names_the_default_template_default() {
    assert_eq!(
        value(mapped("t", || map_template(
            "Default",
            &json!({ "content": "x" })
        ))),
        HostedPrTemplate {
            name: "default".to_owned(),
            body: "x".to_owned(),
        }
    );
    assert_eq!(
        value(mapped("t", || map_template(
            "Bug",
            &json!({ "content": "y" })
        )))
        .name,
        "Bug"
    );
}

#[test]
fn map_list_reports_a_non_list_and_bad_elements() {
    assert_eq!(
        code(&map_list(&json!({}), "things", |e| Ok(e.clone()))),
        "ParseError"
    );
    assert_eq!(
        code(&map_list(&json!([{}]), "things", map_user)),
        "ParseError"
    );
    assert_eq!(value(map_list(&json!([]), "things", map_user)).len(), 0);
}

#[test]
fn seconds_and_the_object_readers_are_defensive() {
    assert_eq!(
        seconds(Some(&json!("2024-01-01T00:00:00Z")), None),
        Some(1_704_067_200)
    );
    assert_eq!(seconds(Some(&json!("nope")), Some(5)), Some(5));
    assert_eq!(seconds(None, None), None);
    assert!(json!([]).as_obj().is_none());
    assert!(Value::Null.as_obj().is_none());
    assert!(json!({}).as_array().is_none());
}

// `mapped rethrows unexpected errors` is waived: Rust mappers return `Payload` results and have
// no exceptions to rethrow (PARITY.md).

// --- renderChange ---------------------------------------------------------------------------------

#[test]
fn renders_modified_new_deleted_and_renamed_files_as_git_diffs_golden() {
    let changes = payload("changes");
    let text: String = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| value(mapped("c", || render_change(c))))
        .collect();
    let expected = std::fs::read_to_string(golden_path("changes.diff")).unwrap();
    assert_eq!(text, expected);
    assert!(
        text.contains(
            "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@"
        )
    );
    assert!(text.contains("new file mode 100644\n--- /dev/null\n+++ b/docs/n.md"));
    assert!(text.contains("deleted file mode 100644\n--- a/gone.txt\n+++ /dev/null"));
    assert!(
        text.contains("old mode 100644\nnew mode 100755\nrename from x.sh\nrename to bin/x.sh\n")
    );
}

#[test]
fn adds_the_missing_final_newline_and_rejects_non_objects() {
    let out = value(mapped("c", || {
        render_change(&json!({ "old_path": "a", "new_path": "a", "diff": "@@ x" }))
    }));
    assert!(out.ends_with("@@ x\n"));
    assert_eq!(
        code(&mapped("c", || render_change(&json!(1)))),
        "ParseError"
    );
}
