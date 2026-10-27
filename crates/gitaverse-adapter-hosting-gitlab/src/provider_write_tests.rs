//! Port of `provider.write.test.ts`: repository and fork creation, merge request creation,
//! merge (head guard, squash, rebase), reviews, issue writes and SSH keys.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{
    HostedDiffSide, HostedForkSpec, HostedIssuePatch, HostedIssueSpec, HostedIssueState,
    HostedMergeMethod, HostedMergeSpec, HostedPrHead, HostedPrSpec, HostedRepoId, HostedRepoSpec,
    HostedReviewComment, HostedReviewEvent, HostedReviewSpec, HttpMethod,
};
use gitaverse_testing::{HttpMatcher, HttpRouteAnswer};
use serde_json::{Value, json};
use url::Url;

use crate::test_harness::{
    Harness, PROJECT_API, body_of, code, detail_bool, detail_int, detail_str, error, harness, json,
    json_text, payload_text, record_logs, rendered, repo_id, run, settle, value, with, with_script,
};

const HEAD: &str = "b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3";

fn none() -> CallOptions {
    CallOptions::default()
}

fn mr() -> String {
    format!("{PROJECT_API}/merge_requests")
}

fn spec() -> HostedPrSpec {
    HostedPrSpec {
        title: "Add retry".to_owned(),
        body: "Body ✓".to_owned(),
        head: HostedPrHead {
            branch: "feature/retry".to_owned(),
            repo: None,
        },
        base: "main".to_owned(),
        draft: false,
        ..HostedPrSpec::default()
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn repo_with(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "gitlab.com".to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

/// `GET users?username=` answers ann (1) and bob (2).
fn users(h: &Harness) {
    h.http.fake.route(
        HttpMatcher::predicate(|r| {
            Url::parse(&r.url)
                .unwrap()
                .path()
                .ends_with("/api/v4/users")
        }),
        HttpRouteAnswer::from_fn(|r| {
            let url = Url::parse(&r.url).unwrap();
            let name = url
                .query_pairs()
                .find(|(k, _)| k == "username")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            let id = match name.as_str() {
                "ann" => Some(1),
                "bob" => Some(2),
                _ => None,
            };
            let list = id.map_or_else(|| json!([]), |id| json!([{ "id": id, "username": name }]));
            json(200, &list).into()
        }),
    );
}

fn repo_spec(name: &str, private: bool) -> HostedRepoSpec {
    HostedRepoSpec {
        name: name.to_owned(),
        private,
        ..HostedRepoSpec::default()
    }
}

// --- createRepo and forks.create ------------------------------------------------------------------

#[test]
fn creates_a_repository_in_the_user_namespace() {
    let h = harness();
    h.route(
        HttpMethod::Post,
        "projects",
        json_text(201, &payload_text("project")),
    );
    let r = value(run(h.provider.create_repo(
        &HostedRepoSpec {
            name: "app".to_owned(),
            description: Some("The app".to_owned()),
            private: true,
            initialize: true,
            owner: None,
        },
        &none(),
    )));
    assert_eq!(r.id.name, "app");
    assert_eq!(
        h.last_body(),
        json!({
            "name": "app",
            "path": "app",
            "visibility": "private",
            "initialize_with_readme": true,
            "description": "The app"
        })
    );
    assert_eq!(h.last_headers()["content-type"], "application/json");
}

#[test]
fn creates_in_a_group_by_namespace_id_and_maps_duplicates_and_validation_errors() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        "namespaces/acme%2Fplatform",
        json(200, &json!({ "id": 7 })),
    );
    h.route(
        HttpMethod::Post,
        "projects",
        json_text(201, &payload_text("project")),
    );
    value(run(h.provider.create_repo(
        &HostedRepoSpec {
            owner: Some("acme/platform".to_owned()),
            ..repo_spec("app", false)
        },
        &none(),
    )));
    let body = h.last_body();
    assert_eq!(body["namespace_id"], json!(7));
    assert_eq!(body["visibility"], json!("public"));
    assert_eq!(body["initialize_with_readme"], json!(false));

    h.route(
        HttpMethod::Post,
        "projects",
        json(
            400,
            &json!({ "message": { "name": ["has already been taken"] } }),
        ),
    );
    let dup = error(run(h
        .provider
        .create_repo(&repo_spec("app", true), &none())));
    assert_eq!(dup.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&dup, "reason"), Some("alreadyExists"));
    h.route(
        HttpMethod::Post,
        "projects",
        json(400, &json!({ "message": { "path": ["is invalid"] } })),
    );
    assert_eq!(
        code(&run(h
            .provider
            .create_repo(&repo_spec("???", true), &none()))),
        "InvalidArgument"
    );
}

#[test]
fn validates_the_name_and_namespace() {
    let h = harness();
    assert_eq!(
        code(&run(h
            .provider
            .create_repo(&repo_spec("  ", true), &none()))),
        "InvalidArgument"
    );
    let owned = |owner: &str| HostedRepoSpec {
        owner: Some(owner.to_owned()),
        ..repo_spec("x", true)
    };
    h.route(HttpMethod::Get, "namespaces/nope", json(404, &json!({})));
    assert_eq!(
        code(&run(h.provider.create_repo(&owned("nope"), &none()))),
        "NotFound"
    );
    h.route(
        HttpMethod::Get,
        "namespaces/odd",
        json(200, &json!({ "id": "x" })),
    );
    assert_eq!(
        code(&run(h.provider.create_repo(&owned("odd"), &none()))),
        "ParseError"
    );
    assert!(!h.seen().iter().any(|s| s.starts_with("POST")));
}

