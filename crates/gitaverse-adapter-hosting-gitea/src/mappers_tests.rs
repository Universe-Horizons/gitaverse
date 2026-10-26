//! Port of `mappers.test.ts`. Goldens are read in place from
//! `packages/adapter-hosting-gitea/src/__golden__`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use gitaverse_test_support::golden::{golden_dir, read_json};
use serde_json::json;

use super::*;
use crate::test_util::{code, fail, val};

fn golden(name: &str) -> Value {
    read_json(&golden_dir("adapter-hosting-gitea", "").join(name))
}

const CTX: MapContext<'static> = MapContext {
    host: "git.example.test",
    web: "https://git.example.test",
    what: "testing",
};

fn rid(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "git.example.test".to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

fn with(base: &Value, patch: &Value) -> Value {
    let mut out = base.clone();
    for (k, v) in patch.as_object().unwrap() {
        if v.is_null() && k == "number" {
            out.as_object_mut().unwrap().remove(k);
        } else {
            out[k] = v.clone();
        }
    }
    out
}

fn user(login: &str) -> HostedUser {
    HostedUser {
        login: login.to_owned(),
        name: None,
        avatar_url: None,
    }
}

// --- toSeconds / toSecondsOrNull --------------------------------------------------------------

#[test]
fn to_seconds_parses_iso_dates_with_offsets_and_rounds_down() {
    assert_eq!(to_seconds(Some("2024-03-01T10:00:00Z")), 1_709_287_200);
    assert_eq!(to_seconds(Some("2024-03-01T12:00:00+02:00")), 1_709_287_200);
    assert_eq!(to_seconds(Some("2024-03-01T10:00:00.999Z")), 1_709_287_200);
}

#[test]
fn to_seconds_is_0_for_missing_or_invalid_input_and_null_for_go_zero_time() {
    assert_eq!(to_seconds(None), 0);
    assert_eq!(to_seconds(Some("yesterday")), 0);
    assert_eq!(to_seconds(Some("0001-01-01T00:00:00Z")), 0);
    assert_eq!(to_seconds(Some("1969-12-31T23:59:59Z")), 0);
    assert_eq!(
        to_seconds_or_null(Some(&json!("0001-01-01T00:00:00Z"))),
        None
    );
    assert_eq!(to_seconds_or_null(Some(&Value::Null)), None);
    assert_eq!(to_seconds_or_null(Some(&json!(5))), None);
    assert_eq!(to_seconds_or_null(Some(&json!("nope"))), None);
    assert_eq!(
        to_seconds_or_null(Some(&json!("2024-03-01T10:00:00Z"))),
        Some(1_709_287_200)
    );
}

// --- mapUser ----------------------------------------------------------------------------------

#[test]
fn map_user_maps_login_name_avatar_empty_strings_are_dropped() {
    assert_eq!(
        map_user(&json!({ "login": "a", "full_name": "A B", "avatar_url": "https://x/a" })),
        Some(HostedUser {
            login: "a".to_owned(),
            name: Some("A B".to_owned()),
            avatar_url: Some("https://x/a".to_owned()),
        })
    );
    assert_eq!(
        map_user(&json!({ "login": "a", "full_name": "", "avatar_url": "" })),
        Some(user("a"))
    );
    assert_eq!(
        map_user(&json!({ "username": "forgejo-style" })),
        Some(user("forgejo-style"))
    );
}

#[test]
fn map_user_is_undefined_for_anything_that_is_not_a_user() {
    for x in [
        Value::Null,
        json!(3),
        json!("a"),
        json!([]),
        json!({}),
        json!({ "login": "" }),
        json!({ "login": 5 }),
    ] {
        assert_eq!(map_user(&x), None, "{x}");
    }
}

#[test]
fn map_current_user_fails_with_parse_error_for_a_payload_without_login() {
    assert_eq!(code(&map_current_user(&json!({}), CTX)), "ParseError");
    assert_eq!(
        val(map_current_user(&json!({ "login": "z" }), CTX)).login,
        "z"
    );
}

// --- mapRepo ----------------------------------------------------------------------------------

#[test]
fn map_repo_maps_a_private_fork_with_a_parent_unicode_name_and_offset_timestamps() {
    assert_eq!(
        val(map_repo(&golden("repo.json"), CTX)),
        HostedRepo {
            id: rid("mira", "Ünïcode-Repo"),
            description: "A repo with \"quotes\"\nand a newline 日本語".to_owned(),
            private: true,
            fork: true,
            parent: Some(rid("upstream", "base")),
            default_branch: Some("trunk".to_owned()),
            web_url: "https://git.example.test/mira/%C3%9Cn%C3%AFcode-Repo".to_owned(),
            https_clone_url: "https://git.example.test/mira/%C3%9Cn%C3%AFcode-Repo.git".to_owned(),
            ssh_clone_url: Some("git@git.example.test:mira/Ünïcode-Repo.git".to_owned()),
            updated_at: 1_709_548_245,
        }
    );
}

#[test]
fn map_repo_falls_back_to_urls_built_from_the_web_root_and_to_full_name_for_the_owner() {
    let r = val(map_repo(
        &json!({ "name": "x", "full_name": "o/x", "default_branch": "", "ssh_url": "" }),
        CTX,
    ));
    assert_eq!(r.id.owner, "o");
    assert_eq!(r.web_url, "https://git.example.test/o/x");
    assert_eq!(r.https_clone_url, "https://git.example.test/o/x.git");
    assert_eq!(r.ssh_clone_url, None);
    assert_eq!(r.default_branch, None);
    assert_eq!(r.parent, None);
    assert_eq!(r.updated_at, 0);
}

#[test]
fn map_repo_rejects_payloads_without_an_owner_or_a_name() {
    for x in [
        Value::Null,
        json!(1),
        json!([]),
        json!({}),
        json!({ "name": "x" }),
        json!({ "owner": { "login": "o" } }),
        json!({ "owner": { "login": "" }, "name": "x" }),
    ] {
        assert_eq!(code(&map_repo(&x, CTX)), "ParseError", "{x}");
    }
}

// --- mapPull ----------------------------------------------------------------------------------

#[test]
fn map_pull_maps_an_open_draft_from_a_fork_with_reviewers_labels_and_crlf_body() {
    let pr = val(map_pull(&golden("pull-open.json"), CTX, None));
    assert_eq!(pr.number, 7);
    assert_eq!(pr.title, "Faster parser — überschnell");
    assert_eq!(pr.body, "Line one\r\nLine two\r\n\r\n- [ ] tests");
    assert_eq!(pr.state, HostedPrState::Open);
    assert!(pr.draft);
    assert_eq!(pr.web_url, "https://git.example.test/mira/app/pulls/7");
    assert_eq!(pr.checkout_ref.as_deref(), Some("refs/pull/7/head"));
    assert_eq!(pr.labels, ["bug", "parser/perf"]);
    assert_eq!(pr.review_state, HostedReviewState::ReviewRequired);
    assert_eq!(pr.mergeable, Some(true));
    assert_eq!(pr.created_at, 1_709_287_200);
    assert_eq!(pr.updated_at, 1_709_370_000);
    assert_eq!(pr.merged_at, None);
    assert_eq!(
        pr.author,
        HostedUser {
            login: "mira".to_owned(),
            name: Some("Mira Lindqvist".to_owned()),
            avatar_url: Some("https://git.example.test/avatars/7a1f".to_owned()),
        }
    );
    let logins = |u: &[HostedUser]| u.iter().map(|x| x.login.clone()).collect::<Vec<_>>();
    assert_eq!(logins(&pr.assignees), ["noor"]);
    assert_eq!(logins(&pr.reviewers), ["ola", "noor"]);
    assert_eq!(
        pr.head,
        HostedPrSide {
            ref_name: "parser-perf".to_owned(),
            sha: "2".repeat(40),
            repo: Some(rid("noor", "app")),
            clone_url: Some("https://git.example.test/noor/app.git".to_owned()),
        }
    );
    assert_eq!(pr.base.repo, Some(rid("mira", "app")));
}

#[test]
fn map_pull_maps_a_merged_pull_request_whose_fork_was_deleted_null_lists_null_body() {
    let pr = val(map_pull(&golden("pull-merged-forkdeleted.json"), CTX, None));
    assert_eq!(pr.state, HostedPrState::Merged);
    assert_eq!(pr.body, "");
    assert!(pr.labels.is_empty());
    assert!(pr.assignees.is_empty());
    assert!(pr.reviewers.is_empty());
    assert_eq!(pr.review_state, HostedReviewState::None);
    assert_eq!(pr.mergeable, None);
    assert_eq!(pr.merged_at, Some(1_712_297_228));
    assert!(!pr.draft);
    assert_eq!(pr.head.repo, None);
    assert_eq!(pr.head.clone_url, None);
    assert_eq!(pr.head.sha, "4".repeat(40));
}

#[test]
fn map_pull_a_closed_unmerged_pull_request_has_no_merge_time_even_with_go_zero_time() {
    let pr = val(map_pull(&golden("pull-closed-zero-merged.json"), CTX, None));
    assert_eq!(pr.state, HostedPrState::Closed);
    assert_eq!(pr.merged_at, None);
    assert_eq!(pr.web_url, "https://git.example.test/mira/app/pulls/4");
    assert_eq!(pr.base.sha, "");
}

#[test]
fn map_pull_uses_an_explicit_review_state_when_given() {
    assert_eq!(
        val(map_pull(
            &golden("pull-open.json"),
            CTX,
            Some(HostedReviewState::Approved)
        ))
        .review_state,
        HostedReviewState::Approved
    );
}

#[test]
fn map_pull_rejects_a_missing_number_number_0_non_integers_missing_author() {
    let ok = golden("pull-open.json");
    for patch in [
        json!({ "number": null }),
        json!({ "number": 0 }),
        json!({ "number": 1.5 }),
        json!({ "number": "7" }),
        json!({ "user": null }),
    ] {
        assert_eq!(
            code(&map_pull(&with(&ok, &patch), CTX, None)),
            "ParseError",
            "{patch}"
        );
    }
    assert_eq!(code(&map_pull(&Value::Null, CTX, None)), "ParseError");
    assert_eq!(code(&map_pull(&json!([]), CTX, None)), "ParseError");
}

#[test]
fn map_pull_the_draft_flag_and_the_wip_prefix_are_independent_signals() {
    let base = golden("pull-merged-forkdeleted.json");
    assert!(
        val(map_pull(
            &with(&base, &json!({ "title": "x", "draft": true })),
            CTX,
            None
        ))
        .draft
    );
    let wip = val(map_pull(
        &with(&base, &json!({ "title": "WIP:x" })),
        CTX,
        None,
    ));
    assert!(wip.draft);
    assert_eq!(wip.title, "x");
}

#[test]
fn map_pull_prefers_the_single_assignee_when_the_list_is_missing() {
    let base = golden("pull-merged-forkdeleted.json");
    let pr = val(map_pull(
        &with(
            &base,
            &json!({ "assignee": { "login": "solo" }, "assignees": null }),
        ),
        CTX,
        None,
    ));
    assert_eq!(pr.assignees, [user("solo")]);
}

// --- WIP helpers ------------------------------------------------------------------------------

#[test]
fn wip_helpers_recognise_gitea_default_prefixes_case_insensitively() {
    assert!(has_wip_prefix("WIP: x"));
    assert!(has_wip_prefix("wip:x"));
    assert!(has_wip_prefix("  [WIP] x"));
    assert!(!has_wip_prefix("WIPE out"));
    assert!(!has_wip_prefix("x WIP: y"));
    assert_eq!(strip_wip("[wip]   title"), "title");
    assert_eq!(strip_wip("plain"), "plain");
    assert_eq!(add_wip("t"), "WIP: t");
    assert_eq!(add_wip("[WIP] t"), "[WIP] t");
}

// --- aggregateReviews -------------------------------------------------------------------------

fn review(id: u64, state: &str, login: &str, dismissed: bool) -> Value {
    json!({ "id": id, "state": state, "dismissed": dismissed, "user": { "login": login } })
}

#[test]
fn aggregate_reviews_ignores_comments_pending_and_dismissed_reviews_later_review_of_a_user_wins() {
    use HostedReviewState as S;
    let r = |id, state, login| review(id, state, login, false);
    assert_eq!(aggregate_reviews(&[], 0), S::None);
    assert_eq!(aggregate_reviews(&[], 2), S::ReviewRequired);
    assert_eq!(
        aggregate_reviews(&[r(1, "COMMENT", "a"), r(2, "PENDING", "b")], 0),
        S::None
    );
    assert_eq!(
        aggregate_reviews(&[review(1, "APPROVED", "a", true)], 0),
        S::None
    );
    assert_eq!(
        aggregate_reviews(&[r(1, "REQUEST_CHANGES", "a"), r(2, "APPROVED", "a")], 0),
        S::Approved
    );
    assert_eq!(
        aggregate_reviews(&[r(2, "APPROVED", "a"), r(1, "REQUEST_CHANGES", "a")], 0),
        S::Approved
    );
    assert_eq!(
        aggregate_reviews(&[r(1, "APPROVED", "a"), r(2, "REQUEST_CHANGES", "b")], 0),
        S::ChangesRequested
    );
    assert_eq!(
        aggregate_reviews(&[r(1, "APPROVED", "A"), r(2, "REQUEST_CHANGES", "a")], 0),
        S::ChangesRequested
    );
}

#[test]
fn aggregate_reviews_tolerates_junk_entries() {
    assert_eq!(
        aggregate_reviews(
            &[
                Value::Null,
                json!(3),
                json!("x"),
                json!({}),
                json!({ "state": "APPROVED" }),
                json!({ "state": "APPROVED", "user": {} }),
            ],
            0
        ),
        HostedReviewState::None
    );
}

// --- mapIssue ---------------------------------------------------------------------------------

#[test]
fn map_issue_maps_a_closed_issue() {
    assert_eq!(
        val(map_issue(&golden("issue.json"), CTX)),
        Some(HostedIssue {
            number: 12,
            key: "#12".to_owned(),
            title: "Crash 💥 on \"start\"".to_owned(),
            body: "Steps:\r\n1. run\r\n2. crash".to_owned(),
            state: HostedIssueState::Closed,
            author: HostedUser {
                login: "noor".to_owned(),
                name: Some("Noor".to_owned()),
                avatar_url: None,
            },
            web_url: "https://git.example.test/mira/app/issues/12".to_owned(),
            labels: vec!["bug".to_owned()],
            assignees: vec![user("mira")],
            created_at: 1_704_877_200,
            updated_at: 1_704_963_600,
        })
    );
}

#[test]
fn map_issue_is_ok_undefined_for_a_pull_request_and_parse_error_for_broken_payloads() {
    let pr = with(
        &golden("issue.json"),
        &json!({ "pull_request": { "merged": false } }),
    );
    assert_eq!(val(map_issue(&pr, CTX)), None);
    assert_eq!(code(&map_issue(&json!({ "number": 1 }), CTX)), "ParseError");
    assert_eq!(
        code(&map_issue(&json!({ "user": { "login": "a" } }), CTX)),
        "ParseError"
    );
    assert_eq!(code(&map_issue(&Value::Null, CTX)), "ParseError");
}

#[test]
fn map_issue_builds_a_web_url_from_the_repository_when_html_url_is_missing() {
    let i = val(map_issue(
        &json!({ "number": 3, "user": { "login": "a" }, "repository": { "full_name": "o/r" } }),
        CTX,
    ))
    .unwrap();
    assert_eq!(i.web_url, "https://git.example.test/o/r/issues/3");
    assert_eq!(i.state, HostedIssueState::Open);
}

// --- CI mapping -------------------------------------------------------------------------------

fn check(name: &str, state: HostedCiState) -> HostedCiCheck {
    HostedCiCheck {
        name: name.to_owned(),
        state,
        url: None,
        description: None,
    }
}

#[test]
fn ci_mapping_maps_the_combined_status_with_unknown_states_as_none() {
    let s = val(map_ci_status(
        &golden("combined-status.json"),
        CTX,
        "https://git.example.test/mira/app",
    ));
    assert_eq!(s.state, HostedCiState::Failure);
    assert_eq!(s.sha, "2".repeat(40));
    assert_eq!(
        s.url,
        Some(format!(
            "https://git.example.test/mira/app/commit/{}",
            "2".repeat(40)
        ))
    );
    assert_eq!(
        s.checks,
        [
            HostedCiCheck {
                name: "ci/build".to_owned(),
                state: HostedCiState::Success,
                url: Some("https://ci.example.test/job/1".to_owned()),
                description: Some("Build passed".to_owned()),
            },
            check("ci/lint", HostedCiState::Failure),
            check("ci/coverage", HostedCiState::Pending),
            check("ci/future", HostedCiState::None),
        ]
    );
}

#[test]
fn ci_mapping_derives_the_state_from_checks_when_the_server_gives_none_and_none_for_no_checks() {
    let no_state = json!({
        "sha": "a".repeat(40),
        "statuses": [{ "context": "a", "status": "success" }, { "context": "b", "status": "error" }]
    });
    assert_eq!(
        val(map_ci_status(&no_state, CTX, "w")).state,
        HostedCiState::Error
    );
    assert_eq!(
        val(map_ci_status(
            &json!({ "state": "pending", "sha": "a".repeat(40), "statuses": [] }),
            CTX,
            "w"
        ))
        .state,
        HostedCiState::None
    );
    let s = val(map_ci_status(
        &json!({ "state": "", "sha": "abc", "statuses": null }),
        CTX,
        "w",
    ));
    assert_eq!(s.state, HostedCiState::None);
    assert_eq!(s.url, None);
    assert_eq!(code(&map_ci_status(&Value::Null, CTX, "w")), "ParseError");
}

#[test]
fn ci_mapping_map_ci_state_and_worst_state() {
    assert_eq!(
        map_ci_state(Some(&json!("SUCCESS"))),
        HostedCiState::Success
    );
    assert_eq!(map_ci_state(Some(&json!("error"))), HostedCiState::Error);
    assert_eq!(
        map_ci_state(Some(&json!("warning"))),
        HostedCiState::Pending
    );
    assert_eq!(map_ci_state(None), HostedCiState::None);
    assert_eq!(map_ci_state(Some(&json!(5))), HostedCiState::None);
    assert_eq!(worst_state(&[]), HostedCiState::None);
    assert_eq!(
        worst_state(&[
            check("a", HostedCiState::Success),
            check("b", HostedCiState::Pending)
        ]),
        HostedCiState::Pending
    );
}

// --- review, key and template mappers ---------------------------------------------------------

#[test]
fn map_review_maps_id_state_and_web_url() {
    assert_eq!(
        val(map_review(
            &json!({ "id": 5, "html_url": "https://x/r" }),
            CTX,
            HostedReviewEvent::Approve
        )),
        HostedReview {
            id: "5".to_owned(),
            state: HostedReviewEvent::Approve,
            web_url: Some("https://x/r".to_owned()),
        }
    );
    assert_eq!(
        val(map_review(
            &json!({ "id": 5, "html_url": "" }),
            CTX,
            HostedReviewEvent::Comment
        ))
        .web_url,
        None
    );
    assert_eq!(
        code(&map_review(&json!({}), CTX, HostedReviewEvent::Comment)),
        "ParseError"
    );
    assert_eq!(
        code(&map_review(&json!(7), CTX, HostedReviewEvent::Comment)),
        "ParseError"
    );
}

#[test]
fn map_ssh_key_and_map_template() {
    assert_eq!(
        val(map_ssh_key(&json!({ "id": 3, "title": "T" }), CTX)),
        HostedSshKey {
            id: "3".to_owned(),
            title: "T".to_owned(),
        }
    );
    assert_eq!(val(map_ssh_key(&json!({ "id": 3 }), CTX)).title, "");
    assert_eq!(
        code(&map_ssh_key(&json!({ "title": "x" }), CTX)),
        "ParseError"
    );
    assert_eq!(code(&map_ssh_key(&Value::Null, CTX)), "ParseError");
    assert_eq!(
        map_template("default", "b".to_owned()),
        HostedPrTemplate {
            name: "default".to_owned(),
            body: "b".to_owned(),
        }
    );
    assert_eq!(
        fail(map_ssh_key(&json!(1), CTX)).code(),
        gitaverse_kernel::ErrorCode::ParseError
    );
}
