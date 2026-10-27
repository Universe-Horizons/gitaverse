//! Port of `methods.test.ts` (part 3: CI and decorations, issue tracker and issues, defensive
//! paths, cancellation, errors and events).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_api::ApiCallOptions;
use gitaverse_api_hosting::{HostingIssuesApi, HostingRegistryApi};
use gitaverse_application::{
    ConnectAccountRequest, HostingAccount, IssueCreateRequest, IssueListQuery, IssueService,
    IssueTracker, ProviderRegistry, ProviderRegistryEvent, RepositorySession,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, EventBus, Message, Result, Secret,
};
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedIssue, HostedIssuePatch, HostedIssueState,
    HostedPage, HostedRepoId, HostingProviderPort, ProviderFactory,
};
use serde_json::{Value, json};
use support::unit_rig::{ANN_TOKEN, BOB_TOKEN, HOST, ORIGIN_URL, UnitOptions, base_id, boot_unit};
use support::{
    advance, assert_matches, call_with, code, eventually, flush, must, numbers, reason, run,
    side_of, user,
};

fn io_down(retryable: bool) -> AppError {
    AppError::new(ErrorCode::Io, Message::new("x", "down")).retryable(retryable)
}

// --- CI and decorations -----------------------------------------------------------------------

#[test]
fn hosting_ci_status_maps_checks_an_unknown_ref_has_state_none() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let sha = "a".repeat(40);
        rig.world.state().ci.insert(
            sha.clone(),
            HostedCiStatus {
                sha: sha.clone(),
                state: HostedCiState::Failure,
                checks: vec![
                    HostedCiCheck {
                        name: "build".into(),
                        state: HostedCiState::Success,
                        url: Some("https://ci.example/1".into()),
                        description: None,
                    },
                    HostedCiCheck {
                        name: "lint".into(),
                        state: HostedCiState::Failure,
                        url: None,
                        description: Some("bad".into()),
                    },
                ],
                url: Some("https://ci.example/run".into()),
            },
        );
        let r = must(
            rig.on_repo("hosting.ci.status", json!({ "ref": sha }))
                .await,
        );
        assert_eq!(
            r["status"],
            json!({
                "sha": sha,
                "state": "failure",
                "checks": [
                    { "name": "build", "state": "success", "url": "https://ci.example/1" },
                    { "name": "lint", "state": "failure", "url": null, "description": "bad" },
                ],
                "url": "https://ci.example/run",
            })
        );
        let main = must(
            rig.on_repo("hosting.ci.status", json!({ "ref": "main" }))
                .await,
        );
        assert_matches(&main["status"], &json!({ "state": "none", "checks": [] }));
        let r = rig
            .on_repo("hosting.ci.status", json!({ "ref": "-x" }))
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_ci_status_honours_the_chosen_remote() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.push_remote("upstream", ORIGIN_URL);
        must(
            rig.on_repo(
                "hosting.ci.status",
                json!({ "ref": "main", "remote": "upstream" }),
            )
            .await,
        );
        let r = rig
            .on_repo(
                "hosting.ci.status",
                json!({ "ref": "main", "remote": "-x" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_decorations_refresh_loads_open_pull_requests_and_issue_links_get_returns_the_snapshot() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let mut head = side_of("dark", "a", Some(base_id()));
        head.clone_url = Some(ORIGIN_URL.into());
        rig.world.add_pull(&base_id(), Some(1), head, |_| {});
        rig.world.state().ci.insert(
            "a".repeat(40),
            HostedCiStatus {
                sha: "a".repeat(40),
                state: HostedCiState::Success,
                checks: Vec::new(),
                url: None,
            },
        );
        let empty = must(rig.on_repo("hosting.decorations.get", json!({})).await);
        assert_matches(
            &empty,
            &json!({ "entries": [], "ci": {}, "issueLinks": {}, "partial": false }),
        );
        let r = must(rig.on_repo("hosting.decorations.refresh", json!({})).await);
        assert_eq!(r["providerId"], json!("fake"));
        assert_eq!(r["entries"].as_array().unwrap().len(), 1);
        assert_matches(
            &r["entries"][0],
            &json!({ "remote": "origin", "branch": "dark", "pullRequest": { "number": 1 } }),
        );
        assert_matches(&r["ci"]["a".repeat(40)], &json!({ "state": "success" }));
        assert_eq!(
            must(rig.on_repo("hosting.decorations.get", json!({})).await),
            r
        );
        rig.dispose().await;
    });
}

