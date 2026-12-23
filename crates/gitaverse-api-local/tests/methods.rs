//! Port of `src/methods.test.ts`: the method group over the real pipeline with recording fake
//! handlers: argument mapping of every method, session resolution, operation ids,
//! cancellation, event forwarding.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_api::{ApiCallOptions, NoParams, Payload, Spawner, decode_payload};
use gitaverse_api_local::methods::{
    CommandsCancel, CommandsList, CommandsRun, CommitCreate, SigningConfigure, StagingStage,
    TagDelete, WorktreePrune,
};
use gitaverse_api_local::{
    COMMAND_KIND_METHODS, CommandResultDto, CommandSpecParam, CommandsCancelParams,
    CommandsRunParams, CommitCreateParams, LOCAL_METHOD_NAMES, SigningConfigureParams,
    StagingStageParams, TagDeleteParams, dto,
};
use gitaverse_application::{
    LocalPathList, OutputChunk, OutputStream, Progress, RepoWriteOptions, SigningFormat,
    SigningScope,
};
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode, Message, deferred};
use serde_json::{Value, json};
use support::unit_rig::{Executed, UnitOptions, UnitRig, boot_unit, sample_result};
use support::{must, run, wait_for};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn with_correlation(id: &str) -> ApiCallOptions {
    ApiCallOptions {
        correlation_id: Some(id.to_owned()),
        ..ApiCallOptions::default()
    }
}

async fn boot(spawn: &Spawner) -> UnitRig {
    boot_unit(spawn, UnitOptions::default()).await
}

fn oid_a() -> String {
    "a".repeat(40)
}

fn oid_b() -> String {
    "b".repeat(40)
}

/// One row: a method, its parameters without `repoId`, and the command it must run.
struct Row {
    method: &'static str,
    params: Value,
    kind: &'static str,
    expected: Value,
}

fn row(method: &'static str, params: Value, kind: &'static str, expected: Value) -> Row {
    Row {
        method,
        params,
        kind,
        expected,
    }
}

