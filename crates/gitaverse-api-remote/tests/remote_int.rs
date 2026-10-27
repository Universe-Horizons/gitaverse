//! Port of `src/remote.int.test.ts`: end to end through the API, over both transports, against
//! real git and local bare remotes: clone, fetch, pull, push (upstream flow, rejection and
//! lease), tags and remote deletion, remote management and undo, commit-and-push, LFS, proxy,
//! auto-fetch, cancellation, progress events and the redaction guarantees.
//!
//! Each TS `describe.each` case is one Rust test that runs over both transport kinds.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, fixture repositories on disk"
)]

mod support;

use std::path::Path;
use std::time::Duration;

use gitaverse_api::{ApiCallOptions, ErrorDto, Method, NoParams};
use gitaverse_api_remote::methods as m;
use gitaverse_api_remote::{CommitAndPushStatus, NetworkProgressPayload, StepOutcomeDto};
use gitaverse_git_fixtures::{CommitOptions, IsolatedGitEnv, RemoteOptions, RepoFixture};
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{CloneKind, PushRefStatus, RefChangeKind};
use gitaverse_testing::{EventuallyOptions, eventually};
use serde_json::{Value, json};
use support::rig::{
    RemoteRig, RemoteRigOptions, TRANSPORT_KINDS, TransportKind, boot_remote, file_url,
};
use support::{Rt, code, must, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

/// The parameters of `M` from their JSON form.
fn p<M: Method>(v: Value) -> M::Params {
    serde_json::from_value(v).unwrap_or_else(|e| panic!("{}: bad test parameters: {e}", M::NAME))
}

async fn call<M: Method>(r: &RemoteRig, params: Value) -> Result<M::Result, ErrorDto> {
    r.client.call::<M>(p::<M>(params), &o()).await
}

async fn call_with<M: Method>(
    r: &RemoteRig,
    params: Value,
    opts: &ApiCallOptions,
) -> Result<M::Result, ErrorDto> {
    r.client.call::<M>(p::<M>(params), opts).await
}

async fn open(rt: &Rt, env: &IsolatedGitEnv, kind: TransportKind) -> RemoteRig {
    boot_remote(
        rt,
        RepoFixture::in_env(env)
            .commit(
                "a",
                CommitOptions::with_files([("a.txt", "a\n"), ("shared.txt", "one\n")]),
            )
            .remote("origin", RemoteOptions::default()),
        kind,
        RemoteRigOptions::default(),
    )
    .await
}

/// Runs `test` on a fresh stack for every transport kind.
fn flows(test: impl AsyncFn(&Rt, &RemoteRig, TransportKind)) {
    let test = &test;
    for kind in TRANSPORT_KINDS {
        run(|rt| async move {
            let env = IsolatedGitEnv::new();
            let r = open(&rt, &env, kind).await;
            test(&rt, &r, kind).await;
            r.dispose().await;
        });
    }
}

/// Commits `files` in `dir` and pushes `HEAD` to `branch` of origin; returns the new commit.
fn commit_and_push_in(r: &RemoteRig, dir: &Path, files: &[(&str, &str)], branch: &str) -> String {
    for (path, content) in files {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, content).unwrap();
        r.git(&["add", "--", path], Some(dir));
    }
    r.git(&["commit", "-q", "-m", "other"], Some(dir));
    r.git(
        &["push", "-q", "origin", &format!("HEAD:{branch}")],
        Some(dir),
    );
    r.git(&["rev-parse", "HEAD"], Some(dir))
}

fn write(r: &RemoteRig, rel: &str, text: &str) {
    std::fs::write(r.stack.repo.path().join(rel), text).unwrap();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn suffix(kind: TransportKind) -> &'static str {
    match kind {
        TransportKind::InProcess => "in-process",
        TransportKind::Channel => "channel",
    }
}

async fn clone_to(r: &RemoteRig, dest: &Path) {
    must(
        call::<m::CloneRun>(
            r,
            json!({ "url": file_url(&r.bare()), "dest": dest.to_string_lossy() }),
        )
        .await,
    );
}

async fn remote_names(r: &RemoteRig) -> Vec<String> {
    must(call::<m::RemoteList>(r, json!({ "repoId": r.repo_id })).await)
        .remotes
        .into_iter()
        .map(|x| x.name)
        .collect()
}