#[test]
fn forks_into_a_namespace_under_a_new_name_a_duplicate_is_already_exists() {
    let h = harness();
    let fork = format!("{PROJECT_API}/fork");
    h.route(
        HttpMethod::Post,
        &fork,
        json_text(201, &payload_text("project-fork")),
    );
    let forks = h.provider.forks();
    value(run(forks.create(
        &repo_id(),
        &HostedForkSpec {
            owner: Some("bob".to_owned()),
            name: Some("app2".to_owned()),
        },
        &none(),
    )));
    assert_eq!(
        h.last_body(),
        json!({ "namespace_path": "bob", "name": "app2", "path": "app2" })
    );
    value(run(forks.create(
        &repo_id(),
        &HostedForkSpec::default(),
        &none(),
    )));
    assert_eq!(h.last_body(), json!({}));
    h.route(
        HttpMethod::Post,
        &fork,
        json(
            409,
            &json!({ "message": "Project namespace name has already been taken" }),
        ),
    );
    let e = error(run(forks.create(
        &repo_id(),
        &HostedForkSpec::default(),
        &none(),
    )));
    assert_eq!(detail_str(&e, "reason"), Some("alreadyExists"));
    let blank = HostedForkSpec {
        name: Some(" ".to_owned()),
        owner: None,
    };
    assert_eq!(
        code(&run(forks.create(&repo_id(), &blank, &none()))),
        "InvalidArgument"
    );
    h.route(HttpMethod::Post, &fork, json(201, &json!([])));
    assert_eq!(
        code(&run(forks.create(
            &repo_id(),
            &HostedForkSpec::default(),
            &none()
        ))),
        "ParseError"
    );
    assert_eq!(
        code(&run(forks.create(
            &repo_with("", "app"),
            &HostedForkSpec::default(),
            &none()
        ))),
        "InvalidArgument"
    );
}

// --- pullRequests.create --------------------------------------------------------------------------

#[test]
fn creates_a_merge_request_with_labels_assignees_and_reviewers() {
    let h = harness();
    users(&h);
    h.route(
        HttpMethod::Post,
        &mr(),
        json_text(201, &payload_text("mr-open")),
    );
    h.route(
        HttpMethod::Get,
        &format!("{}/7/approvals", mr()),
        json(200, &json!({})),
    );
    let pr = value(run(h.provider.pull_requests().create(
        &repo_id(),
        &HostedPrSpec {
            labels: strings(&["backend", "ui"]),
            assignees: strings(&["ann"]),
            reviewers: strings(&["bob"]),
            ..spec()
        },
        &none(),
    )));
    assert_eq!(pr.number, 7);
    assert_eq!(
        h.last_body(),
        json!({
            "source_branch": "feature/retry",
            "target_branch": "main",
            "title": "Add retry",
            "description": "Body ✓",
            "labels": "backend,ui",
            "assignee_ids": [1],
            "reviewer_ids": [2]
        })
    );
}

#[test]
fn drafts_get_a_draft_prefix_exactly_once() {
    let h = harness();
    h.route(
        HttpMethod::Post,
        &mr(),
        json_text(201, &payload_text("mr-open")),
    );
    let pulls = h.provider.pull_requests();
    let create = |s: HostedPrSpec| value(run(pulls.create(&repo_id(), &s, &none())));
    create(HostedPrSpec {
        draft: true,
        ..spec()
    });
    assert_eq!(h.last_body()["title"], json!("Draft: Add retry"));
    create(HostedPrSpec {
        draft: true,
        title: "draft: Already".to_owned(),
        ..spec()
    });
    assert_eq!(h.last_body()["title"], json!("draft: Already"));
    create(HostedPrSpec {
        draft: false,
        title: "Plain".to_owned(),
        ..spec()
    });
    assert_eq!(h.last_body()["title"], json!("Plain"));
}

#[test]
fn a_fork_head_is_created_in_the_fork_against_the_base_project_id() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        PROJECT_API,
        json_text(200, &payload_text("project")),
    );
    h.route(
        HttpMethod::Post,
        "projects/bob%2Fapp/merge_requests",
        json_text(201, &payload_text("mr-fork-draft")),
    );
    h.route(
        HttpMethod::Get,
        "projects/77",
        json_text(200, &payload_text("project-fork")),
    );
    let pr = value(run(h.provider.pull_requests().create(
        &repo_id(),
        &HostedPrSpec {
            head: HostedPrHead {
                branch: "typo".to_owned(),
                repo: Some(repo_with("bob", "app")),
            },
            ..spec()
        },
        &none(),
    )));
    assert_eq!(pr.head.repo.unwrap().owner, "bob");
    let post = h
        .requests()
        .into_iter()
        .find(|q| q.method == HttpMethod::Post)
        .unwrap();
    let body = body_of(&post);
    assert_eq!(body["target_project_id"], json!(42));
    assert_eq!(body["source_branch"], json!("typo"));
}

#[test]
fn a_head_repo_equal_to_the_base_any_case_is_a_same_repository_request() {
    let h = harness();
    h.route(
        HttpMethod::Post,
        &mr(),
        json_text(201, &payload_text("mr-open")),
    );
    value(run(h.provider.pull_requests().create(
        &repo_id(),
        &HostedPrSpec {
            head: HostedPrHead {
                branch: "x".to_owned(),
                repo: Some(repo_with("ACME/Platform", "App")),
            },
            ..spec()
        },
        &none(),
    )));
    assert!(h.last_body().get("target_project_id").is_none());
}

#[test]
fn fork_failures_unreadable_base_project_unusable_ids_invalid_fork_path() {
    let h = harness();
    let with_fork = |repo: HostedRepoId| HostedPrSpec {
        head: HostedPrHead {
            branch: "x".to_owned(),
            repo: Some(repo),
        },
        ..spec()
    };
    let pulls = h.provider.pull_requests();
    h.route(HttpMethod::Get, PROJECT_API, json(404, &json!({})));
    assert_eq!(
        code(&run(pulls.create(
            &repo_id(),
            &with_fork(repo_with("bob", "app")),
            &none()
        ))),
        "NotFound"
    );
    h.route(
        HttpMethod::Get,
        PROJECT_API,
        json(200, &json!({ "id": "x" })),
    );
    assert_eq!(
        code(&run(pulls.create(
            &repo_id(),
            &with_fork(repo_with("bob", "app")),
            &none()
        ))),
        "ParseError"
    );
    assert_eq!(
        code(&run(pulls.create(
            &repo_id(),
            &with_fork(repo_with("bob", "..")),
            &none()
        ))),
        "InvalidArgument"
    );
}

