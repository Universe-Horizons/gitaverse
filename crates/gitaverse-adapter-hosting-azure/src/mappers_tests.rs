//! Port of `mappers.test.ts`. Recorded payloads and goldens are read in place from the TS
//! package (`src/__fixtures__/recorded`, `src/__golden__`); `GOLDEN_RECORD=1` rewrites the
//! goldens as `expectGolden` does.

use std::fs;
use std::path::PathBuf;

use gitaverse_hosting_common::json::JsonObject;
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedPrState, HostedRepoId, HostedReviewState, HostedUser,
};
use gitaverse_test_support::golden::{assert_json_matches, golden_dir, read_json};
use gitaverse_test_support::ts_package_dir;
use gitaverse_testing::golden::is_recording_golden;
use proptest::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};

use crate::mappers::{
    MapEnv, branch_name, build_ci_status, combine_ci, is_closed_state, map_build,
    map_commit_status, map_identity_field, map_pull_request, map_repo, map_user, map_work_item,
    remote_to_id, review_state_of, split_tags, strip_user_info, value_objects,
};
use crate::remote_path::{AzureLocation, locate};

const PACKAGE: &str = "adapter-hosting-azure";

fn env() -> MapEnv {
    MapEnv {
        host: "dev.azure.com".into(),
        root: "https://dev.azure.com".into(),
    }
}

fn base() -> AzureLocation {
    let id = HostedRepoId {
        host: "dev.azure.com".into(),
        owner: "acme/Web".into(),
        name: "app".into(),
    };
    locate(&id, &env().root).unwrap()
}

/// A recorded response body (`__fixtures__/recorded/<name>.json`).
fn recorded(name: &str) -> Value {
    read_json(
        &ts_package_dir(PACKAGE)
            .join("src/__fixtures__/recorded")
            .join(format!("{name}.json")),
    )
}

fn obj(name: &str) -> JsonObject {
    recorded(name).as_object().cloned().unwrap_or_default()
}

fn as_obj(v: Value) -> JsonObject {
    v.as_object().cloned().unwrap()
}

/// Compares `actual` with `__golden__/<name>.expected.json` (TS `expectGolden`).
fn expect_golden<T: Serialize>(name: &str, actual: &T) {
    let file: PathBuf = golden_dir(PACKAGE, "").join(format!("{name}.expected.json"));
    if is_recording_golden() {
        let text = serde_json::to_string_pretty(actual).unwrap();
        fs::write(&file, format!("{text}\n")).unwrap();
        return;
    }
    assert!(
        file.is_file(),
        "missing golden {}; run with GOLDEN_RECORD=1",
        file.display()
    );
    assert_json_matches(name, actual, &read_json(&file));
}

#[test]
fn golden_maps_a_repository() {
    expect_golden("repository", &map_repo(&obj("repository"), "acme", &env()));
}

#[test]
fn golden_maps_a_public_fork_living_in_another_project_with_its_parent() {
    expect_golden(
        "repository-fork",
        &map_repo(&obj("repository-fork"), "acme", &env()),
    );
}

#[test]
fn golden_maps_an_active_pull_request_with_reviewers_labels_and_a_team_reviewer() {
    expect_golden(
        "pull-request-active",
        &map_pull_request(&obj("pull-request-active"), &base(), &env()),
    );
}

#[test]
fn golden_maps_a_completed_draft_fork_pull_request() {
    expect_golden(
        "pull-request-fork-completed",
        &map_pull_request(&obj("pull-request-fork-completed"), &base(), &env()),
    );
}

#[test]
fn golden_maps_an_abandoned_pull_request_whose_fork_was_deleted() {
    expect_golden(
        "pull-request-abandoned-deleted-fork",
        &map_pull_request(&obj("pull-request-abandoned-deleted-fork"), &base(), &env()),
    );
}

#[test]
fn golden_maps_a_work_item_with_html_description_tags_and_assignee() {
    expect_golden("work-item", &map_work_item(&obj("work-item"), &base()));
}

#[test]
fn golden_maps_a_work_item_with_legacy_string_identities_and_no_state_category() {
    expect_golden(
        "work-item-legacy",
        &map_work_item(&obj("work-item-legacy"), &base()),
    );
}

#[test]
fn golden_maps_the_ci_status_of_a_commit_latest_status_per_context_builds() {
    let statuses = recorded("commit-statuses");
    let builds = recorded("builds");
    let checks: Vec<Option<HostedCiCheck>> = value_objects(Some(&statuses))
        .into_iter()
        .map(map_commit_status)
        .collect();
    let mapped_builds: Vec<Option<HostedCiCheck>> = value_objects(Some(&builds))
        .into_iter()
        .map(map_build)
        .collect();
    let all: Vec<HostedCiCheck> = checks
        .iter()
        .chain(&mapped_builds)
        .flatten()
        .cloned()
        .collect();
    expect_golden(
        "ci-checks",
        &json!({ "checks": checks, "builds": mapped_builds, "combined": combine_ci(&all) }),
    );
}