#[allow(clippy::too_many_lines, reason = "the TS table")]
fn rows() -> Vec<Row> {
    let (a, b) = (oid_a(), oid_b());
    vec![
        row(
            "staging.stage",
            json!({ "paths": ["src/x.ts"] }),
            "stage",
            json!({ "paths": ["src/x.ts"] }),
        ),
        row(
            "staging.stage",
            json!({ "paths": ["/repo/src/x.ts"] }),
            "stage",
            json!({ "paths": ["src/x.ts"] }),
        ),
        row(
            "staging.stage",
            json!({ "paths": "all" }),
            "stage",
            json!({ "paths": "all" }),
        ),
        row(
            "staging.unstage",
            json!({ "paths": ["a.txt"] }),
            "unstage",
            json!({ "paths": ["a.txt"] }),
        ),
        row(
            "staging.stageHunks",
            json!({ "selection": { "path": "a.txt", "hunks": [{ "index": 0, "lines": [1, 2] }, { "index": 3 }] }, "context": 5 }),
            "stageHunks",
            json!({ "selection": { "path": "a.txt", "hunks": [{ "index": 0, "lines": [1, 2] }, { "index": 3 }] }, "context": 5 }),
        ),
        row(
            "staging.unstageHunks",
            json!({ "selection": { "path": "a.txt", "hunks": [{ "index": 1 }] } }),
            "unstageHunks",
            json!({ "selection": { "path": "a.txt", "hunks": [{ "index": 1 }] }, "context": 3 }),
        ),
        row(
            "staging.applyPatch",
            json!({ "patch": "diff --git a/a b/a\n" }),
            "applyPatch",
            json!({ "patch": "diff --git a/a b/a\n", "index": true, "worktree": false, "reverse": false }),
        ),
        row(
            "staging.discard",
            json!({ "target": { "kind": "paths", "paths": ["a.txt"] }, "untracked": true }),
            "discard",
            json!({ "target": { "kind": "paths", "paths": ["a.txt"] }, "staged": false, "untracked": true, "ignored": false }),
        ),
        row(
            "staging.discard",
            json!({ "target": { "kind": "hunks", "selection": { "path": "a.txt", "hunks": [{ "index": 0 }] }, "context": 1 }, "staged": true }),
            "discard",
            json!({ "target": { "kind": "hunks", "selection": { "path": "a.txt", "hunks": [{ "index": 0 }] }, "context": 1 }, "staged": true, "untracked": false, "ignored": false }),
        ),
        row(
            "staging.clean",
            json!({}),
            "clean",
            json!({ "directories": true, "ignored": false }),
        ),
        row(
            "staging.clean",
            json!({ "paths": ["src"], "directories": false, "ignored": true }),
            "clean",
            json!({ "paths": ["src"], "directories": false, "ignored": true }),
        ),
        row(
            "staging.revertHunk",
            json!({ "oid": a, "selection": { "path": "a.txt", "hunks": [{ "index": 0 }] }, "toIndex": true }),
            "revertHunkFromCommit",
            json!({ "oid": a, "selection": { "path": "a.txt", "hunks": [{ "index": 0 }] }, "context": 3, "toIndex": true }),
        ),
        row(
            "staging.restore",
            json!({ "oid": a, "paths": ["a.txt"] }),
            "restoreFromCommit",
            json!({ "oid": a, "paths": ["a.txt"], "staged": true }),
        ),
        row(
            "commit.create",
            json!({ "message": "Subject\n\nBody", "coAuthors": [{ "name": "Ada", "email": "ada@example.com" }] }),
            "commit",
            json!({ "message": "Subject\n\nBody", "amend": false, "noVerify": false, "coAuthors": [{ "name": "Ada", "email": "ada@example.com" }], "allowEmpty": false }),
        ),
        row(
            "commit.create",
            json!({ "message": "m", "amend": true, "noVerify": true, "sign": false, "allowEmpty": true }),
            "commit",
            json!({ "message": "m", "amend": true, "noVerify": true, "sign": false, "coAuthors": [], "allowEmpty": true }),
        ),
        row(
            "commit.amendMessage",
            json!({ "message": "new" }),
            "commit.amendMessage",
            json!({ "message": "new", "noVerify": false }),
        ),
        row(
            "branch.create",
            json!({ "name": "feature/x", "startPoint": "HEAD~1", "track": true }),
            "branch.create",
            json!({ "name": "feature/x", "startPoint": "HEAD~1", "force": false, "track": true }),
        ),
        row(
            "branch.delete",
            json!({ "names": ["a", "b"], "force": true }),
            "branch.delete",
            json!({ "names": ["a", "b"], "force": true, "remote": false }),
        ),
        row(
            "branch.rename",
            json!({ "from": "a", "to": "b" }),
            "branch.rename",
            json!({ "from": "a", "to": "b", "force": false }),
        ),
        row(
            "branch.checkout",
            json!({ "target": "main" }),
            "branch.checkout",
            json!({ "target": "main", "policy": "refuse", "detach": false }),
        ),
        row(
            "branch.checkout",
            json!({ "target": "main", "policy": "autostash", "createBranch": "n", "detach": true }),
            "branch.checkout",
            json!({ "target": "main", "policy": "autostash", "createBranch": "n", "detach": true }),
        ),
        row(
            "branch.setUpstream",
            json!({ "branch": "main", "upstream": null }),
            "branch.setUpstream",
            json!({ "branch": "main", "upstream": null }),
        ),
        row(
            "tag.create",
            json!({ "name": "v1", "message": "Release" }),
            "tag.create",
            json!({ "name": "v1", "message": "Release", "force": false }),
        ),
        row(
            "tag.delete",
            json!({ "names": ["v1", "v2"] }),
            "tag.delete",
            json!({ "names": ["v1", "v2"] }),
        ),
        row(
            "tag.rename",
            json!({ "from": "v1", "to": "v2" }),
            "tag.rename",
            json!({ "from": "v1", "to": "v2" }),
        ),
        row(
            "tag.move",
            json!({ "name": "v1", "target": b }),
            "tag.move",
            json!({ "name": "v1", "target": b }),
        ),
        row(
            "stash.push",
            json!({ "message": "wip", "paths": ["/repo/a.txt"], "includeUntracked": true }),
            "stash.push",
            json!({ "message": "wip", "paths": ["a.txt"], "includeUntracked": true, "keepIndex": false, "staged": false }),
        ),
        row(
            "stash.apply",
            json!({ "index": 2 }),
            "stash.apply",
            json!({ "index": 2, "reinstateIndex": false }),
        ),
        row(
            "stash.pop",
            json!({ "index": 0, "reinstateIndex": true }),
            "stash.pop",
            json!({ "index": 0, "reinstateIndex": true }),
        ),
        row(
            "stash.drop",
            json!({ "indices": [0, 2] }),
            "stash.drop",
            json!({ "indices": [0, 2] }),
        ),
        row(
            "stash.applyPaths",
            json!({ "index": 1, "paths": ["a.txt"], "staged": true }),
            "stash.applyPaths",
            json!({ "index": 1, "paths": ["a.txt"], "staged": true }),
        ),
        row(
            "stash.rename",
            json!({ "index": 0, "message": "renamed" }),
            "stash.rename",
            json!({ "index": 0, "message": "renamed" }),
        ),
        row(
            "history.reset",
            json!({ "target": "HEAD~1" }),
            "reset",
            json!({ "target": "HEAD~1", "mode": "mixed" }),
        ),
        row(
            "history.reset",
            json!({ "target": a, "mode": "hard" }),
            "reset",
            json!({ "target": a, "mode": "hard" }),
        ),
        row(
            "history.revert",
            json!({ "oids": [a, b], "mainline": 1 }),
            "revert",
            json!({ "oids": [a, b], "noCommit": false, "mainline": 1 }),
        ),
        row(
            "worktree.add",
            json!({ "path": "/wt/new", "newBranch": "n" }),
            "worktree.add",
            json!({ "path": "/wt/new", "newBranch": "n", "detach": false, "force": false }),
        ),
        row(
            "worktree.add",
            json!({ "path": "/wt/new", "outside": true }),
            "worktree.add",
            json!({ "path": "/wt/new", "detach": false, "force": false, "outside": true }),
        ),
        row(
            "worktree.remove",
            json!({ "path": "/wt/new", "force": true, "agreed": "0f" }),
            "worktree.remove",
            json!({ "path": "/wt/new", "force": true, "deleteBranch": false, "agreed": "0f" }),
        ),
        row(
            "worktree.remove",
            json!({ "path": "/wt/new" }),
            "worktree.remove",
            json!({ "path": "/wt/new", "force": false, "deleteBranch": false }),
        ),
        row(
            "worktree.lock",
            json!({ "path": "/wt/new", "reason": "busy" }),
            "worktree.lock",
            json!({ "path": "/wt/new", "reason": "busy" }),
        ),
        row(
            "worktree.unlock",
            json!({ "path": "/wt/new" }),
            "worktree.unlock",
            json!({ "path": "/wt/new" }),
        ),
        row(
            "worktree.prune",
            json!({ "paths": ["/wt/gone"] }),
            "worktree.prune",
            json!({ "paths": ["/wt/gone"] }),
        ),
        row(
            "submodule.add",
            json!({ "url": "https://example.com/lib.git", "path": "vendor/lib", "branch": "main" }),
            "submodule.add",
            json!({ "url": "https://example.com/lib.git", "path": "vendor/lib", "branch": "main" }),
        ),
        row("submodule.init", json!({}), "submodule.init", json!({})),
        row(
            "submodule.init",
            json!({ "paths": ["vendor/lib"] }),
            "submodule.init",
            json!({ "paths": ["vendor/lib"] }),
        ),
        row(
            "submodule.update",
            json!({ "recursive": true }),
            "submodule.update",
            json!({ "init": true, "recursive": true }),
        ),
        row(
            "submodule.remove",
            json!({ "path": "vendor/lib" }),
            "submodule.remove",
            json!({ "path": "vendor/lib" }),
        ),
        row(
            "ignore.add",
            json!({ "pattern": "*.log" }),
            "ignore.add",
            json!({ "pattern": "*.log", "file": "root" }),
        ),
        row(
            "ignore.add",
            json!({ "pattern": "x", "file": "exclude" }),
            "ignore.add",
            json!({ "pattern": "x", "file": "exclude" }),
        ),
        row(
            "ignore.stopTracking",
            json!({ "paths": ["a.txt"] }),
            "ignore.stopTracking",
            json!({ "paths": ["a.txt"] }),
        ),
        row(
            "hooks.setPath",
            json!({ "path": null }),
            "hooks.setHooksPath",
            json!({ "path": null }),
        ),
        row(
            "hooks.setEnabled",
            json!({ "name": "pre-commit", "enabled": true }),
            "hooks.setEnabled",
            json!({ "name": "pre-commit", "enabled": true }),
        ),
    ]
}

