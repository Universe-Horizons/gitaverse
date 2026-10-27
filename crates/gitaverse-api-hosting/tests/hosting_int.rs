//! Port of `hosting.int.test.ts`: end to end through the API, over the in-process and the
//! channel transports (TS: in-process and `MessagePort`), against real git and local bare
//! repositories that stand in for the hosting service (an in-memory fake world speaks the
//! provider port): accounts and OAuth events, pull request listing, checkout of
//! same-repository, fork and deleted-fork pull requests and into a new worktree, rollback and
//! undo, branch from issue, decorations, cancellation, and the guarantee that no token crosses
//! the wire.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests write worktree files with std::fs"
)]

mod support;

use std::future::Future;

use gitaverse_api::ApiCallOptions;
use gitaverse_api::Spawner;
use gitaverse_kernel::ErrorCode;
use serde_json::{Value, json};
use support::rig::{HostingRig, TRANSPORT_KINDS, TransportKind, boot_hosting};
use support::unit_rig::{ANN_TOKEN, HOST, oauth_endpoints};
use support::{
    assert_matches, call_with, code, eventually, json_response, must, numbers, post, query_param,
    reason, run,
};

/// Runs `flow` once per transport kind, each on a fresh rig (TS `describe.each`).
fn each_transport<F, Fut>(flow: F)
where
    F: Fn(HostingRig) -> Fut,
    Fut: Future<Output = HostingRig>,
{
    let flow = &flow;
    for kind in TRANSPORT_KINDS {
        run(|spawn: Spawner| async move {
            let rig = boot_hosting(&spawn, kind).await;
            let rig = flow(rig).await;
            rig.dispose().await;
        });
    }
}

fn titles(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["title"].as_str().unwrap().to_owned())
        .collect()
}

fn kind_name(kind: TransportKind) -> &'static str {
    match kind {
        TransportKind::InProcess => "in-process",
        TransportKind::Channel => "channel",
    }
}