#[test]
#[ignore = "real-git"]
fn clone_fetch_pull_push_against_a_local_bare_remote() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("other-{}", suffix(kind)));
        // clone through the API (the "other developer")
        let cloned = must(
            call_with::<m::CloneRun>(
                r,
                json!({ "url": file_url(&r.bare()), "dest": dest.to_string_lossy() }),
                &ApiCallOptions {
                    correlation_id: Some("clone-op".into()),
                    ..o()
                },
            )
            .await,
        );
        assert_eq!(cloned.kinds, [CloneKind::Full]);
        assert!(dest.join(".git").exists());
        assert_eq!(read(&dest.join("a.txt")), "a\n");

        // the other developer pushes; we fetch
        let before = r.rev("refs/remotes/origin/main", None);
        let theirs = commit_and_push_in(r, &dest, &[("b.txt", "b\n")], "main");
        let fetched = must(call::<m::FetchRun>(r, json!({ "repoId": r.repo_id })).await);
        assert_eq!(fetched.value.updates.len(), 1);
        let u = &fetched.value.updates[0];
        assert_eq!(u.ref_name, "refs/remotes/origin/main");
        assert_eq!(u.kind, RefChangeKind::Updated);
        assert_eq!(u.from.as_deref(), Some(before.as_str()));
        assert_eq!(u.to.as_deref(), Some(theirs.as_str()));
        assert!(fetched.journal_entry_id.is_some());
        assert!(fetched.warnings.is_empty());

        // pull fast-forwards
        let pulled = must(call::<m::PullRun>(r, json!({ "repoId": r.repo_id })).await);
        assert_eq!(
            serde_json::to_value(&pulled.value).unwrap()["status"],
            json!("fastForward")
        );
        assert_eq!(
            serde_json::to_value(&pulled.value).unwrap()["strategy"],
            json!("merge")
        );
        assert_eq!(pulled.value.after, theirs);
        assert_eq!(r.rev("HEAD", None), theirs);
        assert_eq!(read(&r.stack.repo.path().join("b.txt")), "b\n");

        // we commit and push
        write(r, "mine.txt", "mine\n");
        r.git(&["add", "mine.txt"], None);
        r.git(&["commit", "-q", "-m", "mine"], None);
        let head = r.rev("HEAD", None);
        let pushed = must(call::<m::PushRun>(r, json!({ "repoId": r.repo_id })).await);
        assert_eq!(pushed.value.updates[0].dst, "refs/heads/main");
        assert_eq!(pushed.value.updates[0].status, PushRefStatus::FastForward);
        assert_eq!(r.git(&["rev-parse", "main"], Some(&r.bare())), head);
    });
}

#[test]
#[ignore = "real-git"]
fn fetch_is_undoable_through_the_pipeline_and_journaled_once() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("u-{}", suffix(kind)));
        clone_to(r, &dest).await;
        let before = r.rev("refs/remotes/origin/main", None);
        let theirs = commit_and_push_in(r, &dest, &[("u.txt", "u\n")], "main");
        let f = must(call::<m::FetchRun>(r, json!({ "repoId": r.repo_id })).await);
        assert_eq!(r.rev("refs/remotes/origin/main", None), theirs);
        r.stack.undo().await.expect("undo");
        assert_eq!(r.rev("refs/remotes/origin/main", None), before);
        assert!(f.journal_entry_id.is_some());
        // `record: false` leaves no journal entry.
        let again =
            must(call::<m::FetchRun>(r, json!({ "repoId": r.repo_id, "record": false })).await);
        assert!(again.journal_entry_id.is_none());
        assert_eq!(again.value.updates.len(), 1);
    });
}

#[test]
#[ignore = "real-git"]
fn fetch_with_nothing_new_answers_an_empty_outcome_and_journals_nothing() {
    flows(async |_, r, _| {
        let f = must(
            call::<m::FetchRun>(r, json!({ "repoId": r.repo_id, "remotes": ["origin"] })).await,
        );
        assert_eq!(
            serde_json::to_value(&f.value).unwrap(),
            json!({ "remotes": ["origin"], "updates": [] })
        );
        assert!(f.journal_entry_id.is_none());
    });
}