fn with_repo(repo_id: &str, params: &Value) -> Value {
    let mut out = params.as_object().cloned().unwrap_or_default();
    out.insert("repoId".to_owned(), Value::String(repo_id.to_owned()));
    Value::Object(out)
}

// mutation methods run the right command with the services' parameters

#[test]
fn mutation_methods_run_the_right_command_with_the_services_parameters() {
    // TS `it.each` over the 50 rows; one rig per row, as in TS.
    for (i, r) in rows().into_iter().enumerate() {
        run(|spawn| async move {
            let rig = boot(&spawn).await;
            let name = format!("{} #{i}", r.method);
            let answer = rig
                .client
                .call_payload(
                    r.method,
                    Payload::Json(with_repo(&rig.repo_id, &r.params)),
                    &o(),
                )
                .await
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(
                rig.executed(),
                [Executed {
                    kind: r.kind.to_owned(),
                    params: r.expected.clone(),
                }],
                "{name}"
            );
            let result: CommandResultDto = decode_payload(answer).expect("a command result");
            assert_eq!(
                result.value,
                dto::redacted_value(&sample_result(r.kind)),
                "{name}"
            );
            assert!(result.warnings.is_empty(), "{name}");
            assert!(!result.op_id.is_empty(), "{name}");
            rig.dispose().await;
        });
    }
}