fn pr_with(patch: &Value) -> Option<gitaverse_ports::HostedPullRequest> {
    let mut o = obj("pull-request-active");
    for (k, v) in patch.as_object().unwrap() {
        if v.is_null() {
            o.remove(k);
        } else {
            o.insert(k.clone(), v.clone());
        }
    }
    map_pull_request(&o, &base(), &env())
}

#[test]
fn requires_a_positive_integer_id() {
    for id in [json!(null), json!(0), json!(-1), json!(1.5), json!("7")] {
        assert!(pr_with(&json!({ "pullRequestId": id })).is_none(), "{id}");
    }
    let mut explicit_null = obj("pull-request-active");
    explicit_null.insert("pullRequestId".into(), Value::Null);
    assert!(map_pull_request(&explicit_null, &base(), &env()).is_none());
}

#[test]
fn tolerates_a_nearly_empty_payload() {
    let p = map_pull_request(&as_obj(json!({ "pullRequestId": 5 })), &base(), &env()).unwrap();
    assert_eq!(p.number, 5);
    assert_eq!(p.title, "");
    assert_eq!(p.body, "");
    assert_eq!(p.state, HostedPrState::Open);
    assert!(!p.draft);
    assert!(p.labels.is_empty());
    assert!(p.reviewers.is_empty());
    assert_eq!(p.review_state, HostedReviewState::None);
    assert_eq!(p.mergeable, None);
    assert_eq!(p.created_at, 0);
    assert_eq!(p.head.sha, "0".repeat(40));
    assert_eq!(p.author.login, "unknown");
}

#[test]
fn maps_status_to_state() {
    for (status, state) in [
        ("active", HostedPrState::Open),
        ("completed", HostedPrState::Merged),
        ("abandoned", HostedPrState::Closed),
        ("somethingNew", HostedPrState::Open),
    ] {
        assert_eq!(
            pr_with(&json!({ "status": status })).unwrap().state,
            state,
            "{status}"
        );
    }
}

#[test]
fn maps_merge_status_to_mergeable_for_open_pull_requests() {
    for (merge_status, expected) in [
        ("succeeded", Some(true)),
        ("conflicts", Some(false)),
        ("failure", Some(false)),
        ("rejectedByPolicy", Some(false)),
        ("queued", None),
        ("notSet", None),
    ] {
        assert_eq!(
            pr_with(&json!({ "mergeStatus": merge_status }))
                .unwrap()
                .mergeable,
            expected,
            "{merge_status}"
        );
    }
}

#[test]
fn does_not_report_mergeability_for_closed_pull_requests() {
    let p = pr_with(&json!({ "status": "completed", "closedDate": "2024-03-01T10:00:00Z" }));
    assert_eq!(p.unwrap().mergeable, None);
}

#[test]
fn builds_the_web_url_from_the_location_not_from_api_urls() {
    assert_eq!(
        pr_with(&json!({})).unwrap().web_url,
        "https://dev.azure.com/acme/Web/_git/app/pullrequest/1234"
    );
}

#[test]
fn has_no_checkout_ref_assignees_or_credentials_in_clone_urls() {
    let p = pr_with(&json!({})).unwrap();
    assert_eq!(p.checkout_ref, None);
    let json = serde_json::to_value(&p).unwrap();
    assert!(json.get("checkoutRef").is_none());
    assert!(p.assignees.is_empty());
    assert!(!json.to_string().contains("acme@"));
}

#[test]
fn drops_inactive_labels_and_team_reviewers_from_the_lists() {
    let p = pr_with(&json!({})).unwrap();
    assert_eq!(p.labels, ["ui"]);
    let logins: Vec<&str> = p.reviewers.iter().map(|r| r.login.as_str()).collect();
    assert_eq!(logins, ["grace@example.com", "alan@example.com"]);
}

#[test]
fn names_the_fork_on_the_head_side_and_none_when_the_fork_is_unresolvable() {
    let fork = map_pull_request(&obj("pull-request-fork-completed"), &base(), &env()).unwrap();
    assert_eq!(
        fork.head.repo,
        Some(HostedRepoId {
            host: "dev.azure.com".into(),
            owner: "acme/Other Project".into(),
            name: "app-fork".into(),
        })
    );
    let gone =
        map_pull_request(&obj("pull-request-abandoned-deleted-fork"), &base(), &env()).unwrap();
    assert_eq!(gone.head.clone_url, None);
    assert_eq!(gone.head.repo, None);
}