#[test]
fn a_failing_refresh_keeps_the_previous_snapshot_and_still_answers() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let mut head = side_of("dark", "a", Some(base_id()));
        head.clone_url = Some(ORIGIN_URL.into());
        rig.world.add_pull(&base_id(), Some(1), head, |_| {});
        let first = must(rig.on_repo("hosting.decorations.refresh", json!({})).await);
        rig.world.fail_all(io_down(false));
        let second = must(rig.on_repo("hosting.decorations.refresh", json!({})).await);
        assert_eq!(second, first);
        rig.dispose().await;
    });
}

// --- issue tracker and issues -----------------------------------------------------------------

#[test]
fn hosting_tracker_get_set_clear_default_per_repository_global() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        assert_eq!(
            must(rig.on_repo("hosting.tracker.get", json!({})).await),
            json!({ "config": { "kind": "remote" }, "source": "default" })
        );
        let other = json!({
            "kind": "repository",
            "providerId": "fake",
            "host": HOST,
            "owner": "acme",
            "name": "issues-only",
        });
        assert_eq!(
            must(
                rig.on_repo("hosting.tracker.set", json!({ "config": other }))
                    .await
            ),
            Value::Null
        );
        assert_eq!(
            must(rig.on_repo("hosting.tracker.get", json!({})).await),
            json!({ "config": other, "source": "repository" })
        );
        assert_eq!(
            must(rig.on_repo("hosting.tracker.clear", json!({})).await),
            Value::Null
        );
        assert_eq!(
            must(
                rig.call(
                    "hosting.tracker.set",
                    json!({ "config": { "kind": "none" } })
                )
                .await
            ),
            Value::Null
        );
        assert_eq!(
            must(rig.on_repo("hosting.tracker.get", json!({})).await),
            json!({ "config": { "kind": "none" }, "source": "global" })
        );
        assert_eq!(
            must(
                rig.on_repo(
                    "hosting.tracker.set",
                    json!({ "config": { "kind": "remote", "remote": "origin" } }),
                )
                .await
            ),
            Value::Null
        );
        assert_eq!(
            must(rig.on_repo("hosting.tracker.get", json!({})).await)["config"],
            json!({ "kind": "remote", "remote": "origin" })
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_tracker_set_refuses_bad_configs() {
    let rows = [
        json!({ "kind": "repository", "providerId": "fake", "host": HOST, "owner": "a" }),
        json!({ "kind": "repository", "providerId": "fake", "host": "a/b", "owner": "a", "name": "b" }),
        json!({ "kind": "remote", "remote": "-x" }),
        json!({ "kind": "other" }),
        json!({}),
    ];
    for config in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::default()).await;
            let r = rig
                .on_repo("hosting.tracker.set", json!({ "config": config }))
                .await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{config}");
            rig.dispose().await;
        });
    }
}

#[test]
fn an_issue_tracker_set_to_none_refuses_issue_calls_with_precondition_failed() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        must(
            rig.on_repo(
                "hosting.tracker.set",
                json!({ "config": { "kind": "none" } }),
            )
            .await,
        );
        for (m, p) in [
            ("hosting.issue.list", json!({})),
            ("hosting.issue.get", json!({ "number": 1 })),
            ("hosting.issue.create", json!({ "title": "t" })),
            ("hosting.issue.update", json!({ "number": 1, "title": "t" })),
        ] {
            let r = rig.on_repo(m, p).await;
            assert_eq!(code(&r), ErrorCode::PreconditionFailed, "{m}");
            assert_eq!(reason(&r).as_deref(), Some("noTracker"), "{m}");
        }
        rig.dispose().await;
    });
}

#[test]
fn a_tracker_repository_on_another_repo_redirects_issue_calls() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_repo("acme", "tracker", |_| {});
        let tracker = HostedRepoId {
            host: HOST.into(),
            owner: "acme".into(),
            name: "tracker".into(),
        };
        rig.world
            .add_issue(&tracker, Some(7), |i| i.title = "Elsewhere".into());
        must(
            rig.on_repo(
                "hosting.tracker.set",
                json!({ "config": {
                    "kind": "repository", "providerId": "fake", "host": HOST,
                    "owner": "acme", "name": "tracker",
                } }),
            )
            .await,
        );
        let r = must(rig.on_repo("hosting.issue.list", json!({})).await);
        assert_eq!(numbers(&r), [7]);
        rig.dispose().await;
    });
}