#[test]
fn a_duplicate_open_merge_request_is_precondition_failed_already_exists() {
    let h = harness();
    let pulls = h.provider.pull_requests();
    h.route(
        HttpMethod::Post,
        &mr(),
        json(
            409,
            &json!({ "message": ["Another open merge request already exists for this source branch: !7"] }),
        ),
    );
    let e = error(run(pulls.create(&repo_id(), &spec(), &none())));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&e, "reason"), Some("alreadyExists"));
    h.route(
        HttpMethod::Post,
        &mr(),
        json(409, &json!({ "message": "whatever" })),
    );
    let e = error(run(pulls.create(&repo_id(), &spec(), &none())));
    assert_eq!(detail_str(&e, "reason"), Some("alreadyExists"));
    h.route(HttpMethod::Post, &mr(), json(403, &json!({})));
    assert_eq!(
        code(&run(pulls.create(&repo_id(), &spec(), &none()))),
        "AuthFailed"
    );
}

#[test]
fn validates_input_before_any_request() {
    let h = harness();
    users(&h);
    let pulls = h.provider.pull_requests();
    let create = |s: HostedPrSpec| run(pulls.create(&repo_id(), &s, &none()));
    assert_eq!(
        code(&create(HostedPrSpec {
            title: " ".to_owned(),
            ..spec()
        })),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(HostedPrSpec {
            base: String::new(),
            ..spec()
        })),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(HostedPrSpec {
            head: HostedPrHead {
                branch: " ".to_owned(),
                repo: None
            },
            ..spec()
        })),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(HostedPrSpec {
            labels: strings(&["a,b"]),
            ..spec()
        })),
        "InvalidArgument"
    );
    let ghost = error(create(HostedPrSpec {
        assignees: strings(&["ghost"]),
        ..spec()
    }));
    assert_eq!(detail_str(&ghost, "user"), Some("ghost"));
    assert_eq!(
        code(&create(HostedPrSpec {
            reviewers: strings(&[" "]),
            ..spec()
        })),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(HostedPrSpec {
            assignees: (0..51).map(|i| format!("u{i}")).collect(),
            ..spec()
        })),
        "InvalidArgument"
    );
    assert!(!h.seen().iter().any(|s| s.starts_with("POST")));
}

#[test]
fn user_lookups_are_exact_case_insensitive_matches_and_failures_propagate() {
    let h = harness();
    h.route_regex(
        r"/users\?",
        json(
            200,
            &json!([{ "id": 9, "username": "ann-other" }, { "id": 1, "username": "Ann" }]),
        ),
    );
    h.route(
        HttpMethod::Post,
        &mr(),
        json_text(201, &payload_text("mr-open")),
    );
    let with_ann = HostedPrSpec {
        assignees: strings(&["ann"]),
        ..spec()
    };
    value(run(h.provider.pull_requests().create(
        &repo_id(),
        &with_ann,
        &none(),
    )));
    assert_eq!(h.last_body()["assignee_ids"], json!([1]));
    let bad = harness();
    bad.route_regex(r"/users\?", json(500, &json!({})));
    assert_eq!(
        code(&run(bad.provider.pull_requests().create(
            &repo_id(),
            &with_ann,
            &none()
        ))),
        "Io"
    );
}

// --- pullRequests.merge ---------------------------------------------------------------------------

fn merged() -> Value {
    with("mr-merged", &[("merge_commit_sha", json!("f".repeat(40)))])
}

fn merge_spec(method: HostedMergeMethod, expected: Option<&str>) -> HostedMergeSpec {
    HostedMergeSpec {
        expected_head_sha: expected.map(str::to_owned),
        ..HostedMergeSpec::new(method)
    }
}

#[test]
fn merges_with_a_head_guard_and_returns_the_merge_commit() {
    let h = harness();
    h.route(
        HttpMethod::Put,
        &format!("{}/7/merge", mr()),
        json(200, &merged()),
    );
    let r = value(run(h.provider.pull_requests().merge(
        &repo_id(),
        7,
        &HostedMergeSpec {
            title: Some("T".to_owned()),
            message: Some("M".to_owned()),
            delete_branch: Some(true),
            ..merge_spec(HostedMergeMethod::Merge, Some(&HEAD.to_uppercase()))
        },
        &none(),
    )));
    assert!(r.merged);
    assert_eq!(r.sha, Some("f".repeat(40)));
    assert_eq!(
        h.last_body(),
        json!({ "sha": HEAD, "merge_commit_message": "T\n\nM", "should_remove_source_branch": true })
    );
}

#[test]
fn sends_the_delete_flag_only_when_it_is_set_and_an_explicit_false_too() {
    let h = harness();
    h.route(
        HttpMethod::Put,
        &format!("{}/7/merge", mr()),
        json(200, &merged()),
    );
    let keep = HostedMergeSpec {
        delete_branch: Some(false),
        ..merge_spec(HostedMergeMethod::Merge, Some(HEAD))
    };
    value(run(h.provider.pull_requests().merge(
        &repo_id(),
        7,
        &keep,
        &none(),
    )));
    assert_eq!(
        h.last_body(),
        json!({ "sha": HEAD, "should_remove_source_branch": false })
    );
    value(run(h.provider.pull_requests().merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Merge, Some(HEAD)),
        &none(),
    )));
    assert_eq!(h.last_body(), json!({ "sha": HEAD }));
}