#[test]
#[ignore = "real-git"]
fn fetch_of_an_unknown_remote_is_not_found_invalid_argument_and_changes_nothing() {
    flows(async |_, r, _| {
        let res = call::<m::FetchRun>(r, json!({ "repoId": r.repo_id, "remotes": ["nope"] })).await;
        let c = code(res);
        assert!(["NotFound", "InvalidArgument"].contains(&c.as_str()), "{c}");
    });
}

#[test]
#[ignore = "real-git"]
fn clone_emits_network_progress_events_to_the_connection() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("p-{}", suffix(kind)));
        must(
            call_with::<m::CloneRun>(
                r,
                json!({ "url": file_url(&r.bare()), "dest": dest.to_string_lossy() }),
                &ApiCallOptions {
                    correlation_id: Some("clone-progress".into()),
                    ..o()
                },
            )
            .await,
        );
        eventually(
            || r.events().iter().any(|(n, _)| n == "network.progress"),
            EventuallyOptions {
                timeout: Duration::from_secs(3),
                ..EventuallyOptions::default()
            },
        )
        .await;
        for (name, payload) in r.events() {
            if name == "network.progress" {
                let p: NetworkProgressPayload = serde_json::from_value(payload).unwrap();
                let (op_id, operation) = match &p {
                    NetworkProgressPayload::Progress(x) => (&x.op_id, &x.operation),
                    NetworkProgressPayload::Message(x) => (&x.op_id, &x.operation),
                };
                assert_eq!(op_id, "clone-progress");
                assert_eq!(operation, "clone");
            }
        }
    });
}

#[test]
#[ignore = "real-git"]
fn upstream_prompt_flow_no_upstream_details_preview_push_with_set_upstream() {
    flows(async |_, r, _| {
        r.git(&["checkout", "-q", "-b", "feature/x"], None);
        let first = call::<m::PushRun>(r, json!({ "repoId": r.repo_id })).await;
        let e = first.unwrap_err();
        assert_eq!(e.code.as_str(), "PreconditionFailed");
        assert_eq!(e.details["reason"], json!("noUpstream"));
        assert_eq!(e.details["suggestedRemote"], json!("origin"));
        assert_eq!(e.details["suggestedBranch"], json!("feature/x"));
        let target = json!({ "remote": "origin", "branch": "feature/x" });
        let plan = must(
            call::<m::PushPreview>(r, json!({ "repoId": r.repo_id, "setUpstream": target })).await,
        );
        assert_eq!(plan.remote, "origin");
        assert_eq!(plan.remote_branch, "refs/heads/feature/x");
        assert!(plan.set_upstream);
        assert_eq!(r.rev("refs/heads/feature/x", Some(&r.bare())), "");
        let pushed = must(
            call::<m::PushRun>(r, json!({ "repoId": r.repo_id, "setUpstream": target })).await,
        );
        assert!(pushed.value.upstream_set);
        assert_eq!(pushed.value.remote_branch, "refs/heads/feature/x");
        assert_eq!(
            r.git(&["config", "branch.feature/x.remote"], None),
            "origin"
        );
        assert_eq!(
            r.rev("refs/heads/feature/x", Some(&r.bare())),
            r.rev("HEAD", None)
        );
    });
}

#[test]
#[ignore = "real-git"]
fn non_fast_forward_rejection_suggests_a_lease_the_lease_push_then_succeeds() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("n-{}", suffix(kind)));
        clone_to(r, &dest).await;
        let theirs = commit_and_push_in(r, &dest, &[("t.txt", "t\n")], "main");
        write(r, "m.txt", "m\n");
        r.git(&["add", "m.txt"], None);
        r.git(&["commit", "-q", "-m", "diverge"], None);
        let rejected = call::<m::PushRun>(r, json!({ "repoId": r.repo_id })).await;
        let e = rejected.unwrap_err();
        assert_eq!(e.code.as_str(), "NonFastForward");
        assert_eq!(e.details["suggestion"], json!("forceWithLease"));
        // A stale lease (we have not fetched) is refused: the remote moved under us.
        let stale = call::<m::PushRun>(
            r,
            json!({
                "repoId": r.repo_id,
                "force": "lease",
                "expect": r.rev("refs/remotes/origin/main", None),
            }),
        )
        .await;
        assert_eq!(code(stale), "StaleInfo");
        must(call::<m::FetchRun>(r, json!({ "repoId": r.repo_id })).await);
        let forced = must(
            call::<m::PushRun>(
                r,
                json!({ "repoId": r.repo_id, "force": "lease", "expect": theirs }),
            )
            .await,
        );
        assert!(forced.value.forced);
        assert_eq!(
            r.git(&["rev-parse", "main"], Some(&r.bare())),
            r.rev("HEAD", None)
        );
    });
}

