//! Port of `methods.test.ts` (part 2: repository session and hosted remotes, pull requests).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_api::{ApiCallOptions, Method as _};
use gitaverse_api_hosting::methods::HostingPullCheckout;
use gitaverse_api_hosting::{HostingPullRequestsApi, MAX_DIFF_CHARS};
use gitaverse_application::{
    CheckoutPolicy, PullRequestCheckoutMode, PullRequestCheckoutOptions, PullRequestCheckoutResult,
    PullRequestCreateRequest, PullRequestListQuery, RepositorySession, RunOptions,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    HostedMergeResult, HostedMergeSpec, HostedPage, HostedPrSide, HostedPrState, HostedPrTemplate,
    HostedPullRequest, HostedRepoId, HostedReview, HostedReviewSpec, HostedReviewState, HostedUser,
};
use serde_json::{Value, json};
use support::unit_rig::{
    HOST, ORIGIN_URL, UnitOptions, UnitRig, account_id_of, base_id, base_id_json, boot_unit,
};
use support::{assert_matches, call_with, code, must, numbers, reason, run, user};

fn side(r: &str, c: &str, repo: Option<HostedRepoId>, url: Option<&str>) -> HostedPrSide {
    HostedPrSide {
        ref_name: r.to_owned(),
        sha: c.repeat(40),
        repo,
        clone_url: url.map(str::to_owned),
    }
}

fn seed(rig: &UnitRig) {
    rig.world.add_pull(
        &base_id(),
        Some(1),
        side("dark", "a", Some(base_id()), Some(ORIGIN_URL)),
        |p| {
            p.title = "Add dark mode".into();
            p.author = user("ann");
            p.labels = vec!["ui".into()];
            p.reviewers = vec![user("bob")];
        },
    );
    rig.world.add_pull(
        &base_id(),
        Some(2),
        side("crash", "b", Some(base_id()), Some(ORIGIN_URL)),
        |p| {
            p.title = "Fix crash".into();
            p.author = user("bob");
            p.assignees = vec![user("ann")];
        },
    );
    rig.world.add_pull(
        &base_id(),
        Some(3),
        side("old", "c", Some(base_id()), Some(ORIGIN_URL)),
        |p| {
            p.title = "Old".into();
            p.state = HostedPrState::Closed;
        },
    );
}

fn with(base: Value, extra: &Value) -> Value {
    let mut v = base;
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

// --- repository session and hosted remotes ----------------------------------------------------

#[test]
fn hosting_remote_list_lists_hosted_remotes_with_their_account() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = must(rig.on_repo("hosting.remote.list", json!({})).await);
        assert_eq!(
            r["remotes"],
            json!([{
                "remote": "origin",
                "url": ORIGIN_URL,
                "providerId": "fake",
                "repo": base_id_json(),
                "accountId": account_id_of("ann"),
            }])
        );
        rig.dispose().await;
    });
}

#[test]
fn an_unconnected_host_is_matched_anonymously_only_for_saas_hosts_others_are_not_listed() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let r = must(rig.on_repo("hosting.remote.list", json!({})).await);
        assert_matches(
            &r["remotes"][0],
            &json!({ "remote": "origin", "accountId": null }),
        );
        rig.push_remote("elsewhere", "https://unknown.example/a/b.git");
        let r = must(rig.on_repo("hosting.remote.list", json!({})).await);
        assert_eq!(r["remotes"].as_array().unwrap().len(), 1);
        rig.dispose().await;
    });
}

#[test]
fn credentials_in_a_remote_url_are_redacted() {
    run(|spawn| async move {
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                remote_url: Some(format!("https://me:hunter2pass@{HOST}/acme/app.git")),
                ..UnitOptions::default()
            },
        )
        .await;
        let r = must(rig.on_repo("hosting.remote.list", json!({})).await);
        assert!(!r.to_string().contains("hunter2pass"));
        assert!(
            r["remotes"][0]["url"]
                .as_str()
                .unwrap()
                .contains("[REDACTED]")
        );
        rig.dispose().await;
    });
}