#[test]
fn resolves_an_abbreviated_head_guard_to_the_full_sha_gitlab_compares_exactly() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/7", mr()),
        json(200, &json!({ "sha": HEAD })),
    );
    h.route(
        HttpMethod::Put,
        &format!("{}/7/merge", mr()),
        json(200, &merged()),
    );
    let short = HEAD[..7].to_uppercase();
    value(run(h.provider.pull_requests().merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Squash, Some(&short)),
        &none(),
    )));
    assert_eq!(h.last_body(), json!({ "sha": HEAD, "squash": true }));

    let moved = harness();
    moved.route(
        HttpMethod::Get,
        &format!("{}/7", mr()),
        json(200, &json!({ "sha": "d".repeat(40) })),
    );
    let e = error(run(moved.provider.pull_requests().merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Merge, Some(&HEAD[..7])),
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&e, "reason"), Some("headChanged"));
    assert!(!moved.seen().iter().any(|s| s.starts_with("PUT")));

    let full = harness();
    full.route(
        HttpMethod::Put,
        &format!("{}/7/merge", mr()),
        json(200, &merged()),
    );
    value(run(full.provider.pull_requests().merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Merge, Some(HEAD)),
        &none(),
    )));
    assert!(!full.seen().iter().any(|s| s.starts_with("GET")));
}

#[test]
fn squash_sets_squash_fields_the_squash_commit_is_reported_when_there_is_no_merge_commit() {
    let h = harness();
    let merge = format!("{}/7/merge", mr());
    h.route(
        HttpMethod::Put,
        &merge,
        json(
            200,
            &json!({ "state": "merged", "squash_commit_sha": "a".repeat(40) }),
        ),
    );
    let pulls = h.provider.pull_requests();
    let r = value(run(pulls.merge(
        &repo_id(),
        7,
        &HostedMergeSpec {
            message: Some("only message".to_owned()),
            ..merge_spec(HostedMergeMethod::Squash, None)
        },
        &none(),
    )));
    assert!(r.merged);
    assert_eq!(r.sha, Some("a".repeat(40)));
    assert_eq!(
        h.last_body(),
        json!({ "squash": true, "squash_commit_message": "only message" })
    );
    h.route(
        HttpMethod::Put,
        &merge,
        json(200, &json!({ "state": "opened" })),
    );
    let r = value(run(pulls.merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Merge, None),
        &none(),
    )));
    assert!(!r.merged);
    assert_eq!(r.sha, None);
}

#[test]
fn maps_merge_refusals_head_changed_not_mergeable_draft_unknown() {
    let h = harness();
    let merge = format!("{}/7/merge", mr());
    let pulls = h.provider.pull_requests();
    let plain = merge_spec(HostedMergeMethod::Merge, None);
    h.route(
        HttpMethod::Put,
        &merge,
        json(
            409,
            &json!({ "message": "SHA does not match HEAD of source branch" }),
        ),
    );
    let changed = error(run(pulls.merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Merge, Some(HEAD)),
        &none(),
    )));
    assert_eq!(changed.code(), ErrorCode::PreconditionFailed);
    assert_eq!(detail_str(&changed, "reason"), Some("headChanged"));
    for (status, message, reason) in [
        (405, "405 Method Not Allowed", "notMergeable"),
        (406, "Branch cannot be merged", "notMergeable"),
        (405, "Cannot merge a draft merge request", "draft"),
    ] {
        h.route(
            HttpMethod::Put,
            &merge,
            json(status, &json!({ "message": message })),
        );
        let e = error(run(pulls.merge(&repo_id(), 7, &plain, &none())));
        assert_eq!(detail_str(&e, "reason"), Some(reason), "{message}");
    }
    h.route(HttpMethod::Put, &merge, json(404, &json!({})));
    assert_eq!(
        code(&run(pulls.merge(&repo_id(), 7, &plain, &none()))),
        "NotFound"
    );
}

#[test]
fn validates_number_and_sha() {
    let h = harness();
    let pulls = h.provider.pull_requests();
    let plain = merge_spec(HostedMergeMethod::Merge, None);
    assert_eq!(
        code(&run(pulls.merge(&repo_id(), 0, &plain, &none()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(pulls.merge(
            &repo_id(),
            7,
            &merge_spec(HostedMergeMethod::Merge, Some("xyz")),
            &none()
        ))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(pulls.merge(&repo_with("", "app"), 7, &plain, &none()))),
        "InvalidArgument"
    );
    assert_eq!(h.requests().len(), 0);
}

#[test]
fn rebase_rebases_waits_for_the_rebase_then_merges_the_new_head() {
    let h = harness();
    let new_head = "c".repeat(40);
    let polls = AtomicUsize::new(0);
    let answer_head = new_head.clone();
    h.route(
        HttpMethod::Get,
        &format!("{}/7", mr()),
        HttpRouteAnswer::from_fn(move |_| {
            let n = polls.fetch_add(1, Ordering::SeqCst);
            let body = if n == 0 {
                json!({ "sha": HEAD })
            } else if n < 3 {
                json!({ "sha": HEAD, "rebase_in_progress": true })
            } else {
                json!({ "sha": answer_head, "rebase_in_progress": false, "merge_error": null })
            };
            json(200, &body).into()
        }),
    );
    h.route(
        HttpMethod::Put,
        &format!("{}/7/rebase", mr()),
        json(202, &json!({ "rebase_in_progress": true })),
    );
    h.route(
        HttpMethod::Put,
        &format!("{}/7/merge", mr()),
        json(200, &merged()),
    );
    let spec = merge_spec(HostedMergeMethod::Rebase, Some(&HEAD[..10]));
    let opts = none();
    let clock = h.clock.clone();
    let r = with_script(
        h.provider
            .pull_requests()
            .merge(&repo_id(), 7, &spec, &opts),
        async move {
            for _ in 0..5 {
                clock.advance_and_settle(Duration::from_secs(1)).await;
            }
        },
    );
    assert!(value(r).merged);
    assert_eq!(h.last_body()["sha"], json!(new_head));
    assert!(h.last_body().get("squash").is_none());
    let puts: Vec<String> = h
        .seen()
        .iter()
        .filter(|s| s.starts_with("PUT"))
        .map(|s| s.rsplit('/').next().unwrap().to_owned())
        .collect();
    assert_eq!(puts, ["rebase", "merge"]);
}

#[test]
fn rebase_refuses_when_the_head_moved_reports_rebase_failures_and_a_stuck_rebase() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        &format!("{}/7", mr()),
        json(200, &json!({ "sha": "d".repeat(40) })),
    );
    let moved = error(run(h.provider.pull_requests().merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Rebase, Some(HEAD)),
        &none(),
    )));
    assert_eq!(detail_str(&moved, "reason"), Some("headChanged"));
    assert!(!h.seen().iter().any(|s| s.starts_with("PUT")));

    let f = harness();
    f.route(
        HttpMethod::Get,
        &format!("{}/7", mr()),
        json(
            200,
            &json!({ "sha": HEAD, "rebase_in_progress": false, "merge_error": "Rebase failed: conflict" }),
        ),
    );
    f.route(
        HttpMethod::Put,
        &format!("{}/7/rebase", mr()),
        json(202, &json!({})),
    );
    let failed = error(run(f.provider.pull_requests().merge(
        &repo_id(),
        7,
        &merge_spec(HostedMergeMethod::Rebase, None),
        &none(),
    )));
    assert_eq!(detail_str(&failed, "reason"), Some("notMergeable"));
    assert!(rendered(&failed).contains("conflict"));

    let s = harness();
    s.route(
        HttpMethod::Get,
        &format!("{}/7", mr()),
        json(200, &json!({ "sha": HEAD, "rebase_in_progress": true })),
    );
    s.route(
        HttpMethod::Put,
        &format!("{}/7/rebase", mr()),
        json(202, &json!({})),
    );
    let spec = merge_spec(HostedMergeMethod::Rebase, None);
    let stuck = error(settle(
        &s.clock,
        s.provider
            .pull_requests()
            .merge(&repo_id(), 7, &spec, &none()),
    ));
    assert_eq!(detail_str(&stuck, "reason"), Some("rebaseInProgress"));
    assert!(stuck.is_retryable());
}