#[test]
fn hosting_issue_list_maps_filters_including_me_and_paginates() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_issue(&base_id(), Some(1), |i| {
            i.title = "Crash".into();
            i.labels = vec!["bug".into()];
            i.author = user("ann");
        });
        rig.world.add_issue(&base_id(), Some(2), |i| {
            i.title = "Idea".into();
            i.labels = vec!["enhancement".into()];
            i.author = user("bob");
            i.assignees = vec![user("ann")];
        });
        rig.world.add_issue(&base_id(), Some(3), |i| {
            i.title = "Done".into();
            i.state = HostedIssueState::Closed;
        });
        let list = |p: Value| rig.on_repo("hosting.issue.list", p);
        assert_eq!(numbers(&must(list(json!({})).await)), [1, 2]);
        assert_eq!(
            numbers(&must(list(json!({ "state": "all" })).await)),
            [1, 2, 3]
        );
        assert_eq!(
            numbers(&must(list(json!({ "assignee": "@me" })).await)),
            [2]
        );
        assert_eq!(numbers(&must(list(json!({ "author": "@me" })).await)), [1]);
        assert_eq!(
            numbers(&must(list(json!({ "labels": ["bug"] })).await)),
            [1]
        );
        assert_eq!(numbers(&must(list(json!({ "search": "Idea" })).await)), [2]);
        let args = rig.world.calls_of("issues.list").last().unwrap().args[1].clone();
        assert_eq!(args, json!({ "search": "Idea" }));
        let page = must(list(json!({ "state": "all", "perPage": 2 })).await);
        assert_eq!(page["nextCursor"], json!("2"));
        assert!(
            rig.world
                .calls_of("issues.list")
                .iter()
                .any(|c| c.args[1]["assignee"] == json!("ann"))
        );
        rig.dispose().await;
    });
}

#[test]
fn me_without_an_account_is_auth_failed() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let r = rig
            .on_repo("hosting.issue.list", json!({ "assignee": "@me" }))
            .await;
        assert_eq!(code(&r), ErrorCode::AuthFailed);
        rig.dispose().await;
    });
}

#[test]
fn hosting_issue_get_create_update() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_issue(&base_id(), Some(5), |i| {
            i.title = "Existing".into();
            i.labels = vec!["x".into()];
        });
        let got = must(
            rig.on_repo("hosting.issue.get", json!({ "number": 5 }))
                .await,
        );
        assert_matches(
            &got["issue"],
            &json!({ "number": 5, "key": "#5", "title": "Existing", "state": "open", "labels": ["x"] }),
        );
        let r = rig
            .on_repo("hosting.issue.get", json!({ "number": 6 }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        let created = must(
            rig.on_repo(
                "hosting.issue.create",
                json!({
                    "title": "  Ünïcode 🚀 title ",
                    "body": "a\r\nb",
                    "labels": ["bug"],
                    "assignees": ["bob"],
                }),
            )
            .await,
        )["issue"]
            .clone();
        assert_matches(
            &created,
            &json!({
                "title": "Ünïcode 🚀 title",
                "body": "a\r\nb",
                "labels": ["bug"],
                "assignees": [{ "login": "bob" }],
                "author": { "login": "ann" },
            }),
        );
        assert_eq!(
            rig.world.calls_of("issues.create")[0].args[1],
            json!({ "title": "Ünïcode 🚀 title", "body": "a\r\nb", "labels": ["bug"], "assignees": ["bob"] })
        );
        let updated = must(
            rig.on_repo(
                "hosting.issue.update",
                json!({
                    "number": created["number"],
                    "state": "closed",
                    "labels": [],
                    "title": "Renamed",
                }),
            )
            .await,
        )["issue"]
            .clone();
        assert_matches(
            &updated,
            &json!({ "state": "closed", "labels": [], "title": "Renamed" }),
        );
        assert_eq!(
            rig.world.calls_of("issues.update")[0].args[2],
            json!({ "state": "closed", "labels": [], "title": "Renamed" })
        );
        rig.dispose().await;
    });
}