#[test]
fn a_repository_that_is_not_open_is_not_found_a_malformed_id_is_invalid_argument() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let closed = rig
            .call("hosting.remote.list", json!({ "repoId": "r-999" }))
            .await;
        assert_eq!(code(&closed), ErrorCode::NotFound);
        let e = closed.unwrap_err();
        assert_eq!(e.param("repoId"), Some(&json!("r-999")));
        // The same message key as the read, local and remote groups.
        assert_eq!(e.message.key, "error.api.repoNotOpen");
        let r = rig
            .call("hosting.remote.list", json!({ "repoId": "" }))
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        let r = rig.call("hosting.remote.list", json!({})).await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        for m in [
            "hosting.pull.list",
            "hosting.pull.templates",
            "hosting.issue.list",
            "hosting.decorations.get",
            "hosting.decorations.refresh",
        ] {
            let r = rig.call(m, json!({ "repoId": "r-999" })).await;
            assert_eq!(code(&r), ErrorCode::NotFound, "{m}");
        }
        rig.dispose().await;
    });
}

#[test]
fn a_repository_without_a_hosted_remote_is_not_found_no_hosted_remote() {
    run(|spawn| async move {
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                remote_url: None,
                ..UnitOptions::default()
            },
        )
        .await;
        let r = rig.on_repo("hosting.pull.list", json!({})).await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        assert_eq!(reason(&r).as_deref(), Some("noHostedRemote"));
        assert_eq!(
            must(rig.on_repo("hosting.remote.list", json!({})).await)["remotes"],
            json!([])
        );
        rig.dispose().await;
    });
}

// --- pull requests ----------------------------------------------------------------------------

#[test]
fn hosting_pull_list_defaults_to_open_and_maps_filters() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        seed(&rig);
        let open = must(rig.on_repo("hosting.pull.list", json!({})).await);
        assert_eq!(numbers(&open), [1, 2]);
        assert_eq!(open["nextCursor"], Value::Null);
        let all = must(
            rig.on_repo("hosting.pull.list", json!({ "state": "all" }))
                .await,
        );
        assert_eq!(all["items"].as_array().unwrap().len(), 3);
        let mine = must(
            rig.on_repo("hosting.pull.list", json!({ "filter": "mine" }))
                .await,
        );
        assert_eq!(numbers(&mine), [1]);
        let assigned = must(
            rig.on_repo("hosting.pull.list", json!({ "filter": "assigned" }))
                .await,
        );
        assert_eq!(numbers(&assigned), [2]);
        let review = must(
            rig.on_repo("hosting.pull.list", json!({ "filter": "reviewRequested" }))
                .await,
        );
        assert_eq!(review["items"], json!([]));
        let search = must(
            rig.on_repo(
                "hosting.pull.list",
                json!({ "search": "crash", "base": "main" }),
            )
            .await,
        );
        assert_eq!(numbers(&search), [2]);
        let last = rig
            .world
            .calls_of("pullRequests.list")
            .last()
            .unwrap()
            .clone();
        assert_eq!(last.args[1], json!({ "search": "crash", "base": "main" }));
        rig.dispose().await;
    });
}

#[test]
fn personal_filters_without_an_account_are_auth_failed_anonymous() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        seed(&rig);
        let r = rig
            .on_repo("hosting.pull.list", json!({ "filter": "mine" }))
            .await;
        assert_eq!(code(&r), ErrorCode::AuthFailed);
        assert_eq!(reason(&r).as_deref(), Some("anonymous"));
        // Public data is served anonymously.
        let r = must(rig.on_repo("hosting.pull.list", json!({})).await);
        assert_eq!(r["items"].as_array().unwrap().len(), 2);
        rig.dispose().await;
    });
}