#[test]
fn rebase_start_failures_bad_payloads_and_cancellation_while_waiting() {
    let h = harness();
    let one = format!("{}/7", mr());
    let rebase = format!("{}/7/rebase", mr());
    let pulls = h.provider.pull_requests();
    let spec = merge_spec(HostedMergeMethod::Rebase, None);
    h.route(HttpMethod::Get, &one, json(200, &json!({ "sha": HEAD })));
    h.route(HttpMethod::Put, &rebase, json(403, &json!({})));
    assert_eq!(
        code(&run(pulls.merge(&repo_id(), 7, &spec, &none()))),
        "AuthFailed"
    );
    h.route(HttpMethod::Put, &rebase, json(202, &json!({})));
    h.route(
        HttpMethod::Get,
        &one,
        json(200, &json!({ "rebase_in_progress": false })),
    );
    assert_eq!(
        code(&run(pulls.merge(&repo_id(), 7, &spec, &none()))),
        "ParseError"
    );
    h.route(HttpMethod::Get, &one, json(404, &json!({})));
    assert_eq!(
        code(&run(pulls.merge(&repo_id(), 7, &spec, &none()))),
        "NotFound"
    );

    let c = harness();
    c.route(
        HttpMethod::Get,
        &one,
        json(200, &json!({ "sha": HEAD, "rebase_in_progress": true })),
    );
    c.route(HttpMethod::Put, &rebase, json(202, &json!({})));
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let clock = c.clock.clone();
    let r = with_script(
        c.provider
            .pull_requests()
            .merge(&repo_id(), 7, &spec, &opts),
        async move {
            clock.advance_and_settle(Duration::from_millis(1500)).await;
            token.cancel();
        },
    );
    assert_eq!(code(&r), "Cancelled");
}

#[test]
fn rebase_a_failing_poll_request_propagates() {
    let h = harness();
    let one = format!("{}/7", mr());
    let rebase = format!("{}/7/rebase", mr());
    let n = AtomicUsize::new(0);
    h.route(
        HttpMethod::Get,
        &one,
        HttpRouteAnswer::from_fn(move |_| {
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                json(200, &json!({ "sha": HEAD })).into()
            } else {
                json(403, &json!({})).into()
            }
        }),
    );
    h.route(HttpMethod::Put, &rebase, json(202, &json!({})));
    assert_eq!(
        code(&run(h.provider.pull_requests().merge(
            &repo_id(),
            7,
            &merge_spec(HostedMergeMethod::Rebase, Some(HEAD)),
            &none()
        ))),
        "AuthFailed"
    );
    // Without a head guard there is no pre-check: the first GET is already a poll.
    let u = harness();
    u.route(HttpMethod::Get, &one, json(403, &json!({})));
    u.route(HttpMethod::Put, &rebase, json(202, &json!({})));
    assert_eq!(
        code(&run(u.provider.pull_requests().merge(
            &repo_id(),
            7,
            &merge_spec(HostedMergeMethod::Rebase, None),
            &none()
        ))),
        "AuthFailed"
    );
    assert_eq!(u.seen().iter().filter(|s| s.starts_with("PUT")).count(), 1);
}

// --- pullRequests.review --------------------------------------------------------------------------

fn comment() -> HostedReviewComment {
    HostedReviewComment {
        path: "src/a.ts".to_owned(),
        line: 12,
        side: HostedDiffSide::Right,
        body: "nit".to_owned(),
        suggestion: None,
    }
}

fn review(
    event: HostedReviewEvent,
    body: &str,
    comments: Vec<HostedReviewComment>,
) -> HostedReviewSpec {
    HostedReviewSpec {
        event,
        body: body.to_owned(),
        comments,
    }
}