#[test]
#[ignore = "real-git"]
fn pull_of_diverged_histories_without_a_merge_port_is_unsupported_ff_only_is_non_fast_forward() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("d-{}", suffix(kind)));
        clone_to(r, &dest).await;
        commit_and_push_in(r, &dest, &[("x.txt", "x\n")], "main");
        write(r, "y.txt", "y\n");
        r.git(&["add", "y.txt"], None);
        r.git(&["commit", "-q", "-m", "y"], None);
        assert_eq!(
            code(call::<m::PullRun>(r, json!({ "repoId": r.repo_id, "mode": "ff-only" })).await),
            "NonFastForward"
        );
        assert_eq!(
            code(call::<m::PullRun>(r, json!({ "repoId": r.repo_id, "mode": "merge" })).await),
            "Unsupported"
        );
    });
}

#[test]
#[ignore = "real-git"]
fn pull_on_a_branch_without_upstream_is_precondition_failed() {
    flows(async |_, r, _| {
        r.git(&["checkout", "-q", "-b", "loose"], None);
        let e = call::<m::PullRun>(r, json!({ "repoId": r.repo_id }))
            .await
            .unwrap_err();
        assert_eq!(e.code.as_str(), "PreconditionFailed");
        assert_eq!(e.details["reason"], json!("noUpstream"));
    });
}

#[test]
#[ignore = "real-git"]
fn pushes_and_deletes_tags_and_branches_on_the_remote() {
    flows(async |_, r, _| {
        let bare = r.bare();
        r.git(&["tag", "v1"], None);
        r.git(&["tag", "-a", "v2", "-m", "two"], None);
        let all = must(call::<m::PushTags>(r, json!({ "repoId": r.repo_id, "tags": "all" })).await);
        let mut dsts: Vec<String> = all.value.updates.iter().map(|u| u.dst.clone()).collect();
        dsts.sort();
        assert_eq!(dsts, ["refs/tags/v1", "refs/tags/v2"]);
        assert_ne!(r.rev("refs/tags/v1", Some(&bare)), "");
        r.git(&["push", "-q", "origin", "main:refs/heads/old"], None);
        let del = must(
            call::<m::PushDeleteRefs>(
                r,
                json!({ "repoId": r.repo_id, "remote": "origin", "branches": ["old"], "tags": ["v1"] }),
            )
            .await,
        );
        let mut deleted: Vec<(String, PushRefStatus)> = del
            .value
            .updates
            .iter()
            .map(|u| (u.dst.clone(), u.status))
            .collect();
        deleted.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            deleted,
            [
                ("refs/heads/old".to_owned(), PushRefStatus::Deleted),
                ("refs/tags/v1".to_owned(), PushRefStatus::Deleted),
            ]
        );
        assert_eq!(r.rev("refs/heads/old", Some(&bare)), "");
        assert_eq!(r.rev("refs/tags/v1", Some(&bare)), "");
        assert_ne!(r.rev("refs/tags/v2", Some(&bare)), "");
        // Single tag by short name.
        r.git(&["tag", "v3"], None);
        let one = must(
            call::<m::PushTags>(
                r,
                json!({ "repoId": r.repo_id, "remote": "origin", "tags": ["v3"] }),
            )
            .await,
        );
        let dsts: Vec<&str> = one.value.updates.iter().map(|u| u.dst.as_str()).collect();
        assert_eq!(dsts, ["refs/tags/v3"]);
    });
}

