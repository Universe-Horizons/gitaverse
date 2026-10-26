//! Port of `mappers.test.ts`; the golden payloads are read in place from
//! `packages/adapter-hosting-github/src/__golden__`.

#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

use gitaverse_test_support::golden::{golden_dir, read_json};
use proptest::prelude::*;
use serde_json::json;

use super::*;
use crate::test_util::render;

fn golden(name: &str) -> Value {
    read_json(&golden_dir("adapter-hosting-github", "").join(name))
}

fn with_fields(extra: &Value) -> Value {
    let mut base = golden("pull-request.json");
    let target = base.as_object_mut().unwrap();
    for (k, v) in extra.as_object().unwrap() {
        target.insert(k.clone(), v.clone());
    }
    base
}

fn without(mut payload: Value, key: &str) -> Value {
    payload.as_object_mut().unwrap().remove(key);
    payload
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

// ---- golden payloads -------------------------------------------------------------------------

#[test]
fn golden_pull_request() {
    let pr = map_pr(
        Some(&golden("pull-request.json")),
        "github.com",
        HostedReviewState::None,
    )
    .unwrap();
    assert_eq!(to_json(&pr), golden("pull-request.expected.json"));
}

#[test]
fn golden_repository() {
    let repo = map_repo(Some(&golden("repository.json")), "github.com").unwrap();
    assert_eq!(to_json(&repo), golden("repository.expected.json"));
}

#[test]
fn golden_issue() {
    let issue = map_issue(Some(&golden("issue.json"))).unwrap();
    assert_eq!(to_json(&issue), golden("issue.expected.json"));
}

#[test]
fn commit_statuses_skip_entries_without_a_context_and_map_unknown_states_to_error() {
    assert_eq!(
        to_json(&map_statuses(&golden("combined-status.json"))),
        golden("combined-status.expected.json")
    );
}

#[test]
fn check_runs_map_every_conclusion() {
    assert_eq!(
        to_json(&map_check_runs(&golden("check-runs.json"))),
        golden("check-runs.expected.json")
    );
}

// ---- mapPr -----------------------------------------------------------------------------------

fn obj(v: &Value) -> &JsonObject {
    v.as_object().unwrap()
}

#[test]
fn states_merged_at_or_merged_wins_then_closed_then_open() {
    assert_eq!(
        pr_state(obj(&json!({ "state": "open" }))),
        HostedPrState::Open
    );
    assert_eq!(
        pr_state(obj(&json!({ "state": "closed" }))),
        HostedPrState::Closed
    );
    assert_eq!(
        pr_state(obj(
            &json!({ "state": "closed", "merged_at": "2020-01-01T00:00:00Z" })
        )),
        HostedPrState::Merged
    );
    assert_eq!(
        pr_state(obj(&json!({ "state": "closed", "merged": true }))),
        HostedPrState::Merged
    );
    assert_eq!(
        pr_state(obj(&json!({ "state": "weird" }))),
        HostedPrState::Open
    );
}

#[test]
fn a_deleted_head_fork_gives_a_null_repo_and_clone_url() {
    let payload = with_fields(&json!({ "head": { "ref": "x", "sha": "abc1234", "repo": null } }));
    let pr = map_pr(Some(&payload), "github.com", HostedReviewState::None).unwrap();
    assert_eq!(pr.head.repo, None);
    assert_eq!(pr.head.clone_url, None);
}

#[test]
fn a_deleted_author_is_ghost_null_body_is_empty_mergeable_null_stays_null() {
    let payload = with_fields(&json!({
        "user": null,
        "body": null,
        "mergeable": null,
        "merged_at": null,
        "merged": false,
        "state": "open",
    }));
    let pr = map_pr(Some(&payload), "github.com", HostedReviewState::None).unwrap();
    assert_eq!(pr.author.login, "ghost");
    assert_eq!(pr.body, "");
    assert_eq!(pr.mergeable, None);
    assert_eq!(pr.merged_at, None);
}

#[test]
fn carries_the_given_review_state() {
    let pr = map_pr(
        Some(&golden("pull-request.json")),
        "github.com",
        HostedReviewState::Approved,
    )
    .unwrap();
    assert_eq!(pr.review_state, HostedReviewState::Approved);
}

#[test]
fn rejects_payloads_missing_essentials_with_parse_error() {
    for bad in [
        json!(null),
        json!([]),
        json!("x"),
        json!({}),
        with_fields(&json!({ "number": "7" })),
        with_fields(&json!({ "number": 1.5 })),
        with_fields(&json!({ "head": null })),
        with_fields(&json!({ "base": { "ref": "a" } })),
        without(golden("pull-request.json"), "html_url"),
    ] {
        let e = map_pr(Some(&bad), "github.com", HostedReviewState::None).unwrap_err();
        assert_eq!(e.code(), gitaverse_kernel::ErrorCode::ParseError, "{bad}");
    }
    // TS `mapPr(undefined)`: a missing payload.
    assert!(map_pr(None, "github.com", HostedReviewState::None).is_err());
}

#[test]
fn keeps_host_as_given_on_every_repo_id() {
    let pr = map_pr(
        Some(&golden("pull-request.json")),
        "ghe.example.com",
        HostedReviewState::None,
    )
    .unwrap();
    assert_eq!(pr.head.repo.unwrap().host, "ghe.example.com");
}

#[test]
fn survives_extreme_text_and_unicode() {
    let title = format!("{}\u{1F680}\u{0}", "T".repeat(300_000));
    let payload = with_fields(&json!({ "title": title }));
    let pr = map_pr(Some(&payload), "github.com", HostedReviewState::None).unwrap();
    assert_eq!(pr.title, title);
}

// ---- mapRepo, mapRepoId, mapUser -------------------------------------------------------------

#[test]
fn falls_back_to_full_name_when_owner_or_name_is_absent() {
    assert_eq!(
        map_repo_id(Some(&json!({ "full_name": "a/b" })), "h").unwrap(),
        HostedRepoId {
            host: "h".to_owned(),
            owner: "a".to_owned(),
            name: "b".to_owned(),
        }
    );
    assert_eq!(
        map_repo_id(Some(&json!({ "name": "b", "full_name": "a/b" })), "h")
            .unwrap()
            .owner,
        "a"
    );
    assert!(map_repo_id(Some(&json!({ "full_name": "nobar" })), "h").is_err());
    assert!(map_repo_id(Some(&json!(null)), "h").is_err());
    assert!(map_repo_id(Some(&json!({ "owner": { "login": "" }, "name": "x" })), "h").is_err());
    assert!(map_repo_id(Some(&json!({ "owner": { "login": "a" }, "name": "" })), "h").is_err());
}

#[test]
fn repository_without_urls_is_a_parse_error_empty_default_branch_is_null() {
    let repo = golden("repository.json");
    assert!(map_repo(Some(&without(repo.clone(), "html_url")), "h").is_err());
    assert!(map_repo(Some(&without(repo.clone(), "clone_url")), "h").is_err());
    assert!(map_repo(Some(&json!(null)), "h").is_err());
    let mut changed = repo;
    let o = changed.as_object_mut().unwrap();
    o.insert("default_branch".to_owned(), json!(""));
    o.insert("ssh_url".to_owned(), json!(""));
    o.insert("parent".to_owned(), json!({ "owner": null }));
    let r = map_repo(Some(&changed), "h").unwrap();
    assert_eq!(r.default_branch, None);
    assert_eq!(r.ssh_clone_url, None);
    assert_eq!(r.parent, None);
}

#[test]
fn users() {
    assert_eq!(
        map_user(Some(
            &json!({ "login": "a", "name": "A", "avatar_url": "u" })
        ))
        .unwrap(),
        HostedUser {
            login: "a".to_owned(),
            name: Some("A".to_owned()),
            avatar_url: Some("u".to_owned()),
        }
    );
    assert_eq!(
        map_user(Some(&json!({ "login": "a", "name": "", "avatar_url": "" }))).unwrap(),
        HostedUser {
            login: "a".to_owned(),
            ..HostedUser::default()
        }
    );
    assert!(map_user(Some(&json!({ "login": "" }))).is_err());
    assert!(map_user(None).is_err());
    assert_eq!(
        map_user_or_ghost(None),
        HostedUser {
            login: "ghost".to_owned(),
            ..HostedUser::default()
        }
    );
}

// ---- issues and helpers ----------------------------------------------------------------------

#[test]
fn issue_payload_essentials() {
    assert!(map_issue(Some(&json!({ "number": "x" }))).is_err());
    assert!(map_issue(Some(&json!({ "number": 3 }))).is_err());
    let issue = map_issue(Some(
        &json!({ "number": 3, "html_url": "u", "state": "weird", "user": null }),
    ))
    .unwrap();
    assert_eq!(issue.state, HostedIssueState::Open);
}

#[test]
fn is_pull_request_entry_detects_the_key() {
    assert!(is_pull_request_entry(&json!({ "pull_request": {} })));
    assert!(!is_pull_request_entry(&json!({})));
    assert!(!is_pull_request_entry(&json!(null)));
}

#[test]
fn seconds_reads_iso_dates() {
    assert_eq!(seconds(Some(&json!("2011-01-26T19:01:12Z"))), 1_296_068_472);
    assert_eq!(
        seconds(Some(&json!("2011-01-26T19:01:12.999Z"))),
        1_296_068_472
    );
    assert_eq!(seconds(Some(&json!("garbage"))), 0);
    assert_eq!(seconds(Some(&json!(null))), 0);
    assert_eq!(seconds(Some(&json!(12))), 0);
}

#[test]
fn rec_narrows_to_objects() {
    // TS `rec`: the mappers use `Value::as_object`.
    assert_eq!(json!({}).as_object(), Some(&JsonObject::new()));
    assert!(json!([]).as_object().is_none());
    assert!(json!(null).as_object().is_none());
    assert!(json!("x").as_object().is_none());
}

#[test]
fn review_state_of_maps_decisions() {
    assert_eq!(
        review_state_of(Some(&json!("APPROVED"))),
        HostedReviewState::Approved
    );
    assert_eq!(
        review_state_of(Some(&json!("CHANGES_REQUESTED"))),
        HostedReviewState::ChangesRequested
    );
    assert_eq!(
        review_state_of(Some(&json!("REVIEW_REQUIRED"))),
        HostedReviewState::ReviewRequired
    );
    assert_eq!(review_state_of(Some(&json!(null))), HostedReviewState::None);
    assert_eq!(
        review_state_of(Some(&json!("???"))),
        HostedReviewState::None
    );
}

#[test]
fn combine_ci_worst_wins_none_when_empty() {
    use HostedCiState::{Error, Failure, None, Pending, Success};
    assert_eq!(combine_ci(&[]), None);
    assert_eq!(combine_ci(&[Success, Success]), Success);
    assert_eq!(combine_ci(&[Success, Pending]), Pending);
    assert_eq!(combine_ci(&[Pending, Error]), Error);
    assert_eq!(combine_ci(&[Error, Failure, Success]), Failure);
}

fn ci_state() -> impl Strategy<Value = HostedCiState> {
    prop_oneof![
        Just(HostedCiState::Success),
        Just(HostedCiState::Failure),
        Just(HostedCiState::Pending),
        Just(HostedCiState::Error),
        Just(HostedCiState::None),
    ]
}

proptest! {
    #[test]
    fn combine_ci_is_order_independent_and_bounded_by_its_inputs(
        states in proptest::collection::vec(ci_state(), 0..=8),
    ) {
        let a = combine_ci(&states);
        let mut reversed = states.clone();
        reversed.reverse();
        prop_assert_eq!(combine_ci(&reversed), a);
        if states.is_empty() {
            prop_assert_eq!(a, HostedCiState::None);
        }
    }
}

#[test]
fn build_ci_status_combines_the_checks() {
    let check = HostedCiCheck {
        name: "x".to_owned(),
        state: HostedCiState::Failure,
        url: None,
        description: None,
    };
    let s = build_ci_status("abc", vec![check.clone()], Some("u".to_owned()));
    assert_eq!(
        s,
        HostedCiStatus {
            sha: "abc".to_owned(),
            state: HostedCiState::Failure,
            checks: vec![check],
            url: Some("u".to_owned()),
        }
    );
    assert_eq!(
        build_ci_status("abc", Vec::new(), None).state,
        HostedCiState::None
    );
}

#[test]
fn render_helper_fills_params() {
    let e = map_issue(Some(&json!({}))).unwrap_err();
    assert!(render(&e).contains("number"));
}