#[test]
fn approves_with_an_optional_note() {
    let h = harness();
    let base = format!("{}/7", mr());
    h.route(
        HttpMethod::Get,
        &base,
        json_text(200, &payload_text("mr-open")),
    );
    h.route(
        HttpMethod::Post,
        &format!("{base}/notes"),
        json(201, &json!({ "id": 555 })),
    );
    h.route(
        HttpMethod::Post,
        &format!("{base}/approve"),
        json(201, &json!({})),
    );
    let pulls = h.provider.pull_requests();
    let r = value(run(pulls.review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::Approve, "LGTM", vec![]),
        &none(),
    )));
    assert_eq!(r.state, HostedReviewEvent::Approve);
    assert_eq!(r.id, "555");
    assert_eq!(
        r.web_url.as_deref(),
        Some("https://gitlab.com/acme/platform/app/-/merge_requests/7#note_555")
    );
    let methods: Vec<String> = h
        .seen()
        .iter()
        .map(|s| s.split(' ').next().unwrap().to_owned())
        .collect();
    assert_eq!(methods, ["GET", "POST", "POST"]);
    let bare = value(run(pulls.review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::Approve, "  ", vec![]),
        &none(),
    )));
    assert_eq!(bare.id, "approve:7");
    assert_eq!(
        bare.web_url.as_deref(),
        Some("https://gitlab.com/acme/platform/app/-/merge_requests/7")
    );
}

#[test]
fn posts_line_comments_as_discussions_with_positions_and_suggestions_then_the_note() {
    let h = harness();
    let base = format!("{}/7", mr());
    h.route(
        HttpMethod::Get,
        &base,
        json_text(200, &payload_text("mr-open")),
    );
    let id = Mutex::new(100);
    h.route(
        HttpMethod::Post,
        &format!("{base}/discussions"),
        HttpRouteAnswer::from_fn(move |_| {
            let mut n = id.lock().unwrap();
            *n += 1;
            json(201, &json!({ "id": "abc", "notes": [{ "id": *n }] })).into()
        }),
    );
    h.route(
        HttpMethod::Post,
        &format!("{base}/notes"),
        json(201, &json!({ "id": 200 })),
    );
    let r = value(run(h.provider.pull_requests().review(
        &repo_id(),
        7,
        &review(
            HostedReviewEvent::Comment,
            "Summary",
            vec![
                comment(),
                HostedReviewComment {
                    side: HostedDiffSide::Left,
                    line: 3,
                    body: "old side".to_owned(),
                    ..comment()
                },
                HostedReviewComment {
                    body: "fix".to_owned(),
                    suggestion: Some("a ``` b\nc".to_owned()),
                    ..comment()
                },
            ],
        ),
        &none(),
    )));
    assert_eq!(r.id, "200");
    assert_eq!(r.state, HostedReviewEvent::Comment);
    let discussions: Vec<Value> = h
        .requests()
        .iter()
        .filter(|q| q.url.ends_with("/discussions"))
        .map(body_of)
        .collect();
    assert_eq!(discussions.len(), 3);
    assert_eq!(
        discussions[0]["position"],
        json!({
            "position_type": "text",
            "base_sha": "1".repeat(40),
            "start_sha": "2".repeat(40),
            "head_sha": HEAD,
            "old_path": "src/a.ts",
            "new_path": "src/a.ts",
            "new_line": 12
        })
    );
    assert_eq!(discussions[1]["position"]["old_line"], json!(3));
    assert!(discussions[1]["position"].get("new_line").is_none());
    assert_eq!(
        discussions[2]["body"],
        json!("fix\n\n````suggestion:-0+0\na ``` b\nc\n````")
    );
}

#[test]
fn a_comment_without_body_uses_the_last_discussion_note_as_id() {
    let h = harness();
    let base = format!("{}/7", mr());
    h.route(
        HttpMethod::Get,
        &base,
        json_text(200, &payload_text("mr-open")),
    );
    h.route(
        HttpMethod::Post,
        &format!("{base}/discussions"),
        json(201, &json!({ "notes": [{ "id": 9 }] })),
    );
    let r = value(run(h.provider.pull_requests().review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::Comment, "", vec![comment()]),
        &none(),
    )));
    assert_eq!(r.id, "9");
}

#[test]
fn request_changes_is_unsupported_and_sends_nothing() {
    let h = harness();
    let e = error(run(h.provider.pull_requests().review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::RequestChanges, "no", vec![]),
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::Unsupported);
    assert_eq!(detail_str(&e, "feature"), Some("review.requestChanges"));
    assert_eq!(h.requests().len(), 0);
}

#[test]
fn validates_review_input_before_any_request() {
    let h = harness();
    let pulls = h.provider.pull_requests();
    let check = |number: u64, repo: &HostedRepoId, spec: HostedReviewSpec| {
        assert_eq!(
            code(&run(pulls.review(repo, number, &spec, &none()))),
            "InvalidArgument"
        );
    };
    let comment_review = |c: HostedReviewComment| review(HostedReviewEvent::Comment, "", vec![c]);
    check(
        7,
        &repo_id(),
        review(HostedReviewEvent::Comment, " ", vec![]),
    );
    check(
        7,
        &repo_id(),
        comment_review(HostedReviewComment {
            line: 0,
            ..comment()
        }),
    );
    // TS also refuses line 1.5, which a Rust `u32` cannot hold.
    check(
        7,
        &repo_id(),
        comment_review(HostedReviewComment {
            path: String::new(),
            ..comment()
        }),
    );
    check(
        7,
        &repo_id(),
        comment_review(HostedReviewComment {
            side: HostedDiffSide::Left,
            suggestion: Some("x".to_owned()),
            ..comment()
        }),
    );
    check(
        0,
        &repo_id(),
        review(HostedReviewEvent::Approve, "", vec![]),
    );
    check(
        7,
        &repo_with("", "app"),
        review(HostedReviewEvent::Approve, "", vec![]),
    );
    assert_eq!(h.requests().len(), 0);
}

#[test]
fn line_comments_need_diff_refs() {
    let h = harness();
    let base = format!("{}/7", mr());
    h.route(
        HttpMethod::Get,
        &base,
        json(200, &with("mr-open", &[("diff_refs", Value::Null)])),
    );
    let pulls = h.provider.pull_requests();
    let e = error(run(pulls.review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::Comment, "", vec![comment()]),
        &none(),
    )));
    assert_eq!(detail_str(&e, "reason"), Some("noDiff"));
    h.route(HttpMethod::Get, &base, json(404, &json!({})));
    assert_eq!(
        code(&run(pulls.review(
            &repo_id(),
            7,
            &review(HostedReviewEvent::Approve, "", vec![]),
            &none()
        ))),
        "NotFound"
    );
}

