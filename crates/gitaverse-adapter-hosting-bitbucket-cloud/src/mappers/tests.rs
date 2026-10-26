//! Port of `mappers.test.ts`. The golden payloads are read in place from
//! `packages/adapter-hosting-bitbucket-cloud/src/__golden__`.

use gitaverse_test_support::golden::{assert_json_matches, golden_dir, read_json};
use serde_json::{Value, json};

use super::*;

const PACKAGE: &str = "adapter-hosting-bitbucket-cloud";

fn golden(name: &str) -> Value {
    read_json(&golden_dir(PACKAGE, "").join(name))
}

fn obj(v: &Value) -> &JsonObject {
    v.as_object().unwrap()
}

fn id(host: &str, owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: host.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn maps_a_recorded_pull_request_ignoring_unknown_fields() {
    let pr = map_pull_request("bitbucket.org", obj(&golden("pull-request.json"))).unwrap();
    assert_json_matches("pull-request", &pr, &golden("pull-request.expected.json"));
}

#[test]
fn maps_a_recorded_repository_null_description_no_main_branch_credentials_in_clone_url() {
    let repo = map_repo("bitbucket.org", obj(&golden("repository.json"))).unwrap();
    assert_json_matches("repository", &repo, &golden("repository.expected.json"));
}

#[test]
fn splits_full_names_on_the_last_slash_and_rejects_malformed_ones() {
    assert_eq!(
        repo_id_of_full_name("h", Some("a/b")),
        Some(id("h", "a", "b"))
    );
    assert_eq!(
        repo_id_of_full_name("h", Some("{uuid}/b")),
        Some(id("h", "{uuid}", "b"))
    );
    for bad in [None, Some(""), Some("a"), Some("/b"), Some("a/")] {
        assert_eq!(repo_id_of_full_name("h", bad), None, "{bad:?}");
    }
    assert_eq!(
        https_clone_url(&id("bitbucket.org", "a", "b")),
        "https://bitbucket.org/a/b.git"
    );
}

#[test]
fn strip_user_info_removes_user_and_password_leaves_other_text_alone() {
    assert_eq!(
        strip_user_info("https://ann:pw@bitbucket.org/a/b.git"),
        "https://bitbucket.org/a/b.git"
    );
    assert_eq!(
        strip_user_info("https://ann@bitbucket.org/a/b.git"),
        "https://bitbucket.org/a/b.git"
    );
    assert_eq!(
        strip_user_info("git@bitbucket.org:a/b.git"),
        "git@bitbucket.org:a/b.git"
    );
}

#[test]
fn prefers_nickname_then_username_display_name_account_id_uuid() {
    let login = |v: Value| map_user(v.as_object()).map(|u| u.login);
    assert_eq!(
        login(json!({ "nickname": "n", "username": "u", "display_name": "D" })).as_deref(),
        Some("n")
    );
    assert_eq!(login(json!({ "username": "u" })).as_deref(), Some("u"));
    assert_eq!(login(json!({ "display_name": "D" })).as_deref(), Some("D"));
    assert_eq!(login(json!({ "account_id": "a" })).as_deref(), Some("a"));
    assert_eq!(login(json!({ "uuid": "{x}" })).as_deref(), Some("{x}"));
    assert_eq!(map_user(json!({}).as_object()), None);
    assert_eq!(map_user(json!({ "nickname": "" }).as_object()), None);
    assert_eq!(map_user(None), None);
    assert_eq!(
        map_user(json!({ "nickname": "n", "display_name": "n" }).as_object()),
        Some(HostedUser {
            login: "n".to_owned(),
            name: None,
            avatar_url: None
        })
    );
}

#[test]
fn pull_request_states() {
    let states: Vec<HostedPrState> = [
        Some("OPEN"),
        Some("MERGED"),
        Some("DECLINED"),
        Some("SUPERSEDED"),
        Some("merged"),
        Some("x"),
        None,
    ]
    .into_iter()
    .map(map_pr_state)
    .collect();
    assert_eq!(
        states,
        [
            HostedPrState::Open,
            HostedPrState::Merged,
            HostedPrState::Closed,
            HostedPrState::Closed,
            HostedPrState::Merged,
            HostedPrState::Open,
            HostedPrState::Open,
        ]
    );
}

#[test]
fn issue_states() {
    for s in [
        Some("new"),
        Some("open"),
        Some("on hold"),
        Some("weird"),
        None,
    ] {
        assert_eq!(map_issue_state(s), HostedIssueState::Open, "{s:?}");
    }
    for s in [
        "resolved",
        "duplicate",
        "invalid",
        "wontfix",
        "closed",
        "RESOLVED",
    ] {
        assert_eq!(map_issue_state(Some(s)), HostedIssueState::Closed, "{s}");
    }
}

#[test]
fn review_state() {
    let r = |state: Option<&str>, approved: bool, role: &str| json!({ "role": role, "state": state, "approved": approved });
    let of = |ps: &[Value]| {
        let objs: Vec<&JsonObject> = ps.iter().map(obj).collect();
        review_state_of(&objs)
    };
    assert_eq!(of(&[]), HostedReviewState::None);
    assert_eq!(
        of(&[r(None, false, "PARTICIPANT")]),
        HostedReviewState::None
    );
    assert_eq!(
        of(&[r(None, true, "PARTICIPANT")]),
        HostedReviewState::Approved
    );
    assert_eq!(
        of(&[
            r(Some("approved"), true, "REVIEWER"),
            r(None, false, "REVIEWER")
        ]),
        HostedReviewState::ReviewRequired
    );
    assert_eq!(
        of(&[
            r(Some("approved"), true, "REVIEWER"),
            r(Some("approved"), true, "REVIEWER")
        ]),
        HostedReviewState::Approved
    );
    assert_eq!(
        of(&[
            r(Some("approved"), true, "REVIEWER"),
            r(Some("changes_requested"), false, "REVIEWER")
        ]),
        HostedReviewState::ChangesRequested
    );
    assert_eq!(
        of(&[
            r(None, false, "PARTICIPANT"),
            r(Some("changes_requested"), false, "PARTICIPANT")
        ]),
        HostedReviewState::ChangesRequested
    );
}

#[test]
fn ci_states() {
    let states: Vec<HostedCiState> = [
        Some("SUCCESSFUL"),
        Some("FAILED"),
        Some("INPROGRESS"),
        Some("STOPPED"),
        Some("other"),
        None,
    ]
    .into_iter()
    .map(map_ci_state)
    .collect();
    assert_eq!(
        states,
        [
            HostedCiState::Success,
            HostedCiState::Failure,
            HostedCiState::Pending,
            HostedCiState::Error,
            HostedCiState::Error,
            HostedCiState::Error,
        ]
    );
    assert_eq!(combine_ci(&[]), HostedCiState::None);
}

#[test]
fn a_pull_request_without_an_id_is_dropped_missing_parts_get_safe_defaults() {
    assert_eq!(map_pull_request("h", obj(&json!({}))), None);
    let pr = map_pull_request("h", obj(&json!({ "id": 3 }))).unwrap();
    assert_eq!(pr.number, 3);
    assert_eq!(pr.title, "");
    assert_eq!(pr.body, "");
    assert_eq!(pr.state, HostedPrState::Open);
    assert_eq!(pr.author.login, "unknown");
    assert_eq!(
        pr.head,
        HostedPrSide {
            ref_name: String::new(),
            sha: String::new(),
            repo: None,
            clone_url: None
        }
    );
    assert_eq!(pr.created_at, 0);
    assert_eq!(pr.web_url, "https://h");
}

#[test]
fn issues_without_reporter_or_links_get_defaults() {
    let repo = id("h", "o", "n");
    assert_eq!(map_issue("h", &repo, obj(&json!({}))), None);
    let i = map_issue("h", &repo, obj(&json!({ "id": 7 }))).unwrap();
    assert_eq!(i.key, "#7");
    assert_eq!(i.web_url, "https://h/o/n/issues/7");
    assert_eq!(i.author.login, "unknown");
    assert_eq!(i.assignees.len(), 0);
}

#[test]
fn ci_status_keeps_the_newest_entry_per_key_and_falls_back_to_the_name() {
    let statuses = [
        json!({ "key": "k", "name": "First", "state": "FAILED", "created_on": "2024-01-01T00:00:00Z" }),
        json!({
            "key": "k",
            "name": "Second",
            "state": "SUCCESSFUL",
            "created_on": "2024-01-02T00:00:00Z",
            "description": "",
        }),
        json!({ "name": "noKey", "state": "INPROGRESS" }),
    ];
    let objs: Vec<&JsonObject> = statuses.iter().map(obj).collect();
    let s = map_ci_status("abc", &objs, "u");
    let rows: Vec<(&str, HostedCiState, Option<&str>)> = s
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state, c.url.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            ("Second", HostedCiState::Success, None),
            ("noKey", HostedCiState::Pending, None),
        ]
    );
    assert_eq!(s.checks[0].description, None);
    assert_eq!(s.state, HostedCiState::Pending);
    assert_eq!(s.url.as_deref(), Some("u"));
}