#[test]
#[ignore = "real-git"]
fn remote_management_add_rename_set_url_remove_each_undoable() {
    flows(async |_, r, kind| {
        let other = r.root().join(format!("second-{}.git", suffix(kind)));
        r.git(&["init", "-q", "--bare", &other.to_string_lossy()], None);
        let url = file_url(&other);
        let added = must(
            call::<m::RemoteAdd>(
                r,
                json!({ "repoId": r.repo_id, "name": "second", "url": url }),
            )
            .await,
        );
        assert_eq!(added.value.name, "second");
        assert_eq!(added.value.fetch_url.as_deref(), Some(url.as_str()));
        assert!(added.journal_entry_id.is_some());
        assert_eq!(remote_names(r).await, ["origin", "second"]);

        let renamed = must(
            call::<m::RemoteRename>(
                r,
                json!({ "repoId": r.repo_id, "from": "second", "to": "backup" }),
            )
            .await,
        );
        assert_eq!(renamed.value.name, "backup");
        let set = must(
            call::<m::RemoteSetUrl>(
                r,
                json!({ "repoId": r.repo_id, "name": "backup", "url": format!("{url}/") }),
            )
            .await,
        );
        assert_eq!(set.value.previous, Some(Some(url.clone())));
        let removed = must(
            call::<m::RemoteRemove>(r, json!({ "repoId": r.repo_id, "name": "backup" })).await,
        );
        assert_eq!(removed.value.url, Some(format!("{url}/")));
        assert_eq!(remote_names(r).await, ["origin"]);

        r.stack.undo().await.expect("undo remove");
        assert_eq!(remote_names(r).await, ["origin", "backup"]);
        r.stack.undo().await.expect("undo set-url");
        r.stack.undo().await.expect("undo rename");
        r.stack.undo().await.expect("undo add");
        assert_eq!(remote_names(r).await, ["origin"]);
    });
}

#[test]
#[ignore = "real-git"]
fn remote_management_errors_duplicate_name_unknown_remote_bad_name_url_with_credentials() {
    flows(async |_, r, _| {
        assert_eq!(
            code(
                call::<m::RemoteAdd>(
                    r,
                    json!({ "repoId": r.repo_id, "name": "origin", "url": "file:///x" }),
                )
                .await
            ),
            "PreconditionFailed"
        );
        assert_eq!(
            code(call::<m::RemoteRemove>(r, json!({ "repoId": r.repo_id, "name": "ghost" })).await),
            "NotFound"
        );
        assert_eq!(
            code(
                call::<m::RemoteAdd>(
                    r,
                    json!({ "repoId": r.repo_id, "name": "bad name", "url": "file:///x" }),
                )
                .await
            ),
            "InvalidArgument"
        );
        assert_eq!(
            code(
                call::<m::RemoteAdd>(
                    r,
                    json!({ "repoId": r.repo_id, "name": "cred", "url": "https://me:pw@h.test/r.git" }),
                )
                .await
            ),
            "InvalidArgument"
        );
        assert_eq!(remote_names(r).await.len(), 1);
    });
}

#[test]
#[ignore = "real-git"]
fn remote_refs_lists_the_refs_of_a_remote_by_name_and_of_a_bare_repository_by_path() {
    flows(async |_, r, _| {
        r.git(&["tag", "-a", "v9", "-m", "nine"], None);
        r.git(&["push", "-q", "origin", "main", "v9"], None);
        let by_name = must(
            call::<m::RemoteRefs>(r, json!({ "repoId": r.repo_id, "remote": "origin" })).await,
        );
        let names: Vec<&str> = by_name.refs.iter().map(|x| x.name.as_str()).collect();
        assert!(names.contains(&"refs/heads/main"), "{names:?}");
        assert!(names.contains(&"refs/tags/v9"), "{names:?}");
        assert_eq!(by_name.head.as_deref(), Some("refs/heads/main"));
        let tag = by_name
            .refs
            .iter()
            .find(|x| x.name == "refs/tags/v9")
            .unwrap();
        assert_eq!(tag.peeled.as_deref(), Some(r.rev("HEAD", None).as_str()));
        let by_path = must(
            call::<m::RemoteRefs>(
                r,
                json!({ "remote": r.bare().to_string_lossy(), "heads": true }),
            )
            .await,
        );
        assert!(
            by_path
                .refs
                .iter()
                .all(|x| x.name.starts_with("refs/heads/"))
        );
        assert_eq!(
            code(call::<m::RemoteRefs>(r, json!({ "remote": "origin" })).await),
            "InvalidArgument"
        );
    });
}

