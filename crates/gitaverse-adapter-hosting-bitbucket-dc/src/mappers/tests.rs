//! Port of `mappers.test.ts`; the golden cases read `src/__golden__` of the TS package in place.

use gitaverse_test_support::golden::golden_dir;
use serde_json::{Value, json};

use super::*;

fn read(name: &str) -> Value {
    let path = golden_dir("adapter-hosting-bitbucket-dc", "").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

fn mc() -> MapContext {
    MapContext {
        host: "git.corp.example:8443".to_owned(),
        root: "https://git.corp.example:8443/stash".to_owned(),
    }
}

fn check(c: HostedCiState) -> HostedCiCheck {
    HostedCiCheck {
        name: serde_json::to_value(c)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned(),
        state: c,
        url: None,
        description: None,
    }
}

// --- golden mapping of the 1.0 model ----------------------------------------------------------

#[test]
fn maps_a_personal_fork_repository_userinfo_stripped_browse_suffix_removed() {
    let repo = map_repo(Some(&read("repo.input.json")), &mc()).unwrap();
    assert_eq!(
        serde_json::to_value(repo).unwrap(),
        read("repo.expected.json")
    );
}

#[test]
fn maps_an_open_pull_request_from_a_personal_fork() {
    let pr = map_pull_request(Some(&read("pr-open.input.json")), &mc()).unwrap();
    assert_eq!(
        serde_json::to_value(pr).unwrap(),
        read("pr-open.expected.json")
    );
}

#[test]
fn maps_a_merged_draft_pull_request_whose_fork_is_gone() {
    let pr = map_pull_request(Some(&read("pr-merged-deleted-fork.input.json")), &mc()).unwrap();
    assert_eq!(
        serde_json::to_value(pr).unwrap(),
        read("pr-merged-deleted-fork.expected.json")
    );
}

// --- mapRepo ----------------------------------------------------------------------------------

fn minimal() -> Value {
    json!({ "slug": "s", "project": { "key": "K" } })
}

#[test]
fn falls_back_to_built_links_private_no_parent() {
    let r = map_repo(Some(&minimal()), &mc()).unwrap();
    assert!(r.private);
    assert!(!r.fork);
    assert_eq!(r.parent, None);
    assert_eq!(
        r.web_url,
        "https://git.corp.example:8443/stash/projects/K/repos/s"
    );
    assert_eq!(
        r.https_clone_url,
        "https://git.corp.example:8443/stash/scm/k/s.git"
    );
    assert_eq!(r.ssh_clone_url, None);
    assert_eq!(r.description, "");
}

#[test]
fn a_public_repository_is_not_private() {
    let mut raw = minimal();
    raw["public"] = json!(true);
    assert!(!map_repo(Some(&raw), &mc()).unwrap().private);
}

#[test]
fn rejects_a_repository_with_a_missing_part() {
    for (name, raw) in [
        ("not an object", json!("x")),
        ("no project", json!({ "slug": "s" })),
        ("no slug", json!({ "project": { "key": "K" } })),
        (
            "empty key",
            json!({ "slug": "s", "project": { "key": "" } }),
        ),
    ] {
        assert!(map_repo(Some(&raw), &mc()).is_err(), "{name}");
    }
}

// --- mapPullRequest rejects broken input ------------------------------------------------------

fn pr_open() -> Value {
    read("pr-open.input.json")
}

fn with(field: &str, value: Option<Value>) -> Value {
    let mut raw = pr_open();
    let o = raw.as_object_mut().unwrap();
    match value {
        Some(v) => {
            o.insert(field.to_owned(), v);
        }
        None => {
            o.remove(field);
        }
    }
    raw
}

#[test]
fn map_pull_request_rejects_broken_input() {
    for (name, raw) in [
        ("unknown state", with("state", Some(json!("WEIRD")))),
        ("zero id", with("id", Some(json!(0)))),
        ("fractional id", with("id", Some(json!(1.5)))),
        ("missing title", with("title", None)),
        ("missing fromRef", with("fromRef", None)),
        (
            "missing latestCommit",
            with("toRef", Some(json!({ "id": "refs/heads/main" }))),
        ),
        ("missing author", with("author", None)),
        (
            "reviewers not an array",
            with("reviewers", Some(json!("x"))),
        ),
    ] {
        assert!(map_pull_request(Some(&raw), &mc()).is_err(), "{name}");
    }
}

#[test]
fn a_declined_pull_request_is_closed_and_has_no_merged_at() {
    let mut raw = with("state", Some(json!("DECLINED")));
    raw["closedDate"] = json!(1);
    let p = map_pull_request(Some(&raw), &mc()).unwrap();
    assert_eq!(p.state, HostedPrState::Closed);
    assert_eq!(p.merged_at, None);
    assert_eq!(p.mergeable, None);
}

#[test]
fn defaults_updated_at_to_created_at_and_tolerates_missing_reviewers() {
    let mut raw = with("reviewers", None);
    raw.as_object_mut().unwrap().remove("updatedDate");
    let p = map_pull_request(Some(&raw), &mc()).unwrap();
    assert_eq!(p.updated_at, p.created_at);
    assert_eq!(p.reviewers, []);
    assert_eq!(p.review_state, HostedReviewState::None);
}

#[test]
fn uses_the_ref_id_when_display_id_is_absent_and_strips_refs_heads() {
    let raw = with(
        "fromRef",
        Some(json!({ "id": "refs/heads/a/b", "latestCommit": "abc1234" })),
    );
    let p = map_pull_request(Some(&raw), &mc()).unwrap();
    assert_eq!(p.head.ref_name, "a/b");
}

// --- mapUser ----------------------------------------------------------------------------------

#[test]
fn prefers_name_keeps_slug_makes_relative_avatars_absolute() {
    let u = map_user(
        Some(&json!({
            "name": "Ann.B", "slug": "ann.b", "displayName": "Ann",
            "avatarUrl": "/users/ann/avatar.png?s=48"
        })),
        &mc(),
        "user",
    )
    .unwrap();
    assert_eq!(
        u,
        DcUser {
            login: "Ann.B".to_owned(),
            slug: "ann.b".to_owned(),
            name: Some("Ann".to_owned()),
            avatar_url: Some(
                "https://git.corp.example:8443/stash/users/ann/avatar.png?s=48".to_owned()
            ),
        }
    );
}

#[test]
fn falls_back_to_slug_then_email_and_rejects_a_nameless_user() {
    let login = |v: Value| map_user(Some(&v), &mc(), "user").map(|u| u.login);
    assert_eq!(login(json!({ "slug": "s" })).unwrap(), "s");
    assert_eq!(login(json!({ "emailAddress": "a@b.c" })).unwrap(), "a@b.c");
    assert!(login(json!({})).is_err());
    assert!(login(Value::Null).is_err());
}

#[test]
fn ignores_a_javascript_or_empty_avatar() {
    let avatar = |v: Value| map_user(Some(&v), &mc(), "user").unwrap().avatar_url;
    assert_eq!(
        avatar(json!({ "name": "a", "avatarUrl": "javascript:1" })),
        None
    );
    assert_eq!(avatar(json!({ "name": "a", "avatarUrl": "" })), None);
}

// --- review and merge state -------------------------------------------------------------------

#[test]
fn aggregates_reviewers() {
    let state = |v: Value| review_state_of(v.as_array().unwrap());
    assert_eq!(state(json!([])), HostedReviewState::None);
    assert_eq!(
        state(json!([{ "status": "APPROVED" }, { "approved": true }])),
        HostedReviewState::Approved
    );
    assert_eq!(
        state(json!([{ "status": "APPROVED" }, { "status": "UNAPPROVED" }])),
        HostedReviewState::ReviewRequired
    );
    assert_eq!(
        state(json!([{ "status": "APPROVED" }, { "status": "NEEDS_WORK" }])),
        HostedReviewState::ChangesRequested
    );
}

#[test]
fn reads_the_merge_outcome() {
    let of = |v: Value| mergeable_of(v.as_object());
    assert_eq!(
        of(json!({ "mergeResult": { "outcome": "CLEAN" } })),
        Some(true)
    );
    assert_eq!(
        of(json!({ "mergeResult": { "outcome": "CONFLICTED" } })),
        Some(false)
    );
    assert_eq!(of(json!({ "mergeResult": { "outcome": "UNKNOWN" } })), None);
    assert_eq!(mergeable_of(None), None);
}

// --- CI mapping -------------------------------------------------------------------------------

#[test]
fn maps_build_states() {
    assert_eq!(ci_state_of(Some("SUCCESSFUL")), HostedCiState::Success);
    assert_eq!(ci_state_of(Some("FAILED")), HostedCiState::Failure);
    assert_eq!(ci_state_of(Some("INPROGRESS")), HostedCiState::Pending);
    assert_eq!(ci_state_of(Some("CANCELLED")), HostedCiState::Error);
    assert_eq!(ci_state_of(None), HostedCiState::Error);
}

#[test]
fn maps_a_check_falling_back_to_the_key_and_dropping_non_http_urls() {
    assert_eq!(
        map_ci_check(&json!({
            "state": "FAILED", "key": "k1", "url": "javascript:alert(1)", "description": "boom"
        }))
        .unwrap(),
        HostedCiCheck {
            name: "k1".to_owned(),
            state: HostedCiState::Failure,
            url: None,
            description: Some("boom".to_owned()),
        }
    );
    assert!(map_ci_check(&json!({ "state": "FAILED" })).is_err());
}

#[test]
fn combines_with_failure_over_error_over_pending_over_success() {
    use HostedCiState::{Error, Failure, Pending, Success};
    assert_eq!(combine_ci(&[]), HostedCiState::None);
    assert_eq!(combine_ci(&[check(Success)]), Success);
    assert_eq!(combine_ci(&[check(Success), check(Pending)]), Pending);
    assert_eq!(combine_ci(&[check(Pending), check(Error)]), Error);
    assert_eq!(
        combine_ci(&[check(Error), check(Failure), check(Success)]),
        Failure
    );
    assert_eq!(
        build_ci_status("abc", vec![check(Success)], "https://x/y".to_owned()),
        HostedCiStatus {
            sha: "abc".to_owned(),
            state: Success,
            checks: vec![check(Success)],
            url: Some("https://x/y".to_owned()),
        }
    );
}