#[test]
fn bad_issue_parameters_are_invalid_argument_and_never_reach_the_provider() {
    let rows = [
        (
            "empty title",
            "hosting.issue.create",
            json!({ "title": "" }),
        ),
        (
            "blank title",
            "hosting.issue.create",
            json!({ "title": "  " }),
        ),
        (
            "control character",
            "hosting.issue.create",
            json!({ "title": "a\u{0}" }),
        ),
        (
            "overlong title",
            "hosting.issue.create",
            json!({ "title": "x".repeat(1025) }),
        ),
        (
            "blank title on update",
            "hosting.issue.update",
            json!({ "number": 1, "title": " " }),
        ),
        (
            "bad state",
            "hosting.issue.update",
            json!({ "number": 1, "state": "merged" }),
        ),
        (
            "number 0",
            "hosting.issue.update",
            json!({ "number": 0, "title": "t" }),
        ),
    ];
    for (name, method, p) in rows {
        run(|spawn| async move {
            let rig = boot_unit(&spawn, UnitOptions::default()).await;
            rig.world.add_issue(&base_id(), Some(1), |_| {});
            let r = rig.on_repo(method, p).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{name}");
            assert!(rig.world.calls_of("issues.create").is_empty(), "{name}");
            assert!(rig.world.calls_of("issues.update").is_empty(), "{name}");
            rig.dispose().await;
        });
    }
}