#[test]
fn paginates_with_opaque_cursors_and_respects_per_page() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        for i in 1..=7_u64 {
            rig.world.add_pull(
                &base_id(),
                Some(i),
                side(&format!("b{i}"), "a", Some(base_id()), Some(ORIGIN_URL)),
                |_| {},
            );
        }
        let mut all: Vec<u64> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut params = json!({ "perPage": 3 });
            if let Some(c) = &cursor {
                params["cursor"] = json!(c);
            }
            let p = must(rig.on_repo("hosting.pull.list", params).await);
            all.extend(numbers(&p));
            pages += 1;
            match p["nextCursor"].as_str() {
                None => break,
                Some(c) => cursor = Some(c.to_owned()),
            }
        }
        assert_eq!(all, [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(pages, 3);
        rig.dispose().await;
    });
}

#[test]
fn maps_a_pull_request_completely_sides_forks_deleted_forks_labels_users() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_repo("bob", "app", |r| {
            r.fork = true;
            r.parent = Some(base_id());
            r.https_clone_url = format!("https://{HOST}/bob/app.git");
        });
        let bob_app = HostedRepoId {
            host: HOST.into(),
            owner: "bob".into(),
            name: "app".into(),
        };
        rig.world.add_pull(
            &base_id(),
            Some(9),
            side(
                "fix",
                "d",
                Some(bob_app),
                Some(&format!("https://{HOST}/bob/app.git")),
            ),
            |p| {
                p.title = "Ünïcode — título 🚀".into();
                p.body = "line1\r\nline2\n".into();
                p.draft = true;
                p.author = HostedUser {
                    login: "bob".into(),
                    name: Some("Bob B".into()),
                    avatar_url: Some(format!("https://{HOST}/avatars/bob.png")),
                };
                p.review_state = HostedReviewState::ChangesRequested;
                p.mergeable = None;
                p.labels = vec!["a".into(), "b".into()];
                p.merged_at = None;
            },
        );
        rig.world
            .add_pull(&base_id(), Some(10), side("gone", "e", None, None), |_| {});
        let p = must(
            rig.on_repo("hosting.pull.get", json!({ "number": 9 }))
                .await,
        )["pullRequest"]
            .clone();
        assert_matches(
            &p,
            &json!({
                "number": 9,
                "title": "Ünïcode — título 🚀",
                "body": "line1\r\nline2\n",
                "draft": true,
                "state": "open",
                "author": {
                    "login": "bob",
                    "name": "Bob B",
                    "avatarUrl": format!("https://{HOST}/avatars/bob.png"),
                },
                "head": { "ref": "fix", "repo": { "owner": "bob", "name": "app" } },
                "base": { "ref": "main", "repo": base_id_json() },
                "checkoutRef": "refs/pull/9/head",
                "reviewState": "changesRequested",
                "mergeable": null,
                "labels": ["a", "b"],
            }),
        );
        let gone = must(
            rig.on_repo("hosting.pull.get", json!({ "number": 10 }))
                .await,
        )["pullRequest"]
            .clone();
        assert_matches(&gone["head"], &json!({ "repo": null, "cloneUrl": null }));
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_get_not_found_and_invalid_numbers_are_refused_at_the_boundary() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = rig
            .on_repo("hosting.pull.get", json!({ "number": 404 }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        // NaN reaches a JSON boundary as `null`.
        for n in [
            json!(0),
            json!(-1),
            json!(1.5),
            Value::Null,
            json!(1_u64 << 60),
            json!("7"),
        ] {
            let r = rig
                .on_repo("hosting.pull.get", json!({ "number": n }))
                .await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{n}");
        }
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_for_branch_finds_the_open_pull_request_of_a_head_branch() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        seed(&rig);
        let hit = must(
            rig.on_repo("hosting.pull.forBranch", json!({ "branch": "dark" }))
                .await,
        );
        assert_matches(&hit["pullRequest"], &json!({ "number": 1 }));
        let none = must(
            rig.on_repo("hosting.pull.forBranch", json!({ "branch": "none" }))
                .await,
        );
        assert_eq!(none["pullRequest"], Value::Null);
        let r = rig
            .on_repo("hosting.pull.forBranch", json!({ "branch": "--evil" }))
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_templates() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        assert_eq!(
            must(rig.on_repo("hosting.pull.templates", json!({})).await)["templates"],
            json!([])
        );
        rig.world.state().templates.insert(
            "acme/app".into(),
            vec![HostedPrTemplate {
                name: "default".into(),
                body: "## Summary\n".into(),
            }],
        );
        assert_eq!(
            must(rig.on_repo("hosting.pull.templates", json!({})).await)["templates"],
            json!([{ "name": "default", "body": "## Summary\n" }])
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_create_sends_the_spec_with_the_default_base_and_returns_the_pull_request() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = must(
            rig.on_repo(
                "hosting.pull.create",
                json!({
                    "title": "  Add dark mode  ",
                    "body": "Details",
                    "branch": "refs/heads/dark",
                    "draft": true,
                    "reviewers": ["bob"],
                    "assignees": ["ann"],
                    "labels": ["ui"],
                }),
            )
            .await,
        );
        assert_matches(
            &r["pullRequest"],
            &json!({
                "title": "Add dark mode",
                "draft": true,
                "head": { "ref": "dark" },
                "base": { "ref": "main" },
                "author": { "login": "ann" },
            }),
        );
        let spec = rig.world.calls_of("pullRequests.create")[0].args[1].clone();
        assert_eq!(
            spec,
            json!({
                "title": "Add dark mode",
                "body": "Details",
                "head": { "branch": "dark" },
                "base": "main",
                "draft": true,
                "reviewers": ["bob"],
                "assignees": ["ann"],
                "labels": ["ui"],
            })
        );
        let dup = rig
            .on_repo(
                "hosting.pull.create",
                json!({ "title": "Again", "branch": "dark" }),
            )
            .await;
        assert_eq!(code(&dup), ErrorCode::PreconditionFailed);
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_create_bad_titles_are_invalid_argument_and_never_reach_the_provider() {
    let rows = [
        ("empty title", json!({ "title": "", "branch": "x" })),
        ("blank title", json!({ "title": "   ", "branch": "x" })),
        (
            "overlong title",
            json!({ "title": "x".repeat(1025), "branch": "x" }),
        ),
    ];
    for (name, p) in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::default()).await;
            let r = rig.on_repo("hosting.pull.create", p).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{name}");
            assert!(
                rig.world.calls_of("pullRequests.create").is_empty(),
                "{name}"
            );
            rig.dispose().await;
        });
    }
}