#[test]
fn a_failure_part_way_reports_how_many_comments_were_posted() {
    let h = harness();
    let base = format!("{}/7", mr());
    h.route(
        HttpMethod::Get,
        &base,
        json_text(200, &payload_text("mr-open")),
    );
    let n = AtomicUsize::new(0);
    h.route(
        HttpMethod::Post,
        &format!("{base}/discussions"),
        HttpRouteAnswer::from_fn(move |_| {
            let i = n.fetch_add(1, Ordering::SeqCst) + 1;
            if i <= 2 {
                json(201, &json!({ "notes": [{ "id": i }] })).into()
            } else {
                json(400, &json!({ "message": "line_code invalid" })).into()
            }
        }),
    );
    let e = error(run(h.provider.pull_requests().review(
        &repo_id(),
        7,
        &review(
            HostedReviewEvent::Comment,
            "x",
            vec![comment(), comment(), comment()],
        ),
        &none(),
    )));
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(detail_int(&e, "postedComments"), Some(2));
    assert!(!h.seen().iter().any(|s| s.contains("/notes")));

    let notes_fail = harness();
    notes_fail.route(
        HttpMethod::Get,
        &base,
        json_text(200, &payload_text("mr-open")),
    );
    notes_fail.route(
        HttpMethod::Post,
        &format!("{base}/notes"),
        json(500, &json!({})),
    );
    let e = error(run(notes_fail.provider.pull_requests().review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::Approve, "x", vec![]),
        &none(),
    )));
    assert_eq!(detail_int(&e, "postedComments"), Some(0));

    let approve_fail = harness();
    approve_fail.route(
        HttpMethod::Get,
        &base,
        json_text(200, &payload_text("mr-open")),
    );
    approve_fail.route(
        HttpMethod::Post,
        &format!("{base}/approve"),
        json(401, &json!({ "message": "401 Unauthorized" })),
    );
    let denied = error(run(approve_fail.provider.pull_requests().review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::Approve, "", vec![]),
        &none(),
    )));
    assert_eq!(denied.code(), ErrorCode::AuthFailed);
    assert_eq!(detail_bool(&denied, "postedSummary"), Some(false));
    approve_fail.route(
        HttpMethod::Post,
        &format!("{base}/notes"),
        json(201, &json!({ "id": 5 })),
    );
    let after_note = error(run(approve_fail.provider.pull_requests().review(
        &repo_id(),
        7,
        &review(HostedReviewEvent::Approve, "LGTM", vec![]),
        &none(),
    )));
    assert_eq!(detail_bool(&after_note, "postedSummary"), Some(true));
    assert_eq!(detail_int(&after_note, "postedComments"), Some(0));
}

// --- issues.create and update ---------------------------------------------------------------------

fn issue_spec(title: &str, body: &str, labels: &[&str], assignees: &[&str]) -> HostedIssueSpec {
    HostedIssueSpec {
        title: title.to_owned(),
        body: body.to_owned(),
        labels: strings(labels),
        assignees: strings(assignees),
    }
}

#[test]
fn creates_an_issue_with_labels_and_assignees() {
    let h = harness();
    users(&h);
    h.route(
        HttpMethod::Post,
        &format!("{PROJECT_API}/issues"),
        json_text(201, &payload_text("issue")),
    );
    let issues = h.provider.issues();
    let issue = value(run(issues.create(
        &repo_id(),
        &issue_spec("T", "B", &["bug", "p1"], &["ann"]),
        &none(),
    )));
    assert_eq!(issue.number, 3);
    assert_eq!(
        h.last_body(),
        json!({ "title": "T", "description": "B", "labels": "bug,p1", "assignee_ids": [1] })
    );
    value(run(issues.create(
        &repo_id(),
        &issue_spec("T", "", &[], &[]),
        &none(),
    )));
    assert_eq!(h.last_body(), json!({ "title": "T", "description": "" }));
}

#[test]
fn validates_the_title_labels_and_assignees() {
    let h = harness();
    users(&h);
    let issues = h.provider.issues();
    let create = |repo: &HostedRepoId, s: HostedIssueSpec| run(issues.create(repo, &s, &none()));
    assert_eq!(
        code(&create(&repo_id(), issue_spec(" ", "", &[], &[]))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(&repo_id(), issue_spec("T", "", &["a,b"], &[]))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(&repo_id(), issue_spec("T", "", &[], &["ghost"]))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&create(
            &repo_with("", "app"),
            issue_spec("T", "", &[], &[])
        )),
        "InvalidArgument"
    );
    assert!(!h.seen().iter().any(|s| s.starts_with("POST")));
    h.route(
        HttpMethod::Post,
        &format!("{PROJECT_API}/issues"),
        json(400, &json!({ "message": "title is missing" })),
    );
    assert_eq!(
        code(&create(&repo_id(), issue_spec("T", "", &[], &[]))),
        "InvalidArgument"
    );
}

#[test]
fn updates_close_reopen_rename_clear_labels_and_assignees() {
    let h = harness();
    users(&h);
    h.route(
        HttpMethod::Put,
        &format!("{PROJECT_API}/issues/3"),
        json(
            200,
            &with(
                "issue",
                &[("state", json!("closed")), ("title", json!("Done"))],
            ),
        ),
    );
    let issues = h.provider.issues();
    let update =
        |patch: HostedIssuePatch| value(run(issues.update(&repo_id(), 3, &patch, &none())));
    let issue = update(HostedIssuePatch {
        state: Some(HostedIssueState::Closed),
        title: Some("Done".to_owned()),
        ..HostedIssuePatch::default()
    });
    assert_eq!(issue.state, HostedIssueState::Closed);
    assert_eq!(
        h.last_body(),
        json!({ "title": "Done", "state_event": "close" })
    );
    update(HostedIssuePatch {
        state: Some(HostedIssueState::Open),
        body: Some("b".to_owned()),
        labels: Some(vec![]),
        assignees: Some(vec![]),
        ..HostedIssuePatch::default()
    });
    assert_eq!(
        h.last_body(),
        json!({ "description": "b", "state_event": "reopen", "labels": "", "assignee_ids": [] })
    );
    update(HostedIssuePatch {
        assignees: Some(strings(&["bob"])),
        ..HostedIssuePatch::default()
    });
    assert_eq!(h.last_body(), json!({ "assignee_ids": [2] }));
    update(HostedIssuePatch::default());
    assert_eq!(h.last_body(), json!({}));
}