#[test]
fn every_command_kind_is_the_target_of_at_least_one_row_or_of_signing_configure() {
    let mut covered: Vec<&str> = rows().iter().map(|r| r.kind).collect();
    covered.push("signing.configure");
    let missing: Vec<&str> = COMMAND_KIND_METHODS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !covered.contains(k))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn signing_configure_runs_the_signing_configure_command() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        must(
            rig.client
                .call::<SigningConfigure>(
                    SigningConfigureParams {
                        repo_id: rig.repo_id.clone(),
                        format: SigningFormat::Ssh,
                        key: "~/.ssh/id_ed25519.pub".to_owned(),
                        program: Some("/usr/bin/ssh-keygen".to_owned()),
                        sign_commits: true,
                        sign_tags: true,
                        scope: SigningScope::Global,
                        allowed_signers_file: None,
                    },
                    &o(),
                )
                .await,
        );
        let kinds: Vec<String> = rig.executed().into_iter().map(|e| e.kind).collect();
        assert_eq!(kinds, ["signing.configure"]);
        rig.dispose().await;
    });
}

// commands.run

fn spec(kind: &str, params: Value) -> CommandSpecParam {
    CommandSpecParam {
        command_type: kind.to_owned(),
        params,
    }
}

#[test]
fn runs_any_kind_with_the_operation_id_equal_to_the_correlation_id() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(
            rig.client
                .call::<CommandsRun>(
                    CommandsRunParams {
                        repo_id: rig.repo_id.clone(),
                        spec: spec("tag.delete", json!({ "names": ["v1"] })),
                    },
                    &with_correlation("corr-1"),
                )
                .await,
        );
        assert_eq!(r.op_id, "corr-1");
        assert_eq!(
            rig.executed(),
            [Executed {
                kind: "tag.delete".to_owned(),
                params: json!({ "names": ["v1"] }),
            }]
        );
        rig.dispose().await;
    });
}