#[test]
#[ignore = "real-git"]
fn connects_an_account_lists_pull_requests_and_answers_hosted_remotes() {
    each_transport(|rig| async move {
        let connected = rig.connect().await;
        assert_matches(
            &connected["account"],
            &json!({ "login": "ann", "host": HOST }),
        );
        eventually(|| rig.saw("account.connected")).await;
        let remotes = must(rig.call("hosting.remote.list", json!({})).await);
        let list = remotes["remotes"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_matches(
            &list[0],
            &json!({ "remote": "origin", "providerId": "fake", "accountId": connected["account"]["id"] }),
        );
        let all = must(rig.call("hosting.pull.list", json!({})).await);
        assert_eq!(titles(&all), ["Same repo", "From fork", "Deleted fork"]);
        let mine = must(
            rig.call("hosting.pull.list", json!({ "filter": "mine" }))
                .await,
        );
        assert_eq!(numbers(&mine), [1]);
        let paged = must(rig.call("hosting.pull.list", json!({ "perPage": 2 })).await);
        assert_eq!(paged["items"].as_array().unwrap().len(), 2);
        assert_eq!(paged["nextCursor"], json!("2"));
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn checks_out_a_same_repository_pull_request_each_journal_entry_undoes_it() {
    each_transport(|rig| async move {
        rig.connect().await;
        let before = rig.stack.state();
        let r = must(
            rig.call("hosting.pull.checkout", json!({ "number": 1 }))
                .await,
        );
        assert_matches(
            &r["checkout"],
            &json!({
                "branch": "feature",
                "remote": "origin",
                "addedRemote": false,
                "startPoint": "origin/feature",
                "tracking": true,
            }),
        );
        assert_ne!(r["opId"].as_str().unwrap(), "");
        assert_eq!(rig.head(), rig.shas.feature);
        assert_eq!(rig.branch(), "feature");
        assert_eq!(rig.upstream_of("feature"), "origin/feature");
        let ids = r["journalEntryIds"].as_array().unwrap().len();
        assert!(ids >= 2);
        rig.undo(ids).await;
        assert_eq!(rig.branch(), "main");
        assert_eq!(rig.stack.state(), before);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn checks_out_a_fork_pull_request_adds_the_fork_remote_and_tracks_it_undo_removes_both() {
    each_transport(|rig| async move {
        rig.connect().await;
        let before = rig.stack.state();
        let r = must(
            rig.call("hosting.pull.checkout", json!({ "number": 2 }))
                .await,
        );
        assert_matches(
            &r["checkout"],
            &json!({ "branch": "bob-fix", "remote": "bob", "addedRemote": true, "tracking": true }),
        );
        assert_eq!(rig.remotes(), ["bob", "origin"]);
        assert_eq!(rig.head(), rig.shas.fix);
        assert_eq!(rig.upstream_of("bob-fix"), "bob/fix");
        rig.undo(r["journalEntryIds"].as_array().unwrap().len())
            .await;
        assert_eq!(rig.remotes(), ["origin"]);
        assert_eq!(rig.stack.state(), before);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn checks_out_a_pull_request_whose_fork_was_deleted_through_its_pr_ref() {
    each_transport(|rig| async move {
        rig.connect().await;
        let r = must(
            rig.call("hosting.pull.checkout", json!({ "number": 3 }))
                .await,
        );
        assert_matches(
            &r["checkout"],
            &json!({ "branch": "old", "startPoint": "origin/pr/3" }),
        );
        assert_eq!(rig.head(), rig.shas.gone);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn checks_out_into_a_new_worktree_and_leaves_the_main_worktree_alone() {
    each_transport(|rig| async move {
        rig.connect().await;
        let before = rig.head();
        let path = rig
            .stack
            .local
            .repo
            .path()
            .parent()
            .unwrap()
            .join(format!("wt-pr-2-{}", kind_name(rig.kind)));
        let path_text = path.to_string_lossy().into_owned();
        let r = must(
            rig.call(
                "hosting.pull.checkout",
                json!({ "number": 2, "mode": "worktree", "worktreePath": path_text }),
            )
            .await,
        );
        assert_eq!(r["checkout"]["worktreePath"], json!(path_text));
        assert!(path.join("fix.txt").exists());
        assert_eq!(rig.head(), before);
        assert!(
            rig.git(&["worktree", "list", "--porcelain"])
                .contains("branch refs/heads/bob-fix")
        );
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn a_refused_switch_local_changes_rolls_the_fork_remote_back_autostash_then_succeeds() {
    each_transport(|rig| async move {
        rig.connect().await;
        std::fs::write(rig.stack.local.repo.path().join("a.txt"), "local edit\n").unwrap();
        let refused = rig
            .call("hosting.pull.checkout", json!({ "number": 2 }))
            .await;
        assert!(
            [
                ErrorCode::UnstagedChanges,
                ErrorCode::WouldOverwrite,
                ErrorCode::PreconditionFailed
            ]
            .contains(&code(&refused)),
            "{refused:?}"
        );
        assert_eq!(rig.remotes(), ["origin"]);
        let ok = must(
            rig.call(
                "hosting.pull.checkout",
                json!({ "number": 2, "policy": "autostash" }),
            )
            .await,
        );
        assert_eq!(ok["checkout"]["branch"], json!("bob-fix"));
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn a_name_taken_by_an_unrelated_branch_is_refused_and_nothing_stays_behind() {
    each_transport(|rig| async move {
        rig.connect().await;
        rig.git(&["branch", "bob-fix", "main"]);
        rig.git(&["branch", "pr/2", "main"]);
        let r = rig
            .call("hosting.pull.checkout", json!({ "number": 2 }))
            .await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        assert_eq!(reason(&r).as_deref(), Some("branchExists"));
        assert_eq!(rig.remotes(), ["origin"]);
        assert_eq!(rig.branch(), "main");
        // An explicit name is the way out.
        let ok = must(
            rig.call(
                "hosting.pull.checkout",
                json!({ "number": 2, "branchName": "review-2" }),
            )
            .await,
        );
        assert_eq!(ok["checkout"]["branch"], json!("review-2"));
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_an_invalid_explicit_branch_name_before_anything_happens() {
    each_transport(|rig| async move {
        rig.connect().await;
        let r = rig
            .call(
                "hosting.pull.checkout",
                json!({ "number": 2, "branchName": "a..b" }),
            )
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        assert_eq!(rig.remotes(), ["origin"]);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn creates_a_branch_from_an_issue_journaled_linked_and_switches_to_it() {
    each_transport(|rig| async move {
        rig.connect().await;
        let before = rig.stack.state();
        let name = must(
            rig.call("hosting.issue.branchName", json!({ "number": 42 }))
                .await,
        );
        assert_eq!(name["name"], json!("fix/42-crash-on-start"));
        let r = must(
            rig.call(
                "hosting.issue.createBranch",
                json!({ "number": 42, "checkout": "refuse" }),
            )
            .await,
        );
        assert_matches(
            &r,
            &json!({ "branch": "fix/42-crash-on-start", "linked": true }),
        );
        assert!(r["journalEntryId"].is_string());
        assert_eq!(rig.branch(), "fix/42-crash-on-start");
        let deco = must(rig.call("hosting.decorations.refresh", json!({})).await);
        assert_matches(
            &deco["issueLinks"]["fix/42-crash-on-start"],
            &json!({ "number": 42, "key": "#42" }),
        );
        rig.undo(1).await;
        assert_eq!(rig.stack.state(), before);
        // Same name again after the undo works; creating it twice does not.
        must(
            rig.call("hosting.issue.createBranch", json!({ "number": 42 }))
                .await,
        );
        let again = rig
            .call("hosting.issue.createBranch", json!({ "number": 42 }))
            .await;
        assert_eq!(code(&again), ErrorCode::PreconditionFailed);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn decorations_and_ci_status_reflect_the_hosting_service() {
    each_transport(|rig| async move {
        rig.connect().await;
        let ci = must(
            rig.call("hosting.ci.status", json!({ "ref": rig.shas.feature }))
                .await,
        );
        assert_matches(
            &ci["status"],
            &json!({ "state": "success", "checks": [{ "name": "build" }] }),
        );
        let deco = must(rig.call("hosting.decorations.refresh", json!({})).await);
        // Only pull requests whose head lives in the base repository decorate local branches.
        let branches: Vec<&str> = deco["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["branch"].as_str().unwrap())
            .collect();
        assert_eq!(branches, ["feature"]);
        assert_matches(
            &deco["ci"][rig.shas.feature.as_str()],
            &json!({ "state": "success" }),
        );
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn issues_round_trip_create_update_list_and_the_tracker_setting() {
    each_transport(|rig| async move {
        rig.connect().await;
        let created = must(
            rig.call(
                "hosting.issue.create",
                json!({ "title": "Ünïcode 🚀", "body": "a\r\nb" }),
            )
            .await,
        )["issue"]
            .clone();
        assert_matches(
            &created,
            &json!({ "title": "Ünïcode 🚀", "body": "a\r\nb", "author": { "login": "ann" } }),
        );
        must(
            rig.call(
                "hosting.issue.update",
                json!({ "number": created["number"], "state": "closed" }),
            )
            .await,
        );
        let open = must(rig.call("hosting.issue.list", json!({})).await);
        assert_eq!(numbers(&open), [42]);
        let all = must(
            rig.call("hosting.issue.list", json!({ "state": "all" }))
                .await,
        );
        assert_eq!(all["items"].as_array().unwrap().len(), 2);
        must(
            rig.call(
                "hosting.tracker.set",
                json!({ "config": { "kind": "none" } }),
            )
            .await,
        );
        let r = rig.call("hosting.issue.list", json!({})).await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        must(rig.call("hosting.tracker.clear", json!({})).await);
        must(rig.call("hosting.issue.list", json!({})).await);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn merges_a_pull_request_through_the_api_server_side_only_the_repository_is_untouched() {
    each_transport(|rig| async move {
        rig.connect().await;
        let before = rig.stack.state();
        let r = must(
            rig.call(
                "hosting.pull.merge",
                json!({ "number": 1, "method": "squash", "expectedHeadSha": rig.shas.feature }),
            )
            .await,
        );
        assert_eq!(r["merged"], json!(true));
        assert_eq!(rig.stack.state(), before);
        let again = rig
            .call(
                "hosting.pull.merge",
                json!({ "number": 1, "method": "squash" }),
            )
            .await;
        assert_eq!(code(&again), ErrorCode::PreconditionFailed);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn oauth_pkce_flow_events_cross_the_transport_and_no_secret_does() {
    each_transport(|rig| async move {
        rig.http.route(
            post(&oauth_endpoints().token_url),
            json_response(
                200,
                &json!({
                    "access_token": ANN_TOKEN,
                    "refresh_token": "fake-refresh-0007",
                    "scope": "repo",
                }),
            ),
        );
        let started = must(
            rig.call_app(
                "hosting.oauth.start",
                json!({ "providerId": "fake", "owners": ["acme"] }),
            )
            .await,
        );
        let url = started["flow"]["authorizeUrl"].as_str().unwrap().to_owned();
        let state = query_param(&url, "state").unwrap_or_default();
        drop(
            rig.loopback
                .last()
                .deliver(&[("state", state.as_str()), ("code", "fake-code-0042")])
                .await,
        );
        eventually(|| rig.saw("oauth.completed")).await;
        let names: Vec<String> = rig.events().into_iter().map(|(n, _)| n).collect();
        let at = |n: &str| names.iter().position(|x| x == n).unwrap();
        assert!(at("oauth.started") < at("oauth.completed"));
        let accounts = must(rig.call_app("hosting.account.list", json!({})).await);
        assert_matches(
            &accounts["accounts"][0],
            &json!({ "login": "ann", "auth": "oauth", "owners": ["acme"] }),
        );
        let wire = format!("{:?} {started} {accounts}", rig.events());
        for secret in [ANN_TOKEN, "fake-refresh-0007", "fake-code-0042"] {
            assert!(!wire.contains(secret), "{secret}");
        }
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn cancelling_a_long_provider_call_answers_cancelled_and_the_group_stays_usable() {
    each_transport(|rig| async move {
        rig.connect().await;
        let gate = rig.world.close_gate();
        let opts = ApiCallOptions {
            request_id: Some("slow-1".into()),
            ..ApiCallOptions::default()
        };
        let pending = call_with(
            &rig.client,
            "hosting.pull.list",
            json!({ "repoId": rig.repo_id }),
            &opts,
        );
        let (reply, ()) = futures_lite::future::zip(pending, async {
            eventually(|| rig.world.calls_of("pullRequests.list").len() == 1).await;
            rig.client.cancel("slow-1");
        })
        .await;
        assert_eq!(code(&reply), ErrorCode::Cancelled);
        drop(gate);
        rig.world.open_gate();
        must(rig.call("hosting.pull.list", json!({})).await);
        rig
    });
}

#[test]
#[ignore = "real-git"]
fn errors_keep_their_codes_and_details_across_the_transport() {
    each_transport(|rig| async move {
        rig.connect().await;
        let r = rig.call("hosting.pull.get", json!({ "number": 404 })).await;
        assert_eq!(code(&r), ErrorCode::NotFound);
        let r = rig.call("hosting.pull.get", json!({ "number": 0 })).await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        rig.world.rate_limit(12_000, 1);
        let r = rig.call("hosting.pull.list", json!({})).await;
        assert_eq!(code(&r), ErrorCode::Io);
        let e = r.unwrap_err();
        assert!(e.retryable);
        assert_eq!(e.details["reason"], json!("rateLimited"));
        assert_eq!(e.details["retryAfterMs"], json!(12_000));
        // The rate limit opened the circuit: the next call fails fast without reaching the
        // service.
        let calls = rig.world.calls().len();
        let r = rig.call("hosting.pull.list", json!({})).await;
        assert_eq!(code(&r), ErrorCode::Io);
        assert_eq!(rig.world.calls().len(), calls);
        eventually(|| rig.saw("circuit.opened")).await;
        rig
    });
}