#[test]
fn update_validates_and_maps_errors() {
    let h = harness();
    let issues = h.provider.issues();
    let update = |repo: &HostedRepoId, n: u64, patch: HostedIssuePatch| {
        run(issues.update(repo, n, &patch, &none()))
    };
    assert_eq!(
        code(&update(&repo_id(), 0, HostedIssuePatch::default())),
        "InvalidArgument"
    );
    assert_eq!(
        code(&update(
            &repo_id(),
            3,
            HostedIssuePatch {
                title: Some(" ".to_owned()),
                ..HostedIssuePatch::default()
            }
        )),
        "InvalidArgument"
    );
    assert_eq!(
        code(&update(
            &repo_id(),
            3,
            HostedIssuePatch {
                labels: Some(strings(&["x,y"])),
                ..HostedIssuePatch::default()
            }
        )),
        "InvalidArgument"
    );
    // No route for the user lookup: FakeHttpClient answers `Io`.
    assert_eq!(
        code(&update(
            &repo_id(),
            3,
            HostedIssuePatch {
                assignees: Some(strings(&["ghost"])),
                ..HostedIssuePatch::default()
            }
        )),
        "Io"
    );
    assert_eq!(
        code(&update(
            &repo_with("", "app"),
            3,
            HostedIssuePatch::default()
        )),
        "InvalidArgument"
    );
    h.route(
        HttpMethod::Put,
        &format!("{PROJECT_API}/issues/9"),
        json(404, &json!({})),
    );
    assert_eq!(
        code(&update(
            &repo_id(),
            9,
            HostedIssuePatch {
                state: Some(HostedIssueState::Closed),
                ..HostedIssuePatch::default()
            }
        )),
        "NotFound"
    );
    h.route(
        HttpMethod::Put,
        &format!("{PROJECT_API}/issues/8"),
        json(200, &json!([])),
    );
    assert_eq!(
        code(&update(&repo_id(), 8, HostedIssuePatch::default())),
        "ParseError"
    );
}

// --- uploadSshKey ---------------------------------------------------------------------------------

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl ann@laptop";

#[test]
fn uploads_a_key_and_returns_its_id() {
    let h = harness();
    h.route(
        HttpMethod::Post,
        "user/keys",
        json(201, &json!({ "id": 1234, "title": "Laptop", "key": KEY })),
    );
    let k = value(run(h.provider.upload_ssh_key(
        " Laptop ",
        &format!("{KEY}\n"),
        &none(),
    )));
    assert_eq!((k.id.as_str(), k.title.as_str()), ("1234", "Laptop"));
    assert_eq!(h.last_body(), json!({ "title": "Laptop", "key": KEY }));
    h.route(
        HttpMethod::Post,
        "user/keys",
        json(201, &json!({ "id": "k-1" })),
    );
    assert_eq!(
        value(run(h.provider.upload_ssh_key(
            "T",
            "ssh-rsa AAAAB3Nza==",
            &none()
        )))
        .title,
        "T"
    );
}

#[test]
fn refuses_keys_and_titles_that_could_carry_extra_lines_or_garbage() {
    let h = harness();
    for bad in [
        String::new(),
        "not a key".to_owned(),
        format!("{KEY}\nssh-rsa AAAA"),
        format!("{KEY}\rx"),
        "ssh-ed25519 ***".to_owned(),
        "-----BEGIN OPENSSH PRIVATE KEY-----".to_owned(),
        "ssh-ed25519".to_owned(),
    ] {
        assert_eq!(
            code(&run(h.provider.upload_ssh_key("T", &bad, &none()))),
            "InvalidArgument",
            "{bad:?}"
        );
    }
    assert_eq!(
        code(&run(h.provider.upload_ssh_key("", KEY, &none()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(h.provider.upload_ssh_key("a\nb", KEY, &none()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(h.provider.upload_ssh_key(
            &"x".repeat(256),
            KEY,
            &none()
        ))),
        "InvalidArgument"
    );
    assert_eq!(h.requests().len(), 0);
}

#[test]
fn maps_duplicates_auth_failures_and_odd_answers() {
    let h = harness();
    h.route(
        HttpMethod::Post,
        "user/keys",
        json(
            400,
            &json!({ "message": { "fingerprint_sha256": ["has already been taken"] } }),
        ),
    );
    let e = error(run(h.provider.upload_ssh_key("T", KEY, &none())));
    assert_eq!(detail_str(&e, "reason"), Some("alreadyExists"));
    h.route(HttpMethod::Post, "user/keys", json(401, &json!({})));
    assert_eq!(
        code(&run(h.provider.upload_ssh_key("T", KEY, &none()))),
        "AuthFailed"
    );
    h.route(HttpMethod::Post, "user/keys", json(201, &json!({})));
    assert_eq!(
        code(&run(h.provider.upload_ssh_key("T", KEY, &none()))),
        "ParseError"
    );
}

#[test]
fn a_private_key_never_reaches_the_wire_or_the_logs() {
    let h = harness();
    let (logger, _guard) = record_logs();
    let _ = run(h.provider.upload_ssh_key(
        "T",
        "-----BEGIN OPENSSH PRIVATE KEY-----\nSECRETBYTES",
        &none(),
    ));
    assert_eq!(h.requests().len(), 0);
    assert!(
        !serde_json::to_string(&logger.records())
            .unwrap()
            .contains("SECRETBYTES")
    );
}