fn fields(e: &gitaverse_api::ErrorDto) -> Vec<String> {
    e.details["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .map(|f| f.as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn answers_invalid_argument_with_field_paths_for_params_that_do_not_match_the_kind() {
    // Adapted (PARITY deviation 1): serde stops at the first structural error, so the bad
    // index and the unknown key are sent in two requests (TS reports both in one).
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for (params, field) in [
            (json!({ "indices": [-1] }), "spec.params.indices[0]"),
            (json!({ "indices": [0], "extra": true }), "spec.params"),
        ] {
            let e = rig
                .client
                .call::<CommandsRun>(
                    CommandsRunParams {
                        repo_id: rig.repo_id.clone(),
                        spec: spec("stash.drop", params),
                    },
                    &o(),
                )
                .await
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidArgument);
            let f = fields(&e);
            assert!(f.contains(&field.to_owned()), "{f:?}");
            assert!(f.iter().any(|x| x.starts_with("spec.params")), "{f:?}");
        }
        assert!(rig.executed().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn refuses_a_repository_that_is_not_open() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = rig
            .client
            .call::<CommandsRun>(
                CommandsRunParams {
                    repo_id: "cli:/elsewhere".to_owned(),
                    spec: spec("worktree.prune", json!({ "paths": ["/wt/gone"] })),
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert!(rig.executed().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn a_handler_failure_comes_back_as_an_error_dto_with_details_and_op_finished_says_error() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.on_execute(|_ctx, _e| {
            Some(Err(AppError::new(
                ErrorCode::HookRejected,
                Message::new("test.hook", "The hook declined."),
            )
            .with_detail("hookOutput", "lint failed")
            .with_detail("token", "abc123secret")))
        });
        let e = rig
            .client
            .call::<CommitCreate>(
                CommitCreateParams {
                    repo_id: rig.repo_id.clone(),
                    message: "m".to_owned(),
                    amend: None,
                    no_verify: None,
                    sign: None,
                    co_authors: None,
                    allow_empty: None,
                },
                &with_correlation("fail-1"),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::HookRejected);
        assert_eq!(e.details["hookOutput"], json!("lint failed"));
        assert!(!serde_json::to_string(&e).unwrap().contains("abc123secret"));
        let events = rig.events.clone();
        wait_for(move || events.has("op.finished")).await;
        let finished = rig.events.named("op.finished").remove(0);
        assert_eq!(finished["opId"], json!("fail-1"));
        assert_eq!(finished["result"], json!("error"));
        assert_eq!(finished["error"]["code"], json!("HookRejected"));
        rig.dispose().await;
    });
}

#[test]
fn commands_list_describes_every_registered_handler() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(rig.client.call::<CommandsList>(NoParams {}, &o()).await);
        let mut types: Vec<String> = r.commands.iter().map(|c| c.command_type.clone()).collect();
        types.sort();
        let mut kinds: Vec<String> = COMMAND_KIND_METHODS
            .iter()
            .map(|(k, _)| (*k).to_owned())
            .collect();
        kinds.sort();
        assert_eq!(types, kinds);
        assert!(
            r.commands
                .iter()
                .all(|c| c.kind == gitaverse_application::CommandCategory::Local && !c.undoable)
        );
        rig.dispose().await;
    });
}

// commands.cancel

/// Holds the session's write lock until the returned resolver fires; resolves `entered` once
/// held and `done` once released.
async fn hold_lock(
    rig: &UnitRig,
    spawn: &Spawner,
) -> (
    gitaverse_kernel::Resolver<()>,
    gitaverse_kernel::Deferred<()>,
) {
    let (gate_tx, gate) = deferred::<()>();
    let (entered_tx, entered) = deferred::<()>();
    let (done_tx, done) = deferred::<()>();
    let session = Arc::clone(&rig.s.session);
    spawn(Box::pin(async move {
        let held = session
            .lock
            .write(
                |_cancel| async move {
                    entered_tx.resolve(());
                    gate.await;
                    Ok::<(), AppError>(())
                },
                &RepoWriteOptions::touching(&[]),
                &CallOptions::default(),
            )
            .await;
        assert!(held.is_ok());
        done_tx.resolve(());
    }));
    entered.await;
    (gate_tx, done)
}

#[test]
fn cancelling_a_queued_command_makes_its_run_answer_cancelled_and_the_handler_never_runs() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let (gate, done) = hold_lock(&rig, &spawn).await;
        let call = rig.client.call::<StagingStage>(
            StagingStageParams {
                repo_id: rig.repo_id.clone(),
                paths: LocalPathList::Paths(vec!["a.txt".to_owned()]),
            },
            &with_correlation("queued-1"),
        );
        // The executor announces the operation before it queues on the lock, so once
        // `op.started` arrived the cancel targets a known, queued operation.
        let events = rig.events.clone();
        wait_for(move || events.has("op.started")).await;
        let cancelled = rig
            .client
            .call::<CommandsCancel>(
                CommandsCancelParams {
                    op_id: "queued-1".to_owned(),
                },
                &o(),
            )
            .await;
        assert_eq!(cancelled, Ok(()));
        let r = call.await;
        assert_eq!(r.unwrap_err().code, ErrorCode::Cancelled);
        gate.resolve(());
        done.await;
        assert!(rig.executed().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn cancelling_an_unknown_operation_is_a_no_op() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = rig
            .client
            .call::<CommandsCancel>(
                CommandsCancelParams {
                    op_id: "nope".to_owned(),
                },
                &o(),
            )
            .await;
        assert_eq!(r, Ok(()));
        rig.dispose().await;
    });
}