#[test]
fn hosting_pull_create_refuses_bad_parameters_at_the_boundary() {
    let rows = [
        (
            "control character in the title",
            json!({ "title": "a\u{0}b", "branch": "x" }),
        ),
        (
            "branch with a leading dash",
            json!({ "title": "t", "branch": "-D" }),
        ),
        (
            "branch with a control character",
            json!({ "title": "t", "branch": "a\nb" }),
        ),
        (
            "too many reviewers",
            json!({ "title": "t", "branch": "x", "reviewers": vec!["bob"; 101] }),
        ),
        (
            "a label that is empty",
            json!({ "title": "t", "branch": "x", "labels": [""] }),
        ),
        (
            "a body over the limit",
            json!({ "title": "t", "branch": "x", "body": "x".repeat(1_000_001) }),
        ),
        (
            "a remote with a leading dash",
            json!({ "title": "t", "branch": "x", "headRemote": "--upload-pack=x" }),
        ),
        (
            "draft that is not a boolean",
            json!({ "title": "t", "branch": "x", "draft": "yes" }),
        ),
    ];
    for (name, p) in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::default()).await;
            let r = rig.on_repo("hosting.pull.create", p).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{name}");
            assert!(rig.world.calls().is_empty(), "{name}");
            rig.dispose().await;
        });
    }
}