fn votes(v: &[i64]) -> Vec<JsonObject> {
    v.iter()
        .map(|vote| as_obj(json!({ "vote": vote })))
        .collect()
}

fn review_state(v: &[i64]) -> HostedReviewState {
    let objs = votes(v);
    let refs: Vec<&JsonObject> = objs.iter().collect();
    review_state_of(&refs)
}

#[test]
fn votes_to_review_state() {
    use HostedReviewState::{Approved, ChangesRequested, ReviewRequired};
    let table: [(&[i64], HostedReviewState); 9] = [
        (&[], HostedReviewState::None),
        (&[0], ReviewRequired),
        (&[0, 0], ReviewRequired),
        (&[10], Approved),
        (&[5], Approved),
        (&[10, 0], Approved),
        (&[10, -5], ChangesRequested),
        (&[-10], ChangesRequested),
        (&[-5, 10, 10], ChangesRequested),
    ];
    for (v, expected) in table {
        assert_eq!(review_state(v), expected, "{v:?}");
    }
}

proptest! {
    #[test]
    fn a_negative_vote_always_wins_an_approval_needs_no_negative(
        v in proptest::collection::vec(prop_oneof![Just(-10_i64), Just(-5), Just(0), Just(5), Just(10)], 0..=8)
    ) {
        let s = review_state(&v);
        let expected = if v.is_empty() {
            HostedReviewState::None
        } else if v.iter().any(|x| *x < 0) {
            HostedReviewState::ChangesRequested
        } else if v.iter().any(|x| *x > 0) {
            HostedReviewState::Approved
        } else {
            HostedReviewState::ReviewRequired
        };
        prop_assert_eq!(s, expected);
    }
}

#[test]
fn map_repo_needs_a_name_and_a_project() {
    assert!(map_repo(&as_obj(json!({ "name": "x" })), "acme", &env()).is_none());
    assert!(
        map_repo(
            &as_obj(json!({ "project": { "name": "p" } })),
            "acme",
            &env()
        )
        .is_none()
    );
}

#[test]
fn treats_empty_repositories_no_default_branch_and_non_public_projects_as_private() {
    let r = map_repo(
        &as_obj(json!({ "name": "x", "project": { "name": "p" } })),
        "acme",
        &env(),
    )
    .unwrap();
    assert_eq!(r.default_branch, None);
    assert!(r.private);
    assert!(!r.fork);
    assert_eq!(r.parent, None);
    assert_eq!(r.updated_at, 0);
    assert_eq!(r.ssh_clone_url, None);
    assert_eq!(r.web_url, "https://dev.azure.com/acme/p/_git/x");
}

#[test]
fn uses_the_server_host_and_root_of_self_hosted_connections() {
    let server = MapEnv {
        host: "tfs.example.com".into(),
        root: "https://tfs.example.com/tfs".into(),
    };
    let r = map_repo(
        &as_obj(json!({ "name": "x", "project": { "name": "p" } })),
        "DefaultCollection",
        &server,
    )
    .unwrap();
    assert_eq!(
        r.id,
        HostedRepoId {
            host: "tfs.example.com".into(),
            owner: "DefaultCollection/p".into(),
            name: "x".into(),
        }
    );
    assert_eq!(
        r.web_url,
        "https://tfs.example.com/tfs/DefaultCollection/p/_git/x"
    );
}

#[test]
fn strips_branch_prefixes() {
    assert_eq!(branch_name("refs/heads/a/b"), "a/b");
    assert_eq!(branch_name("refs/tags/v1"), "refs/tags/v1");
    assert_eq!(branch_name("plain"), "plain");
}

#[test]
fn strips_user_info_from_urls_and_leaves_non_urls_alone() {
    assert_eq!(
        strip_user_info("https://acme:secret@dev.azure.com/acme/p/_git/r"),
        "https://dev.azure.com/acme/p/_git/r"
    );
    assert_eq!(strip_user_info("not a url"), "not a url");
}

fn user(login: &str, name: Option<&str>, avatar: Option<&str>) -> HostedUser {
    HostedUser {
        login: login.into(),
        name: name.map(str::to_owned),
        avatar_url: avatar.map(str::to_owned),
    }
}

#[test]
fn parses_users_from_identity_objects_and_strings() {
    assert_eq!(
        map_user(Some(&as_obj(
            json!({ "uniqueName": "a@b.c", "displayName": "Ann", "imageUrl": "u" })
        ))),
        Some(user("a@b.c", Some("Ann"), Some("u")))
    );
    assert_eq!(
        map_user(Some(&as_obj(json!({ "displayName": "Only Name" })))),
        Some(user("Only Name", None, None))
    );
    assert_eq!(map_user(Some(&JsonObject::new())), None);
    assert_eq!(map_user(None), None);
    assert_eq!(
        map_identity_field(Some(&json!("Ann <a@b.c>"))),
        Some(user("a@b.c", Some("Ann"), None))
    );
    assert_eq!(
        map_identity_field(Some(&json!("<a@b.c>"))),
        Some(user("a@b.c", None, None))
    );
    assert_eq!(
        map_identity_field(Some(&json!("plain"))),
        Some(user("plain", None, None))
    );
    assert_eq!(map_identity_field(Some(&json!("  "))), None);
    assert_eq!(map_identity_field(Some(&json!(5))), None);
}