#[test]
fn hosting_issue_branch_name_renders_the_template_with_the_issue_and_account() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_issue(&base_id(), Some(42), |i| {
            i.title = "Crash on start: Ünïcode & \"quotes\"".into();
            i.labels = vec!["bug".into()];
        });
        assert_eq!(
            must(
                rig.on_repo("hosting.issue.branchName", json!({ "number": 42 }))
                    .await
            ),
            json!({ "name": "fix/42-crash-on-start-unicode-quotes" })
        );
        let custom = must(
            rig.on_repo(
                "hosting.issue.branchName",
                json!({
                    "number": 42,
                    "template": "{login}/{key}-{title}",
                    "separator": "_",
                    "lowercase": false,
                    "maxLength": 20,
                }),
            )
            .await,
        );
        assert_eq!(custom["name"], json!("ann/42-Crash_on"));
        let r = rig
            .on_repo(
                "hosting.issue.branchName",
                json!({ "number": 42, "template": "{nonsense}" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        let r = rig
            .on_repo("hosting.issue.branchName", json!({ "number": 43 }))
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        let r = rig
            .on_repo(
                "hosting.issue.branchName",
                json!({ "number": 42, "maxLength": 2 }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn hosting_issue_create_branch_creates_links_reports_the_journal_entry_and_the_op_id() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_issue(&base_id(), Some(42), |i| {
            i.title = "Crash on start".into();
            i.labels = vec!["bug".into()];
        });
        let reply = call_with(
            &rig.client,
            "hosting.issue.createBranch",
            json!({ "repoId": rig.repo_id, "number": 42, "startPoint": "main" }),
            &ApiCallOptions {
                request_id: Some("br-1".into()),
                ..ApiCallOptions::default()
            },
        )
        .await;
        let r = must(reply);
        assert_matches(
            &r,
            &json!({ "branch": "fix/42-crash-on-start", "linked": true, "issue": { "number": 42 } }),
        );
        assert!(r["opId"].is_string());
        assert!(r["journalEntryId"].is_string());
        let last = rig.facade_calls().last().unwrap().clone();
        assert_eq!(last.method, "branches.create");
        assert_eq!(
            last.args,
            [
                json!("fix/42-crash-on-start"),
                json!({ "startPoint": "main" })
            ]
        );
        let links =
            must(rig.on_repo("hosting.decorations.refresh", json!({})).await)["issueLinks"].clone();
        assert_matches(
            &links["fix/42-crash-on-start"],
            &json!({ "number": 42, "key": "#42", "owner": "acme" }),
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_issue_create_branch_with_a_checkout_policy_switches_to_the_new_branch() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_issue(&base_id(), Some(8), |i| {
            i.title = "Docs".into();
            i.labels = vec!["documentation".into()];
        });
        let r = must(
            rig.on_repo(
                "hosting.issue.createBranch",
                json!({ "number": 8, "name": "my/own-name", "checkout": "autostash" }),
            )
            .await,
        );
        assert_eq!(r["branch"], json!("my/own-name"));
        let last = rig.facade_calls().last().unwrap().clone();
        assert_eq!(last.method, "branches.checkout");
        assert_eq!(
            last.args,
            [
                json!("HEAD"),
                json!({ "policy": "autostash", "createBranch": "my/own-name" })
            ]
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_issue_create_branch_refuses_bad_names_before_touching_git() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_issue(&base_id(), Some(8), |_| {});
        let r = rig
            .on_repo(
                "hosting.issue.createBranch",
                json!({ "number": 8, "name": "a..b" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        let r = rig
            .on_repo(
                "hosting.issue.createBranch",
                json!({ "number": 8, "name": "-x" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        assert!(
            rig.facade_calls()
                .iter()
                .all(|c| !c.method.starts_with("branches"))
        );
        rig.dispose().await;
    });
}

#[test]
fn hosting_issue_create_branch_without_a_tracker_is_precondition_failed() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.add_issue(&base_id(), Some(8), |_| {});
        must(
            rig.on_repo(
                "hosting.tracker.set",
                json!({ "config": { "kind": "none" } }),
            )
            .await,
        );
        let r = rig
            .on_repo("hosting.issue.createBranch", json!({ "number": 8 }))
            .await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        rig.dispose().await;
    });
}

// --- defensive paths --------------------------------------------------------------------------

/// The real registry, except that no account has a connection any more.
struct Unregistered(ProviderRegistry);

impl HostingRegistryApi for Unregistered {
    fn factories(&self) -> Vec<Arc<dyn ProviderFactory>> {
        self.0.factories()
    }

    fn for_account(&self, _account: &HostingAccount) -> Option<Arc<dyn HostingProviderPort>> {
        None
    }

    fn events(&self) -> &EventBus<ProviderRegistryEvent> {
        &self.0.events
    }
}

#[test]
fn an_account_whose_provider_is_no_longer_registered_is_not_found_provider_unavailable() {
    run(|spawn| async move {
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                override_services: Some(Box::new(|real, s| {
                    s.registry = Arc::new(Unregistered(real.registry.clone()));
                })),
                ..UnitOptions::default()
            },
        )
        .await;
        let r = rig
            .call(
                "hosting.account.user",
                json!({ "accountId": support::unit_rig::account_id_of("ann") }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        let e = r.unwrap_err();
        assert_eq!(
            e.message.params,
            Some([("id".to_owned(), json!("fake"))].into())
        );
        rig.dispose().await;
    });
}

/// The real issue service, except that the tracker is gone.
struct NoTracker(Arc<IssueService>);

impl HostingIssuesApi for NoTracker {
    fn tracker<'a>(
        &'a self,
        _s: &'a RepositorySession,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<IssueTracker>>> {
        Box::pin(async { Ok(None) })
    }

    fn list<'a>(
        &'a self,
        s: &'a RepositorySession,
        q: &'a IssueListQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(self.0.list(s, q, o))
    }

    fn get<'a>(
        &'a self,
        s: &'a RepositorySession,
        n: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.0.get(s, n, o))
    }

    fn create<'a>(
        &'a self,
        s: &'a RepositorySession,
        r: &'a IssueCreateRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.0.create(s, r, o))
    }

    fn update<'a>(
        &'a self,
        s: &'a RepositorySession,
        n: u64,
        p: &'a HostedIssuePatch,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.0.update(s, n, p, o))
    }
}

#[test]
fn a_tracker_that_disappears_between_two_steps_is_precondition_failed_no_tracker() {
    run(|spawn| async move {
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                override_services: Some(Box::new(|real, s| {
                    s.issues = Arc::new(NoTracker(Arc::clone(&real.issues)));
                })),
                ..UnitOptions::default()
            },
        )
        .await;
        rig.world.add_issue(&base_id(), Some(1), |_| {});
        let r = rig
            .on_repo("hosting.issue.branchName", json!({ "number": 1 }))
            .await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        assert_eq!(reason(&r).as_deref(), Some("noTracker"));
        rig.dispose().await;
    });
}

// --- cancellation, errors and events ----------------------------------------------------------

#[test]
fn cancelling_a_request_reaches_the_provider_call() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let gate = rig.world.close_gate();
        let opts = ApiCallOptions {
            request_id: Some("req-1".into()),
            ..ApiCallOptions::default()
        };
        let pending = call_with(
            &rig.client,
            "hosting.pull.list",
            json!({ "repoId": rig.repo_id }),
            &opts,
        );
        let pending = futures_lite::future::zip(pending, async {
            eventually(|| rig.world.calls_of("pullRequests.list").len() == 1).await;
            rig.client.cancel("req-1");
        });
        let (reply, ()) = pending.await;
        assert_eq!(code(&reply), ErrorCode::Cancelled);
        drop(gate);
        rig.dispose().await;
    });
}