#[test]
fn hosting_pull_create_keeps_crlf_and_tabs_in_the_body() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let body = "a\r\n\tb\r\n";
        must(
            rig.on_repo(
                "hosting.pull.create",
                json!({ "title": "t", "branch": "crlf", "body": body }),
            )
            .await,
        );
        assert_matches(
            &rig.world.calls_of("pullRequests.create")[0].args[1],
            &json!({ "body": body }),
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_create_with_an_unknown_head_repository_remote_is_not_found() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = rig
            .on_repo(
                "hosting.pull.create",
                json!({ "title": "t", "branch": "x", "headRemote": "nonexistent" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_merge_forwards_the_method_expected_head_and_options() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        seed(&rig);
        let r = must(
            rig.on_repo(
                "hosting.pull.merge",
                json!({
                    "number": 1,
                    "method": "squash",
                    "expectedHeadSha": "A".repeat(40),
                    "title": "Squashed",
                    "message": "body",
                    "deleteBranch": true,
                }),
            )
            .await,
        );
        assert_eq!(r, json!({ "merged": true, "sha": "a".repeat(40) }));
        assert_eq!(
            rig.world.calls_of("pullRequests.merge")[0].args[2],
            json!({
                "method": "squash",
                "expectedHeadSha": "a".repeat(40),
                "title": "Squashed",
                "message": "body",
                "deleteBranch": true,
            })
        );
        let pr = must(
            rig.on_repo("hosting.pull.get", json!({ "number": 1 }))
                .await,
        );
        assert_eq!(pr["pullRequest"]["state"], json!("merged"));
        let again = rig
            .on_repo(
                "hosting.pull.merge",
                json!({ "number": 1, "method": "merge" }),
            )
            .await;
        assert_eq!(code(&again), ErrorCode::PreconditionFailed);
        assert_eq!(reason(&again).as_deref(), Some("notMergeable"));
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_merge_refuses_when_the_head_moved_head_changed() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        seed(&rig);
        let r = rig
            .on_repo(
                "hosting.pull.merge",
                json!({ "number": 2, "method": "rebase", "expectedHeadSha": "f".repeat(40) }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        assert_eq!(reason(&r).as_deref(), Some("headChanged"));
        let pr = must(
            rig.on_repo("hosting.pull.get", json!({ "number": 2 }))
                .await,
        );
        assert_eq!(pr["pullRequest"]["state"], json!("open"));
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_merge_refuses_bad_parameters_at_the_boundary() {
    let rows = [
        json!({ "method": "fast-forward" }),
        json!({ "method": "merge", "expectedHeadSha": "abc" }),
        json!({ "method": "merge", "expectedHeadSha": "g".repeat(40) }),
        json!({ "method": "merge", "number": 0 }),
    ];
    for bad in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::default()).await;
            seed(&rig);
            let params = with(json!({ "number": 1, "method": "merge" }), &bad);
            let r = rig.on_repo("hosting.pull.merge", params).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{bad}");
            assert!(rig.world.calls_of("pullRequests.merge").is_empty(), "{bad}");
            rig.dispose().await;
        });
    }
}

#[test]
fn hosting_pull_review_submits_events_with_line_comments_and_suggestions() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        seed(&rig);
        let comments = json!([
            { "path": "src/ü.ts", "line": 12, "side": "right", "body": "Rename", "suggestion": "const x = 1;" },
            { "path": "a.txt", "line": 1, "side": "left", "body": "Why?" },
        ]);
        let r = must(
            rig.on_repo(
                "hosting.pull.review",
                json!({
                    "number": 1,
                    "event": "requestChanges",
                    "body": "Please fix\r\n",
                    "comments": comments,
                }),
            )
            .await,
        );
        assert_matches(&r, &json!({ "state": "requestChanges", "webUrl": null }));
        assert_eq!(
            rig.world.calls_of("pullRequests.review")[0].args[2],
            json!({ "event": "requestChanges", "body": "Please fix\r\n", "comments": comments })
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_review_refuses_a_bad_comment() {
    let rows = [
        (
            "line 0",
            json!({ "path": "a", "line": 0, "side": "right", "body": "x" }),
        ),
        (
            "negative line",
            json!({ "path": "a", "line": -3, "side": "right", "body": "x" }),
        ),
        (
            "fractional line",
            json!({ "path": "a", "line": 1.5, "side": "right", "body": "x" }),
        ),
        (
            "empty path",
            json!({ "path": "", "line": 1, "side": "right", "body": "x" }),
        ),
        (
            "bad side",
            json!({ "path": "a", "line": 1, "side": "top", "body": "x" }),
        ),
    ];
    for (name, comment) in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::default()).await;
            seed(&rig);
            let r = rig
                .on_repo(
                    "hosting.pull.review",
                    json!({ "number": 1, "event": "comment", "body": "", "comments": [comment] }),
                )
                .await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{name}");
            assert!(
                rig.world.calls_of("pullRequests.review").is_empty(),
                "{name}"
            );
            rig.dispose().await;
        });
    }
}