#[test]
fn resolves_clone_urls_to_repository_ids_https_ssh_junk() {
    let app = HostedRepoId {
        host: "dev.azure.com".into(),
        owner: "acme/Web".into(),
        name: "app".into(),
    };
    assert_eq!(
        remote_to_id(Some("https://acme@dev.azure.com/acme/Web/_git/app"), &env()),
        Some(app.clone())
    );
    assert_eq!(
        remote_to_id(Some("ssh://git@ssh.dev.azure.com/v3/acme/Web/app"), &env()),
        Some(app)
    );
    assert_eq!(remote_to_id(Some("nonsense"), &env()), None);
    assert_eq!(remote_to_id(None, &env()), None);
}

#[test]
fn classifies_work_item_states_by_category_then_by_name() {
    assert!(is_closed_state(Some("Active"), Some("Completed")));
    assert!(!is_closed_state(Some("Done"), Some("InProgress")));
    assert!(is_closed_state(Some("Resolved"), None));
    assert!(is_closed_state(Some("CLOSED"), None));
    assert!(!is_closed_state(Some("Active"), None));
    assert!(!is_closed_state(None, None));
}

#[test]
fn splits_tags_trimming_and_de_duplicating() {
    assert_eq!(split_tags(Some("a; b;c;  ;a")), ["a", "b", "c"]);
    assert!(split_tags(None).is_empty());
    assert!(split_tags(Some("")).is_empty());
}

#[test]
fn hides_work_items_of_other_projects_and_malformed_items() {
    let item = |v: Value| map_work_item(&as_obj(v), &base());
    assert!(item(json!({ "id": 1, "fields": { "System.TeamProject": "Other" } })).is_none());
    assert!(item(json!({ "id": 1 })).is_none());
    assert!(item(json!({ "fields": {} })).is_none());
    assert_eq!(
        item(json!({ "id": 1, "fields": { "System.TeamProject": "web" } }))
            .unwrap()
            .number,
        1
    );
}

#[test]
fn combines_ci_states_by_severity() {
    let c = |states: &[HostedCiState]| -> Vec<HostedCiCheck> {
        states
            .iter()
            .map(|s| HostedCiCheck {
                name: format!("{s:?}"),
                state: *s,
                url: None,
                description: None,
            })
            .collect()
    };
    use HostedCiState::{Error, Failure, Pending, Success};
    assert_eq!(combine_ci(&[]), HostedCiState::None);
    assert_eq!(combine_ci(&c(&[Success, Success])), Success);
    assert_eq!(combine_ci(&c(&[Success, Pending])), Pending);
    assert_eq!(combine_ci(&c(&[Pending, Error])), Error);
    assert_eq!(combine_ci(&c(&[Error, Failure, Success])), Failure);
    let status = build_ci_status("abc", Vec::new(), None);
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({ "sha": "abc", "state": "none", "checks": [], "url": null })
    );
}

#[test]
fn skips_statuses_and_builds_it_cannot_interpret() {
    assert_eq!(
        map_commit_status(&as_obj(json!({ "state": "notSet" }))),
        None
    );
    assert_eq!(
        map_commit_status(&as_obj(json!({ "state": "pending" }))),
        Some(HostedCiCheck {
            name: "status".into(),
            state: HostedCiState::Pending,
            url: None,
            description: None,
        })
    );
    assert_eq!(
        map_build(&as_obj(
            json!({ "status": "completed", "result": "succeeded" })
        )),
        None
    );
    assert_eq!(
        map_build(&as_obj(
            json!({ "buildNumber": "1", "status": "completed", "result": "partiallySucceeded" })
        ))
        .unwrap()
        .state,
        HostedCiState::Failure
    );
    assert_eq!(
        map_build(&as_obj(
            json!({ "buildNumber": "1", "status": "notStarted" })
        ))
        .unwrap()
        .state,
        HostedCiState::Pending
    );
}

#[test]
fn value_objects_ignores_malformed_collections() {
    assert!(value_objects(None).is_empty());
    assert!(value_objects(Some(&json!({ "value": "x" }))).is_empty());
    assert_eq!(
        value_objects(Some(&json!({ "value": [1, { "a": 1 }, null] }))),
        [json!({ "a": 1 }).as_object().unwrap()]
    );
}