#[test]
#[ignore = "real-git"]
fn commit_and_push_completed_then_partial_when_the_push_fails_the_commit_stays_undoable() {
    flows(async |_, r, _| {
        write(r, "c.txt", "c\n");
        r.git(&["add", "c.txt"], None);
        let done = must(
            call::<m::PushCommitAndPush>(
                r,
                json!({ "repoId": r.repo_id, "commit": { "message": "first" } }),
            )
            .await,
        );
        assert_eq!(done.status, CommitAndPushStatus::Completed);
        assert_eq!(
            r.git(&["rev-parse", "main"], Some(&r.bare())),
            r.rev("HEAD", None)
        );

        let missing = r.root().join("missing.git");
        r.git(
            &["remote", "set-url", "origin", &missing.to_string_lossy()],
            None,
        );
        write(r, "d.txt", "d\n");
        r.git(&["add", "d.txt"], None);
        let before = r.rev("HEAD", None);
        let partial = must(
            call::<m::PushCommitAndPush>(
                r,
                json!({ "repoId": r.repo_id, "commit": { "message": "second" } }),
            )
            .await,
        );
        assert_eq!(partial.status, CommitAndPushStatus::Partial);
        assert!(matches!(partial.steps[0], StepOutcomeDto::Ok { .. }));
        assert!(matches!(partial.steps[1], StepOutcomeDto::Failed { .. }));
        assert_eq!(partial.steps.len(), 2);
        assert_ne!(r.rev("HEAD", None), before);
        r.stack.undo().await.expect("undo the commit");
        assert_eq!(r.rev("HEAD", None), before);
    });
}

#[test]
#[ignore = "real-git"]
fn commit_and_push_with_nothing_staged_fails_on_the_commit_and_pushes_nothing() {
    flows(async |_, r, _| {
        let head_before = r.git(&["rev-parse", "main"], Some(&r.bare()));
        let res = call::<m::PushCommitAndPush>(
            r,
            json!({ "repoId": r.repo_id, "commit": { "message": "empty" } }),
        )
        .await;
        assert!(res.is_err());
        assert_eq!(r.git(&["rev-parse", "main"], Some(&r.bare())), head_before);
    });
}

#[test]
#[ignore = "real-git"]
fn lfs_status_track_and_untrack_patterns_in_gitattributes() {
    flows(async |_, r, _| {
        let s0 = must(call::<m::LfsStatus>(r, json!({ "repoId": r.repo_id })).await);
        assert!(!s0.tracked);
        let t = must(
            call::<m::LfsTrack>(
                r,
                json!({ "repoId": r.repo_id, "patterns": ["*.psd", "assets/**/*.bin"] }),
            )
            .await,
        );
        assert_eq!(t.added, ["*.psd", "assets/**/*.bin"]);
        let attributes = r.stack.repo.path().join(".gitattributes");
        assert!(read(&attributes).contains("*.psd filter=lfs diff=lfs merge=lfs -text"));
        let again = must(
            call::<m::LfsTrack>(r, json!({ "repoId": r.repo_id, "patterns": ["*.psd"] })).await,
        );
        assert!(again.added.is_empty());
        assert_eq!(
            must(call::<m::LfsStatus>(r, json!({ "repoId": r.repo_id })).await).patterns,
            ["*.psd", "assets/**/*.bin"]
        );
        let u = must(
            call::<m::LfsUntrack>(r, json!({ "repoId": r.repo_id, "patterns": ["*.psd"] })).await,
        );
        assert_eq!(u.removed, ["*.psd"]);
        assert!(!read(&attributes).contains("*.psd"));
    });
}