#[test]
fn hosting_pull_review_refuses_more_than_500_comments() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        seed(&rig);
        let comments: Vec<Value> = (0..501)
            .map(|_| json!({ "path": "a", "line": 1, "side": "right", "body": "x" }))
            .collect();
        let r = rig
            .on_repo(
                "hosting.pull.review",
                json!({ "number": 1, "event": "comment", "body": "", "comments": comments }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_diff_returns_the_unified_diff_huge_diffs_are_cut_and_flagged() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        seed(&rig);
        rig.world
            .state()
            .diffs
            .insert("acme/app#1".into(), "diff --git a/a b/a\r\n+ünï\r\n".into());
        assert_eq!(
            must(
                rig.on_repo("hosting.pull.diff", json!({ "number": 1 }))
                    .await
            ),
            json!({ "diff": "diff --git a/a b/a\r\n+ünï\r\n", "truncated": false })
        );
        rig.world
            .state()
            .diffs
            .insert("acme/app#2".into(), "x".repeat(MAX_DIFF_CHARS + 10));
        let big = must(
            rig.on_repo("hosting.pull.diff", json!({ "number": 2 }))
                .await,
        );
        assert_eq!(big["truncated"], json!(true));
        assert_eq!(big["diff"].as_str().unwrap().len(), MAX_DIFF_CHARS);
        let r = rig
            .on_repo("hosting.pull.diff", json!({ "number": 99 }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

/// Records the checkout call; every other member fails or is empty (the TS override).
struct ScriptedPulls {
    calls: Mutex<Vec<(u64, PullRequestCheckoutOptions, RunOptions)>>,
}

fn internal() -> AppError {
    AppError::new(ErrorCode::Internal, Message::new("k", "x"))
}

impl HostingPullRequestsApi for ScriptedPulls {
    fn list<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _q: &'a PullRequestListQuery,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(async { Err(internal()) })
    }

    fn get<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _n: u64,
        _r: Option<&'a str>,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(async { Err(internal()) })
    }

    fn for_branch<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _b: &'a str,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<HostedPullRequest>>> {
        Box::pin(async { Ok(None) })
    }

    fn templates<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn create<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _r: &'a PullRequestCreateRequest,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(async { Err(internal()) })
    }

    fn merge<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _n: u64,
        _spec: &'a HostedMergeSpec,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(async { Err(internal()) })
    }

    fn review<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _n: u64,
        _spec: &'a HostedReviewSpec,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(async { Err(internal()) })
    }

    fn diff<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _n: u64,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async { Ok(String::new()) })
    }

    fn checkout<'a>(
        &'a self,
        _s: &'a Arc<RepositorySession>,
        number: u64,
        opts: &'a PullRequestCheckoutOptions,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<PullRequestCheckoutResult>> {
        self.calls
            .lock()
            .unwrap()
            .push((number, opts.clone(), o.clone()));
        Box::pin(async move {
            Ok(PullRequestCheckoutResult {
                pull_request: HostedPullRequest {
                    number: 5,
                    title: "T".into(),
                    body: String::new(),
                    state: HostedPrState::Open,
                    draft: false,
                    author: user("bob"),
                    web_url: format!("https://{HOST}/acme/app/pull/5"),
                    head: side("fix", "a", None, None),
                    base: side("main", "b", Some(base_id()), None),
                    checkout_ref: None,
                    labels: Vec::new(),
                    assignees: Vec::new(),
                    reviewers: Vec::new(),
                    review_state: HostedReviewState::None,
                    mergeable: Some(true),
                    created_at: 1,
                    updated_at: 2,
                    merged_at: None,
                },
                branch: "bob-fix".into(),
                remote: "bob".into(),
                added_remote: true,
                reused_branch: false,
                tracking: true,
                start_point: "bob/fix".into(),
                worktree_path: Some("/tmp/wt".into()),
                journal_entry_ids: vec!["j1".into(), "j2".into(), "j3".into()],
            })
        })
    }
}