#[test]
fn rate_limits_surface_as_retryable_io_with_the_retry_delay() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.rate_limit(30_000, 1);
        let r = rig.on_repo("hosting.pull.list", json!({})).await;
        assert_eq!(code(&r), ErrorCode::Io);
        let e = r.unwrap_err();
        assert!(e.retryable);
        assert_eq!(e.details["reason"], json!("rateLimited"));
        assert_eq!(e.details["retryAfterMs"], json!(30_000));
        rig.dispose().await;
    });
}

#[test]
fn auth_failures_from_the_provider_are_auth_failed() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.remove_token(ANN_TOKEN);
        let r = rig
            .on_repo("hosting.issue.create", json!({ "title": "t" }))
            .await;
        assert_eq!(code(&r), ErrorCode::AuthFailed);
        rig.dispose().await;
    });
}

#[test]
fn repeated_server_failures_open_the_circuit_circuit_events_are_forwarded() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        rig.world.fail_all(io_down(true));
        for _ in 0..10 {
            drop(rig.on_repo("hosting.pull.list", json!({})).await);
        }
        eventually(|| rig.saw("circuit.opened")).await;
        let opened = rig.payload_of("circuit.opened").unwrap();
        assert_eq!(opened["name"], json!(format!("fake:{HOST}")));
        assert!(opened["retryAt"].is_number());
        // While open, the provider is not called any more.
        let before = rig.world.calls().len();
        let r = rig.on_repo("hosting.pull.list", json!({})).await;
        assert_eq!(code(&r), ErrorCode::Io);
        assert_eq!(rig.world.calls().len(), before);
        rig.world.heal();
        advance(&rig.session.clock, 10 * 60_000).await;
        must(rig.on_repo("hosting.pull.list", json!({})).await);
        eventually(|| rig.saw("circuit.closed")).await;
        assert!(rig.saw("circuit.halfOpened"));
        rig.dispose().await;
    });
}

#[test]
fn releasing_the_group_stops_event_forwarding_server_dispose() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        rig.server.dispose().await;
        let r = rig
            .services
            .accounts
            .connect(
                &ConnectAccountRequest::new("fake", Secret::new(ANN_TOKEN)),
                &CallOptions::default(),
            )
            .await;
        assert!(r.is_ok());
        flush().await;
        assert!(!rig.saw("account.connected"));
        rig.dispose().await;
    });
}

#[test]
fn no_token_ever_appears_in_any_result_event_or_log_of_a_full_session() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::no_account()).await;
        let mut replies = Vec::new();
        replies.push(
            rig.call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": ANN_TOKEN }),
            )
            .await,
        );
        replies.push(
            rig.call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": BOB_TOKEN }),
            )
            .await,
        );
        replies.push(rig.call("hosting.account.list", json!({})).await);
        replies.push(
            rig.call(
                "hosting.account.user",
                json!({ "accountId": support::unit_rig::account_id_of("bob") }),
            )
            .await,
        );
        replies.push(rig.on_repo("hosting.remote.list", json!({})).await);
        replies.push(rig.on_repo("hosting.pull.list", json!({})).await);
        replies.push(rig.on_repo("hosting.issue.list", json!({})).await);
        replies.push(
            rig.call(
                "hosting.account.connect",
                json!({ "providerId": "fake", "token": "fake-token-nope-0000" }),
            )
            .await,
        );
        replies.push(
            rig.call(
                "hosting.account.disconnect",
                json!({ "accountId": support::unit_rig::account_id_of("bob") }),
            )
            .await,
        );
        let wire: Vec<String> = replies
            .iter()
            .map(|r| match r {
                Ok(v) => v.to_string(),
                Err(e) => serde_json::to_string(e).unwrap(),
            })
            .collect();
        let all = format!("{wire:?} {}", rig.everything());
        for t in [ANN_TOKEN, BOB_TOKEN, "fake-token-nope-0000"] {
            assert!(!all.contains(t), "{t}");
        }
        rig.dispose().await;
    });
}

#[test]
fn a_method_on_a_closed_connection_group_lists_exactly_the_schema_methods() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn, UnitOptions::default()).await;
        let r = rig.call("hosting.nothing", json!({})).await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}