#[test]
#[ignore = "real-git"]
fn proxy_per_command_settings_validate_git_config_round_trips_credentials_in_the_url_are_refused() {
    flows(async |_, r, _| {
        must(
            call::<m::ProxySet>(
                r,
                json!({ "settings": { "url": "http://127.0.0.1:3128", "noProxy": "localhost,127.0.0.1" } }),
            )
            .await,
        );
        let got = must(r.client.call::<m::ProxyGet>(NoParams {}, &o()).await);
        assert_eq!(
            serde_json::to_value(&got.settings).unwrap(),
            json!({ "url": "http://127.0.0.1:3128", "noProxy": "localhost,127.0.0.1" })
        );
        assert_eq!(
            code(
                call::<m::ProxySet>(
                    r,
                    json!({ "settings": { "url": "http://u:p@127.0.0.1:3128" } }),
                )
                .await
            ),
            "InvalidArgument"
        );
        assert_eq!(
            code(call::<m::ProxySet>(r, json!({ "settings": { "url": "ftp-ish" } })).await),
            "InvalidArgument"
        );
        // A rejected change leaves the previous settings.
        let got = must(r.client.call::<m::ProxyGet>(NoParams {}, &o()).await);
        assert_eq!(
            got.settings.and_then(|s| s.url).as_deref(),
            Some("http://127.0.0.1:3128")
        );
        must(call::<m::ProxySet>(r, json!({ "settings": null })).await);
        let got = must(r.client.call::<m::ProxyGet>(NoParams {}, &o()).await);
        assert!(got.settings.is_none());

        must(
            call::<m::ProxyWriteConfig>(
                r,
                json!({ "repoId": r.repo_id, "proxy": "http://127.0.0.1:8080", "scope": "local" }),
            )
            .await,
        );
        assert_eq!(
            r.git(&["config", "--local", "http.proxy"], None),
            "http://127.0.0.1:8080"
        );
        let read_back = must(call::<m::ProxyReadConfig>(r, json!({ "repoId": r.repo_id })).await);
        assert_eq!(read_back.proxy.as_deref(), Some("http://127.0.0.1:8080"));
        must(
            call::<m::ProxyWriteConfig>(
                r,
                json!({ "repoId": r.repo_id, "proxy": null, "scope": "local" }),
            )
            .await,
        );
        let read_back = must(call::<m::ProxyReadConfig>(r, json!({ "repoId": r.repo_id })).await);
        assert!(read_back.proxy.is_none());
    });
}

#[test]
#[ignore = "real-git"]
fn auto_fetch_configure_immediate_emits_started_finished_events_interval_0_stops_it() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("af-{}", suffix(kind)));
        clone_to(r, &dest).await;
        let theirs = commit_and_push_in(r, &dest, &[("af.txt", "af\n")], "main");
        must(
            call::<m::AutoFetchConfigure>(
                r,
                json!({ "repoId": r.repo_id, "intervalMin": 30, "immediate": true }),
            )
            .await,
        );
        eventually(
            || r.events().iter().any(|(n, _)| n == "autoFetch.finished"),
            EventuallyOptions {
                timeout: Duration::from_secs(15),
                ..EventuallyOptions::default()
            },
        )
        .await;
        let names: Vec<String> = r.events().into_iter().map(|(n, _)| n).collect();
        assert!(names.contains(&"autoFetch.started".to_owned()), "{names:?}");
        let finished = r
            .events()
            .into_iter()
            .find(|(n, _)| n == "autoFetch.finished")
            .unwrap()
            .1;
        assert_eq!(finished["repoId"], json!(r.repo_id));
        assert_eq!(finished["updates"], json!(1));
        assert_eq!(r.rev("refs/remotes/origin/main", None), theirs);
        let status = must(call::<m::AutoFetchStatus>(r, json!({ "repoId": r.repo_id })).await);
        assert!(status.configured);
        assert_eq!(status.interval_min, Some(30.0));
        // Auto-fetch is not journaled.
        let journal = r
            .stack
            .journal
            .load(&r.stack.session, &CallOptions::default())
            .await
            .unwrap();
        assert!(journal.is_empty());
        must(
            call::<m::AutoFetchConfigure>(r, json!({ "repoId": r.repo_id, "intervalMin": 0 }))
                .await,
        );
        let status = must(call::<m::AutoFetchStatus>(r, json!({ "repoId": r.repo_id })).await);
        assert!(!status.configured);
    });
}