#[test]
fn aborting_the_call_client_cancel_cancels_the_queued_command_too() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let (gate, done) = hold_lock(&rig, &spawn).await;
        let token = CancellationToken::new();
        let call = rig.client.call::<TagDelete>(
            TagDeleteParams {
                repo_id: rig.repo_id.clone(),
                names: vec!["v1".to_owned()],
            },
            &ApiCallOptions {
                cancel: Some(token.clone()),
                ..ApiCallOptions::default()
            },
        );
        token.cancel();
        assert_eq!(call.await.unwrap_err().code, ErrorCode::Cancelled);
        gate.resolve(());
        done.await;
        assert!(rig.executed().is_empty());
        rig.dispose().await;
    });
}

// events

#[test]
fn forwards_op_started_op_output_op_progress_and_op_finished_with_the_op_id_in_order() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.on_execute(|ctx, _e| {
            ctx.output(&OutputChunk {
                stream: OutputStream::Stderr,
                text: "hook says hi\n".to_owned(),
            });
            ctx.progress(&Progress {
                phase: "working".into(),
                done: Some(1),
                total: Some(4),
                message: Some(Message::new("x", "one of four")),
            });
            None
        });
        must(
            rig.client
                .call::<WorktreePrune>(
                    gitaverse_api_local::WorktreePruneParams {
                        repo_id: rig.repo_id.clone(),
                        paths: vec!["/wt/gone".to_owned()],
                    },
                    &with_correlation("ev-1"),
                )
                .await,
        );
        let events = rig.events.clone();
        wait_for(move || events.has("op.finished")).await;
        let mine = rig.events.of_op("ev-1");
        let names: Vec<&str> = mine.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["op.started", "op.output", "op.progress", "op.finished"]
        );
        assert_eq!(mine[0].1["opId"], json!("ev-1"));
        assert_eq!(mine[0].1["repoId"], json!(rig.repo_id));
        assert_eq!(mine[0].1["type"], json!("worktree.prune"));
        assert_eq!(
            mine[1].1,
            json!({ "opId": "ev-1", "stream": "stderr", "text": "hook says hi\n" })
        );
        assert_eq!(
            mine[2].1,
            json!({
                "opId": "ev-1",
                "progress": { "phase": "working", "done": 1, "total": 4,
                              "message": { "key": "x", "fallback": "one of four" } }
            })
        );
        assert_eq!(mine[3].1["result"], json!("ok"));
        assert_eq!(mine[3].1["warnings"], json!([]));
        rig.dispose().await;
    });
}

#[test]
fn events_of_a_repository_reach_only_the_connections_that_opened_it() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let stranger = rig.connect();
        let seen = support::Recorded::on(&stranger);
        rig.on_execute(|ctx, _e| {
            ctx.output(&OutputChunk {
                stream: OutputStream::Stdout,
                text: "x".to_owned(),
            });
            None
        });
        must(
            rig.client
                .call::<WorktreePrune>(
                    gitaverse_api_local::WorktreePruneParams {
                        repo_id: rig.repo_id.clone(),
                        paths: vec!["/wt/gone".to_owned()],
                    },
                    &o(),
                )
                .await,
        );
        let events = rig.events.clone();
        wait_for(move || events.has("op.finished")).await;
        assert!(!rig.events.all().is_empty());
        assert!(seen.all().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn a_second_connection_that_opens_the_repository_receives_the_events_too() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let second = rig.connect();
        let seen = support::Recorded::on(&second);
        must(
            second
                .call::<gitaverse_api::methods::ReposOpen>(
                    gitaverse_api::ReposOpenParams {
                        path: "/repo".to_owned(),
                        visibility: None,
                    },
                    &o(),
                )
                .await,
        );
        must(
            rig.client
                .call::<WorktreePrune>(
                    gitaverse_api_local::WorktreePruneParams {
                        repo_id: rig.repo_id.clone(),
                        paths: vec!["/wt/gone".to_owned()],
                    },
                    &o(),
                )
                .await,
        );
        let s2 = seen.clone();
        wait_for(move || s2.has("op.finished")).await;
        assert_eq!(seen.named("op.finished").len(), 1);
        rig.dispose().await;
    });
}

// group shape

#[test]
fn registers_every_method_of_the_schema_table_once_under_the_group_name_local() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let names = rig.server.method_names();
        for m in LOCAL_METHOD_NAMES {
            assert!(names.iter().any(|n| n == m), "{m}");
        }
        let mut unique = LOCAL_METHOD_NAMES.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), LOCAL_METHOD_NAMES.len());
        rig.dispose().await;
    });
}