#[test]
fn hosting_pull_checkout_maps_options_and_the_result_and_uses_the_correlation_id_as_op_id() {
    run(|spawn| async move {
        let scripted = Arc::new(ScriptedPulls {
            calls: Mutex::new(Vec::new()),
        });
        let seen = Arc::clone(&scripted);
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                override_services: Some(Box::new(move |_real, s| {
                    s.pull_requests = seen;
                })),
                ..UnitOptions::default()
            },
        )
        .await;
        let reply = call_with(
            &rig.client,
            HostingPullCheckout::NAME,
            json!({
                "repoId": rig.repo_id,
                "number": 5,
                "mode": "worktree",
                "worktreePath": "/tmp/wt",
                "branchName": "bob-fix",
                "policy": "autostash",
                "remote": "origin",
            }),
            &ApiCallOptions {
                request_id: Some("co-1".into()),
                ..ApiCallOptions::default()
            },
        )
        .await;
        let r = must(reply);
        let op_id = r["opId"].as_str().unwrap().to_owned();
        assert!(op_id.ends_with("co-1"), "{op_id}");
        assert_eq!(r["journalEntryIds"], json!(["j1", "j2", "j3"]));
        assert_matches(
            &r["checkout"],
            &json!({
                "branch": "bob-fix",
                "remote": "bob",
                "addedRemote": true,
                "reusedBranch": false,
                "tracking": true,
                "startPoint": "bob/fix",
                "worktreePath": "/tmp/wt",
            }),
        );
        let calls = scripted.calls.lock().unwrap().clone();
        assert_eq!(calls[0].0, 5);
        assert_eq!(
            calls[0].1,
            PullRequestCheckoutOptions {
                mode: Some(PullRequestCheckoutMode::Worktree),
                worktree_path: Some("/tmp/wt".into()),
                branch_name: Some("bob-fix".into()),
                policy: Some(CheckoutPolicy::Autostash),
                remote: Some("origin".into()),
            }
        );
        assert_eq!(calls[0].2.op_id.as_deref(), Some(op_id.as_str()));
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_checkout_through_the_real_service_a_pr_whose_head_is_unavailable_is_not_found() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world
            .add_pull(&base_id(), Some(3), side("old", "c", None, None), |_| {});
        let r = rig
            .on_repo("hosting.pull.checkout", json!({ "number": 3 }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        assert_eq!(reason(&r).as_deref(), Some("headUnavailable"));
        assert!(
            rig.facade_calls()
                .iter()
                .all(|c| !c.method.starts_with("branches"))
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_pull_checkout_refuses_bad_parameters_at_the_boundary() {
    let rows = [
        json!({ "mode": "raft" }),
        json!({ "policy": "yolo" }),
        json!({ "branchName": "-x" }),
        json!({ "worktreePath": "a\u{0}b" }),
        json!({ "number": 0 }),
    ];
    for bad in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::default()).await;
            let r = rig
                .on_repo("hosting.pull.checkout", with(json!({ "number": 1 }), &bad))
                .await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{bad}");
            rig.dispose().await;
        });
    }
}