#[test]
#[ignore = "real-git"]
fn cancelling_a_running_fetch_kills_git_the_repository_stays_valid_and_the_next_fetch_works() {
    flows(async |rt, r, kind| {
        let dest = r.root().join(format!("c-{}", suffix(kind)));
        clone_to(r, &dest).await;
        let theirs = commit_and_push_in(r, &dest, &[("c.txt", "c\n")], "main");
        r.git(
            &[
                "config",
                "remote.origin.uploadpack",
                "sleep 2; git upload-pack",
            ],
            None,
        );
        let pending = r.client.call::<m::FetchRun>(
            p::<m::FetchRun>(json!({ "repoId": r.repo_id })),
            &ApiCallOptions {
                request_id: Some("fetch-cancel".into()),
                ..o()
            },
        );
        let client = r.client.clone();
        rt.task(async move {
            smol::Timer::after(Duration::from_millis(250)).await;
            client.cancel("fetch-cancel");
        })
        .detach();
        assert_eq!(code(pending.await), "Cancelled");
        r.git(&["config", "--unset", "remote.origin.uploadpack"], None);
        r.git(&["fsck", "--no-progress"], None);
        must(call::<m::FetchRun>(r, json!({ "repoId": r.repo_id })).await);
        assert_eq!(r.rev("refs/remotes/origin/main", None), theirs);
    });
}

#[test]
#[ignore = "real-git"]
fn a_clone_into_a_non_empty_directory_is_refused_and_the_directory_is_untouched() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("busy-{}", suffix(kind)));
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("keep.txt"), "keep\n").unwrap();
        let res = call::<m::CloneRun>(
            r,
            json!({ "url": file_url(&r.bare()), "dest": dest.to_string_lossy() }),
        )
        .await;
        assert!(res.is_err());
        assert_eq!(read(&dest.join("keep.txt")), "keep\n");
    });
}

#[test]
#[ignore = "real-git"]
fn a_clone_of_a_missing_repository_fails_without_leaving_a_directory_behind() {
    flows(async |_, r, kind| {
        let dest = r.root().join(format!("ghost-{}", suffix(kind)));
        let res = call::<m::CloneRun>(
            r,
            json!({ "url": file_url(&r.root().join("nowhere.git")), "dest": dest.to_string_lossy() }),
        )
        .await;
        assert!(res.is_err());
        assert!(!dest.exists());
    });
}

#[test]
#[ignore = "real-git"]
fn clone_variants_shallow_partial_bare_single_branch_sparse() {
    flows(async |_, r, kind| {
        r.git(&["push", "-q", "origin", "main"], None);
        let url = file_url(&r.bare());
        let root = r.root();
        let k = suffix(kind);
        let dest = |name: &str| {
            root.join(format!("{name}-{k}"))
                .to_string_lossy()
                .into_owned()
        };
        let shallow = must(
            call::<m::CloneRun>(r, json!({ "url": url, "dest": dest("sh"), "depth": 1 })).await,
        );
        assert!(shallow.kinds.contains(&CloneKind::Shallow));
        let partial = must(
            call::<m::CloneRun>(
                r,
                json!({ "url": url, "dest": dest("pa"), "filter": "blob:none" }),
            )
            .await,
        );
        assert!(partial.kinds.contains(&CloneKind::Partial));
        let bare_dest = root.join(format!("ba-{k}.git"));
        let bare = must(
            call::<m::CloneRun>(
                r,
                json!({ "url": url, "dest": bare_dest.to_string_lossy(), "bare": true }),
            )
            .await,
        );
        assert!(bare.kinds.contains(&CloneKind::Bare));
        assert_eq!(
            r.git(&["rev-parse", "--is-bare-repository"], Some(&bare_dest)),
            "true"
        );
        must(
            call::<m::CloneRun>(
                r,
                json!({
                    "url": url,
                    "dest": dest("si"),
                    "singleBranch": true,
                    "branch": "main",
                    "origin": "up",
                }),
            )
            .await,
        );
        assert_eq!(r.git(&["remote"], Some(Path::new(&dest("si")))), "up");
        assert_eq!(
            code(
                call::<m::CloneRun>(
                    r,
                    json!({ "url": url, "dest": dest("bs"), "bare": true, "sparsePaths": ["a"] }),
                )
                .await
            ),
            "InvalidArgument"
        );
    });
}
