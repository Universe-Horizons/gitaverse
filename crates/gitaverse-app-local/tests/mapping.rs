//! Port of `local/mapping.test.ts`: handlers against scripted write ports over an in-memory
//! scenario: argument mapping to the ports, result values, precondition and failure paths, and
//! the compare-and-swap refusals of the custom undo/redo steps.
//!
//! TS calls the typed handler members directly; here the erased handler is prepared with the
//! parameters (`prepare`, the zod `parse`) and its members are called on the prepared command,
//! with results as JSON. TS passes `{} as never` parameters to some undo/redo calls; Rust passes
//! minimal valid parameters (the step does not read them).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "tests: assertions"
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_app_commands::{OutputChunk, OutputStream};
use gitaverse_application_testing::local::{
    DONE, UnitContext, UnitOptions, repo_builder, unit_context, writes,
};
use gitaverse_domain::{
    ConfigScope, HeadKind, HeadState, Oid, RefName, RefObjectType, RepoPath, RepoRelativePath,
    Revspec, StashRef, Submodule, SubmoduleState, Worktree, WorktreeFlag,
};
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{
    ApplyPatchOptions, BranchCreateOptions, BranchDeleteOptions, CheckoutOptions, CheckoutTarget,
    CleanOptions, CommitOptions, ExpectedOld, HookInfo, PathSelection, PathSides, Pathspec,
    RefListOptions, ResetMode, ResetOptions, RevertOptions, SignMode, StashApplyOptions,
    StashPushOptions, SubmoduleAddOptions, SubmoduleUpdateOptions, TagCreateOptions, UpdatableRef,
    UpstreamOptions, WorktreeAddOptions,
};
use gitaverse_testing::read_model::{
    ReadModelMethod, ScenarioBuilder, ScenarioBuilderOptions, ScenarioData,
};
use serde_json::{Value, json};
use support::{
    StashesOverride, a_ref, block, code, error, hex, o, prepared, run, snapshot, warning,
};

async fn context(data: Option<ScenarioData>) -> UnitContext {
    unit_context(data, UnitOptions::default()).await
}

fn err<T>(c: ErrorCode) -> Result<T, AppError> {
    Err(error(c))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "scripted return values are results"
)]
fn ok<T>(v: T) -> Result<T, AppError> {
    Ok(v)
}

fn file_commit(files: &[(&str, &str)]) -> gitaverse_testing::read_model::ScenarioCommit {
    gitaverse_application_testing::local::commit_files(files)
}

async fn undo(
    c: &UnitContext,
    kind: &str,
    params: Value,
    snap: gitaverse_app_commands::RepoSnapshot,
    result: Value,
) -> gitaverse_kernel::Result<()> {
    prepared(kind, params).undo(&c.ctx, &snap, &result).await
}

async fn redo(
    c: &UnitContext,
    kind: &str,
    params: Value,
    snap: gitaverse_app_commands::RepoSnapshot,
    result: Value,
) -> gitaverse_kernel::Result<Value> {
    prepared(kind, params).redo(&c.ctx, &snap, &result).await
}

fn exec_ok(
    r: (
        gitaverse_kernel::Result<Vec<gitaverse_app_commands::Warning>>,
        Option<gitaverse_kernel::Result<Value>>,
    ),
) -> Value {
    r.1.expect("preconditions passed")
        .expect("execute succeeded")
}

fn exec_code(
    r: (
        gitaverse_kernel::Result<Vec<gitaverse_app_commands::Warning>>,
        Option<gitaverse_kernel::Result<Value>>,
    ),
) -> ErrorCode {
    code(&r.1.expect("preconditions passed"))
}

fn pre_code(
    r: &(
        gitaverse_kernel::Result<Vec<gitaverse_app_commands::Warning>>,
        Option<gitaverse_kernel::Result<Value>>,
    ),
) -> ErrorCode {
    code(&r.0)
}

fn specs(paths: &[&str]) -> Vec<Pathspec> {
    paths.iter().map(|p| Pathspec::new(*p)).collect()
}

fn rn(name: &str) -> RefName {
    RefName::parse(name).unwrap()
}

// --- commit -------------------------------------------------------------------------------------

#[test]
fn maps_message_with_co_author_trailers_and_flags_to_commit_port_commit() {
    block(async {
        let c = context(None).await;
        c.write.commit.expect_call("commit").returns(ok(o("e")));
        let r = run(
            &c,
            "commit",
            json!({ "message": "Subject", "noVerify": true, "sign": false, "allowEmpty": true,
                    "coAuthors": [{ "name": "Ada", "email": "ada@example.com" }] }),
        )
        .await;
        assert_eq!(exec_ok(r), json!(hex("e")));
        assert_eq!(
            c.write.commit.calls_to("commit")[0]
                .get::<CommitOptions>(1)
                .unwrap(),
            &CommitOptions {
                message: "Subject\n\nCo-authored-by: Ada <ada@example.com>".to_owned(),
                amend: false,
                no_verify: true,
                sign: SignMode::NoSign,
                allow_empty: true,
                ..CommitOptions::default()
            }
        );
        c.dispose().await;
    });
}

#[test]
fn forwards_hook_output_of_a_rejection_as_op_output() {
    block(async {
        let c = context(None).await;
        c.write
            .commit
            .expect_call("commit")
            .returns(Err::<Oid, AppError>(
                error(ErrorCode::HookRejected).with_detail("hookOutput", "nope\n"),
            ));
        let r = run(&c, "commit", json!({ "message": "x" })).await;
        assert_eq!(exec_code(r), ErrorCode::HookRejected);
        assert_eq!(
            c.outputs(),
            [OutputChunk {
                stream: OutputStream::Stderr,
                text: "nope\n".to_owned()
            }]
        );
        c.dispose().await;
    });
}

#[test]
fn warns_when_amending_a_commit_reachable_from_a_remote_tracking_branch() {
    block(async {
        let data = repo_builder()
            .commit("a", file_commit(&[("a.txt", "a\n")]))
            .remote_branch("origin", "main", None)
            .build();
        let c = context(Some(data)).await;
        let pre = prepared("commit", json!({ "message": "x", "amend": true }))
            .preconditions(&c.ctx)
            .await
            .unwrap();
        let codes: Vec<&str> = pre.iter().map(|w| w.code.as_str()).collect();
        assert_eq!(codes, ["commit.amendPublished"]);
        let reword = prepared("commit.amendMessage", json!({ "message": "x" }))
            .preconditions(&c.ctx)
            .await
            .unwrap();
        assert_eq!(reword.len(), 1);
        c.dispose().await;
    });
}

#[test]
fn a_failing_published_check_does_not_block_the_amend() {
    block(async {
        let c = context(None).await;
        let amend = json!({ "message": "x", "amend": true });
        c.model()
            .fail_next(ReadModelMethod::LogContainingRefs, ErrorCode::GitFailed);
        let pre = prepared("commit", amend.clone())
            .preconditions(&c.ctx)
            .await
            .unwrap();
        assert!(pre.is_empty());
        c.model()
            .fail_next(ReadModelMethod::LogContainingRefs, ErrorCode::Cancelled);
        assert_eq!(
            code(&prepared("commit", amend).preconditions(&c.ctx).await),
            ErrorCode::Cancelled
        );
        c.dispose().await;
    });
}

#[test]
fn amend_needs_a_commit_to_amend() {
    block(async {
        let c = context(Some(repo_builder().build())).await;
        assert_eq!(
            code(
                &prepared("commit", json!({ "message": "x", "amend": true }))
                    .preconditions(&c.ctx)
                    .await
            ),
            ErrorCode::PreconditionFailed
        );
        c.dispose().await;
    });
}

#[test]
fn rewords_by_swapping_the_index_around_the_amend_and_restoring_it_afterwards() {
    block(async {
        let c = context(None).await;
        let saved = o("1");
        c.write
            .ref_update
            .expect_call("write_tree")
            .returns(ok(saved.clone()));
        c.write
            .ref_update
            .expect_call("read_tree")
            .returns(DONE)
            .times(2);
        c.write
            .ref_update
            .expect_call("update_index_refresh")
            .returns(DONE);
        c.write
            .commit
            .expect_call("commit")
            .returns(err::<Oid>(ErrorCode::HookRejected));
        let exec = prepared(
            "commit.amendMessage",
            json!({ "message": "Better", "noVerify": true }),
        )
        .execute(&c.ctx)
        .await;
        assert_eq!(code(&exec), ErrorCode::HookRejected);
        let reads = c.write.ref_update.calls_to("read_tree");
        assert_eq!(reads[1].get::<Revspec>(1).unwrap().as_str(), saved.as_str());
        assert_eq!(
            c.write.commit.calls_to("commit")[0]
                .get::<CommitOptions>(1)
                .unwrap(),
            &CommitOptions {
                message: "Better".to_owned(),
                amend: true,
                no_verify: true,
                allow_empty: true,
                ..CommitOptions::default()
            }
        );
        c.dispose().await;
    });
}

#[test]
fn rewording_refuses_an_unmerged_index() {
    block(async {
        let c = context(None).await;
        c.write
            .ref_update
            .expect_call("write_tree")
            .returns(err::<Oid>(ErrorCode::Conflict));
        let exec = prepared("commit.amendMessage", json!({ "message": "x" }))
            .execute(&c.ctx)
            .await;
        assert_eq!(code(&exec), ErrorCode::PreconditionFailed);
        c.dispose().await;
    });
}

// --- staging ------------------------------------------------------------------------------------

#[test]
fn maps_huge_path_lists_without_dropping_entries() {
    block(async {
        let c = context(None).await;
        let paths: Vec<String> = (0..20_000)
            .map(|i| format!("dir {}/file {i}.txt", i % 7))
            .collect();
        c.write.working_tree.expect_call("stage").returns(DONE);
        prepared("stage", json!({ "paths": paths }))
            .execute(&c.ctx)
            .await
            .unwrap();
        match c.write.working_tree.calls_to("stage")[0]
            .get::<PathSelection>(1)
            .unwrap()
        {
            PathSelection::Paths(p) => assert_eq!(p.len(), 20_000),
            PathSelection::All => panic!("expected paths"),
        }
        c.dispose().await;
    });
}

#[test]
fn maps_stage_unstage_selections() {
    block(async {
        let c = context(None).await;
        c.write.working_tree.expect_call("stage").returns(DONE);
        c.write.working_tree.expect_call("unstage").returns(DONE);
        prepared("stage", json!({ "paths": ["a.txt"] }))
            .execute(&c.ctx)
            .await
            .unwrap();
        prepared("unstage", json!({ "paths": "all" }))
            .execute(&c.ctx)
            .await
            .unwrap();
        assert_eq!(
            c.write.working_tree.calls_to("stage")[0]
                .get::<PathSelection>(1)
                .unwrap(),
            &PathSelection::Paths(specs(&["a.txt"]))
        );
        assert_eq!(
            c.write.working_tree.calls_to("unstage")[0]
                .get::<PathSelection>(1)
                .unwrap(),
            &PathSelection::All
        );
        c.dispose().await;
    });
}

#[test]
fn builds_the_hunk_patch_from_the_worktree_diff_and_applies_it_to_the_index() {
    block(async {
        let data = repo_builder()
            .commit("a", file_commit(&[("a.txt", "one\ntwo\nthree\n")]))
            .worktree(writes(&[("a.txt", "one\nTWO\nthree\n")]))
            .build();
        let c = context(Some(data)).await;
        c.write
            .working_tree
            .expect_call("apply_patch")
            .returns(DONE);
        prepared(
            "stageHunks",
            json!({ "selection": { "path": "a.txt", "hunks": [{ "index": 0 }] }, "context": 3 }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        let call = &c.write.working_tree.calls_to("apply_patch")[0];
        assert!(call.get::<String>(1).unwrap().contains("+TWO"));
        assert_eq!(
            call.get::<ApplyPatchOptions>(2).unwrap(),
            &ApplyPatchOptions {
                index: true,
                worktree: false,
                reverse: false,
                check: false
            }
        );
        c.dispose().await;
    });
}

#[test]
fn reports_a_stale_selection_when_the_file_has_no_change() {
    block(async {
        let c = context(None).await;
        let exec = prepared(
            "stageHunks",
            json!({ "selection": { "path": "a.txt", "hunks": [{ "index": 0 }] }, "context": 3 }),
        )
        .execute(&c.ctx)
        .await;
        assert_eq!(code(&exec), ErrorCode::PreconditionFailed);
        let missing = prepared(
            "unstageHunks",
            json!({ "selection": { "path": "nope.txt", "hunks": [{ "index": 0 }] }, "context": 3 }),
        )
        .execute(&c.ctx)
        .await;
        assert!(missing.is_err());
        c.dispose().await;
    });
}

#[test]
fn apply_patch_undo_redo_check_the_patch_first_and_report_a_conflict() {
    block(async {
        let c = context(None).await;
        let p = json!({ "patch": "P", "index": true, "worktree": false, "reverse": false });
        let checking = |a: &gitaverse_testing::scripted::ScriptedArgs| {
            a.get::<ApplyPatchOptions>(2).is_some_and(|o| o.check)
        };
        c.write
            .working_tree
            .expect_call("apply_patch")
            .when(checking)
            .returns(err::<()>(ErrorCode::Conflict));
        assert_eq!(
            code(&undo(&c, "applyPatch", p.clone(), snapshot(), Value::Null).await),
            ErrorCode::UndoConflict
        );
        c.write
            .working_tree
            .expect_call("apply_patch")
            .when(checking)
            .returns(err::<()>(ErrorCode::Io));
        assert_eq!(
            code(&redo(&c, "applyPatch", p.clone(), snapshot(), Value::Null).await),
            ErrorCode::Io
        );
        c.write
            .working_tree
            .expect_call("apply_patch")
            .returns(DONE)
            .times(2);
        redo(&c, "applyPatch", p, snapshot(), Value::Null)
            .await
            .unwrap();
        let options: Vec<ApplyPatchOptions> = c
            .write
            .working_tree
            .calls_to("apply_patch")
            .iter()
            .map(|a| *a.get::<ApplyPatchOptions>(2).unwrap())
            .collect();
        let opt = |reverse, check| ApplyPatchOptions {
            index: true,
            worktree: false,
            reverse,
            check,
        };
        assert_eq!(
            options,
            [
                opt(true, true),
                opt(false, true),
                opt(false, true),
                opt(false, false)
            ]
        );
        c.dispose().await;
    });
}

#[test]
fn discard_sorts_paths_into_restore_unstage_then_delete_and_delete() {
    block(async {
        let data = repo_builder()
            .commit("a", file_commit(&[("a.txt", "a\n"), ("b.txt", "b\n")]))
            .index(writes(&[
                ("new.txt", "staged new\n"),
                ("b.txt", "b staged\n"),
            ]))
            .worktree(writes(&[("a.txt", "a edited\n"), ("u.txt", "untracked\n")]))
            .build();
        let c = context(Some(data)).await;
        c.write.working_tree.expect_call("unstage").returns(DONE);
        c.write.working_tree.expect_call("discard").returns(DONE);
        c.write
            .working_tree
            .expect_call("clean")
            .returns(ok(Vec::<RepoRelativePath>::new()));
        prepared(
            "discard",
            json!({ "target": { "kind": "paths", "paths": "all" }, "staged": true, "untracked": true }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        assert_eq!(
            c.write.working_tree.calls_to("unstage")[0]
                .get::<PathSelection>(1)
                .unwrap(),
            &PathSelection::Paths(specs(&["new.txt"]))
        );
        let discard = &c.write.working_tree.calls_to("discard")[0];
        assert_eq!(
            discard.get::<Vec<Pathspec>>(1).unwrap(),
            &specs(&["a.txt", "b.txt"])
        );
        assert_eq!(
            discard.get::<PathSides>(2).unwrap(),
            &PathSides {
                staged: true,
                worktree: true
            }
        );
        assert_eq!(
            c.write.working_tree.calls_to("clean")[0]
                .get::<Option<Vec<Pathspec>>>(1)
                .unwrap(),
            &Some(specs(&["u.txt", "new.txt"]))
        );
        c.dispose().await;
    });
}

#[test]
fn discard_of_unchanged_paths_changes_nothing() {
    block(async {
        let c = context(None).await;
        prepared(
            "discard",
            json!({ "target": { "kind": "paths", "paths": ["a.txt"] } }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        assert!(c.write.working_tree.calls().is_empty());
        c.dispose().await;
    });
}

#[test]
fn clean_restore_and_stop_tracking_map_their_options() {
    block(async {
        let c = context(None).await;
        c.write
            .working_tree
            .expect_call("clean")
            .returns(ok(vec![RepoRelativePath::parse("tmp/x").unwrap()]));
        c.write.working_tree.expect_call("restore").returns(DONE);
        c.write
            .working_tree
            .expect_call("remove_from_index")
            .returns(DONE);
        prepared(
            "clean",
            json!({ "directories": false, "ignored": true, "paths": ["tmp"] }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        let clean = &c.write.working_tree.calls_to("clean")[0];
        assert_eq!(
            clean.get::<Option<Vec<Pathspec>>>(1).unwrap(),
            &Some(specs(&["tmp"]))
        );
        assert_eq!(
            clean.get::<CleanOptions>(2).unwrap(),
            &CleanOptions {
                directories: false,
                ignored: true,
                dry_run: false
            }
        );
        prepared(
            "restoreFromCommit",
            json!({ "oid": hex("a"), "paths": ["x"], "staged": false }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        let restore = &c.write.working_tree.calls_to("restore")[0];
        assert_eq!(restore.get::<Revspec>(1).unwrap().as_str(), hex("a"));
        assert_eq!(restore.get::<Vec<Pathspec>>(2).unwrap(), &specs(&["x"]));
        assert_eq!(
            restore.get::<PathSides>(3).unwrap(),
            &PathSides {
                staged: false,
                worktree: true
            }
        );
        prepared("ignore.stopTracking", json!({ "paths": ["a.txt"] }))
            .execute(&c.ctx)
            .await
            .unwrap();
        assert_eq!(
            c.write.working_tree.calls_to("remove_from_index")[0]
                .get::<Vec<Pathspec>>(1)
                .unwrap(),
            &specs(&["a.txt"])
        );
        c.dispose().await;
    });
}

#[test]
fn a_bare_repository_has_nothing_to_discard() {
    block(async {
        let data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
            path: Some("/repo.git".to_owned()),
            bare: true,
            ..ScenarioBuilderOptions::default()
        })
        .commit("a", file_commit(&[("a.txt", "a\n")]))
        .build();
        let c = context(Some(data)).await;
        let exec = prepared(
            "discard",
            json!({ "target": { "kind": "paths", "paths": "all" } }),
        )
        .execute(&c.ctx)
        .await;
        assert_eq!(code(&exec), ErrorCode::PreconditionFailed);
        c.dispose().await;
    });
}

// --- branches -----------------------------------------------------------------------------------

#[test]
fn create_maps_start_point_force_and_track_refuses_an_existing_name() {
    block(async {
        let c = context(None).await;
        c.write.branch.expect_call("create").returns(ok(a_ref(
            "refs/heads/new",
            &hex("a"),
            RefObjectType::Commit,
        )));
        let r = run(
            &c,
            "branch.create",
            json!({ "name": "new", "startPoint": "feature", "track": false }),
        )
        .await;
        assert_eq!(
            exec_ok(r),
            json!({ "ref": "refs/heads/new", "oid": hex("a") })
        );
        assert_eq!(
            c.write.branch.calls_to("create")[0]
                .get::<BranchCreateOptions>(1)
                .unwrap(),
            &BranchCreateOptions {
                name: rn("refs/heads/new"),
                start_point: Some(Revspec::parse("feature").unwrap()),
                checkout: false,
                track: Some(false),
                force: false,
            }
        );
        let exists = run(&c, "branch.create", json!({ "name": "feature" })).await;
        assert_eq!(pre_code(&exists), ErrorCode::PreconditionFailed);
        c.dispose().await;
    });
}

#[test]
fn create_undo_redo_refuse_when_the_branch_moved() {
    block(async {
        let c = context(None).await;
        let r = json!({ "ref": "refs/heads/feature", "oid": hex("f") });
        let p = json!({ "name": "feature" });
        assert_eq!(
            code(&undo(&c, "branch.create", p.clone(), snapshot(), r.clone()).await),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(&redo(&c, "branch.create", p, snapshot(), r).await),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn delete_checks_existence_and_the_checked_out_branch() {
    block(async {
        let c = context(None).await;
        let missing = run(&c, "branch.delete", json!({ "names": ["nope"] })).await;
        assert_eq!(pre_code(&missing), ErrorCode::NotFound);
        let current = run(&c, "branch.delete", json!({ "names": ["main"] })).await;
        assert_eq!(pre_code(&current), ErrorCode::PreconditionFailed);
        c.write.branch.expect_call("delete").returns(DONE);
        let r = exec_ok(
            run(
                &c,
                "branch.delete",
                json!({ "names": ["feature"], "force": true }),
            )
            .await,
        );
        assert_eq!(r["deleted"][0]["ref"], json!("refs/heads/feature"));
        assert_eq!(r["deleted"].as_array().unwrap().len(), 1);
        assert_eq!(
            c.write.branch.calls_to("delete")[0]
                .get::<BranchDeleteOptions>(1)
                .unwrap(),
            &BranchDeleteOptions {
                name: rn("refs/heads/feature"),
                force: true
            }
        );
        c.dispose().await;
    });
}

#[test]
fn remote_delete_uses_compare_and_swap_on_the_remote_tracking_ref() {
    block(async {
        let c = context(None).await;
        c.write.ref_update.expect_call("delete").returns(DONE);
        exec_ok(
            run(
                &c,
                "branch.delete",
                json!({ "names": ["origin/main"], "remote": true }),
            )
            .await,
        );
        let call = &c.write.ref_update.calls_to("delete")[0];
        assert_eq!(
            call.get::<RefName>(1).unwrap().as_str(),
            "refs/remotes/origin/main"
        );
        let expected = call.get::<Option<Oid>>(2).unwrap().as_ref().unwrap();
        assert_eq!(expected.as_str().len(), 40);
        c.dispose().await;
    });
}

#[test]
fn delete_undo_refuses_when_a_deleted_branch_reappeared_redo_when_it_moved() {
    block(async {
        let c = context(None).await;
        let r = json!({ "deleted": [{ "ref": "refs/heads/feature", "oid": hex("0") }] });
        let p = json!({ "names": ["feature"], "force": false, "remote": false });
        assert_eq!(
            code(&undo(&c, "branch.delete", p.clone(), snapshot(), r.clone()).await),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(&redo(&c, "branch.delete", p, snapshot(), r).await),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn rename_preconditions_same_name_missing_source_existing_target() {
    block(async {
        let c = context(None).await;
        let same = run(&c, "branch.rename", json!({ "from": "main", "to": "main" })).await;
        assert_eq!(pre_code(&same), ErrorCode::InvalidArgument);
        let missing = run(&c, "branch.rename", json!({ "from": "nope", "to": "x" })).await;
        assert_eq!(pre_code(&missing), ErrorCode::NotFound);
        let taken = run(
            &c,
            "branch.rename",
            json!({ "from": "main", "to": "feature" }),
        )
        .await;
        assert_eq!(pre_code(&taken), ErrorCode::PreconditionFailed);
        c.dispose().await;
    });
}

#[test]
fn checkout_refuses_local_changes_under_refuse_and_a_taken_branch_name() {
    block(async {
        let data = repo_builder()
            .commit("a", file_commit(&[("a.txt", "a\n")]))
            .branch("x", None, false)
            .worktree(writes(&[("a.txt", "dirty\n")]))
            .build();
        let c = context(Some(data)).await;
        let dirty = run(
            &c,
            "branch.checkout",
            json!({ "target": "x", "policy": "refuse" }),
        )
        .await;
        assert_eq!(pre_code(&dirty), ErrorCode::UnstagedChanges);
        let taken = run(
            &c,
            "branch.checkout",
            json!({ "target": "x", "policy": "force", "createBranch": "x" }),
        )
        .await;
        assert_eq!(pre_code(&taken), ErrorCode::PreconditionFailed);
        let unknown = run(
            &c,
            "branch.checkout",
            json!({ "target": "nope", "policy": "force" }),
        )
        .await;
        assert_eq!(pre_code(&unknown), ErrorCode::UnknownRevision);
        c.dispose().await;
    });
}

fn detached(oid: Oid) -> HeadState {
    HeadState {
        kind: HeadKind::Detached,
        ref_name: None,
        oid: Some(oid),
    }
}

fn on_branch(name: &str, oid: Oid) -> HeadState {
    HeadState {
        kind: HeadKind::Branch,
        ref_name: Some(rn(name)),
        oid: Some(oid),
    }
}

#[test]
fn checkout_policies_map_to_the_port_force_flag_detach_for_commits() {
    block(async {
        let c = context(None).await;
        c.write
            .branch
            .expect_call("checkout")
            .returns(ok(detached(o("a"))))
            .times(2);
        let forced = exec_ok(
            run(
                &c,
                "branch.checkout",
                json!({ "target": "feature", "policy": "force" }),
            )
            .await,
        );
        assert_eq!(
            forced["head"],
            json!({ "kind": "detached", "oid": hex("a") })
        );
        exec_ok(
            run(
                &c,
                "branch.checkout",
                json!({ "target": "v1", "policy": "force" }),
            )
            .await,
        );
        let calls = c.write.branch.calls_to("checkout");
        assert_eq!(
            calls[0].get::<CheckoutOptions>(1).unwrap(),
            &CheckoutOptions {
                force: true,
                ..CheckoutOptions::new(CheckoutTarget::Ref(rn("refs/heads/feature")))
            }
        );
        let second = calls[1].get::<CheckoutOptions>(1).unwrap();
        assert!(second.detach && second.force);
        c.dispose().await;
    });
}

fn stash_ref(c: &str, message: &str) -> StashRef {
    StashRef {
        index: 0,
        oid: o(c),
        base_oid: o("a"),
        index_oid: o("b"),
        untracked_oid: None,
        message: message.to_owned(),
        time: 0,
    }
}

#[test]
fn autostash_stash_switch_pop_a_failed_switch_pops_back() {
    block(async {
        let c = context(None).await;
        c.write
            .stash
            .expect_call("push")
            .returns(ok(Some(stash_ref("5", "m"))))
            .times(2);
        c.write
            .branch
            .expect_call("checkout")
            .returns(err::<HeadState>(ErrorCode::WouldOverwrite));
        c.write.stash.expect_call("pop").returns(DONE).times(2);
        let failed = run(
            &c,
            "branch.checkout",
            json!({ "target": "feature", "policy": "autostash" }),
        )
        .await;
        assert_eq!(exec_code(failed), ErrorCode::WouldOverwrite);
        assert_eq!(c.write.stash.calls_to("pop").len(), 1);
        c.write
            .branch
            .expect_call("checkout")
            .returns(ok(on_branch("refs/heads/feature", o("a"))));
        let r = exec_ok(
            run(
                &c,
                "branch.checkout",
                json!({ "target": "feature", "policy": "autostash" }),
            )
            .await,
        );
        assert_eq!(
            r,
            json!({ "head": { "kind": "branch", "ref": "refs/heads/feature", "oid": hex("a") } })
        );
        c.dispose().await;
    });
}

#[test]
fn autostash_keeps_the_stash_on_a_conflicting_re_apply_and_retries_without_the_index() {
    block(async {
        let c = context(None).await;
        c.write
            .stash
            .expect_call("push")
            .returns(ok(Some(stash_ref("5", "m"))));
        c.write
            .branch
            .expect_call("checkout")
            .returns(ok(on_branch("refs/heads/feature", o("a"))));
        c.write
            .stash
            .expect_call("pop")
            .when(|a| {
                a.get::<StashApplyOptions>(2)
                    .is_some_and(|o| o.reinstate_index)
            })
            .returns(err::<()>(ErrorCode::GitFailed));
        c.write
            .stash
            .expect_call("pop")
            .when(|a| {
                a.get::<StashApplyOptions>(2)
                    .is_some_and(|o| !o.reinstate_index)
            })
            .returns(err::<()>(ErrorCode::Conflict));
        let r = exec_ok(
            run(
                &c,
                "branch.checkout",
                json!({ "target": "feature", "policy": "autostash" }),
            )
            .await,
        );
        assert_eq!(r["stashLeft"], json!(hex("5")));
        let streams: Vec<OutputStream> = c.outputs().iter().map(|o| o.stream).collect();
        assert_eq!(streams, [OutputStream::Stderr]);
        c.dispose().await;
    });
}

#[test]
fn checkout_undo_refuses_from_an_unborn_branch_with_a_left_stash_or_a_moved_head() {
    block(async {
        let c = context(None).await;
        let result =
            json!({ "head": { "kind": "branch", "ref": "refs/heads/feature", "oid": hex("a") } });
        let p = json!({ "target": "feature", "policy": "refuse", "detach": false });
        let mut unborn = snapshot();
        unborn.head = HeadState {
            kind: HeadKind::Unborn,
            ref_name: Some(rn("refs/heads/main")),
            oid: None,
        };
        assert_eq!(
            code(&undo(&c, "branch.checkout", p.clone(), unborn, result.clone()).await),
            ErrorCode::Unsupported
        );
        let mut left = result.clone();
        left["stashLeft"] = json!("x");
        assert_eq!(
            code(&undo(&c, "branch.checkout", p.clone(), snapshot(), left).await),
            ErrorCode::PreconditionFailed
        );
        assert_eq!(
            code(&undo(&c, "branch.checkout", p.clone(), snapshot(), result.clone()).await),
            ErrorCode::UndoConflict
        );
        let mut skipped = snapshot();
        skipped.warnings = vec![warning("undo.backupTooLarge")];
        assert_eq!(
            code(&undo(&c, "branch.checkout", p, skipped, result).await),
            ErrorCode::PreconditionFailed
        );
        c.dispose().await;
    });
}

#[test]
fn set_upstream_missing_branch_or_upstream_undo_refuses_a_changed_upstream() {
    block(async {
        let c = context(None).await;
        let missing = run(
            &c,
            "branch.setUpstream",
            json!({ "branch": "nope", "upstream": null }),
        )
        .await;
        assert_eq!(pre_code(&missing), ErrorCode::NotFound);
        let no_upstream = run(
            &c,
            "branch.setUpstream",
            json!({ "branch": "main", "upstream": "origin/nope" }),
        )
        .await;
        assert_eq!(pre_code(&no_upstream), ErrorCode::NotFound);
        c.write.branch.expect_call("set_upstream").returns(DONE);
        let r = exec_ok(
            run(
                &c,
                "branch.setUpstream",
                json!({ "branch": "main", "upstream": "origin/main" }),
            )
            .await,
        );
        assert_eq!(
            r,
            json!({ "branch": "refs/heads/main", "previous": null, "upstream": "refs/remotes/origin/main" })
        );
        assert_eq!(
            c.write.branch.calls_to("set_upstream")[0]
                .get::<UpstreamOptions>(1)
                .unwrap(),
            &UpstreamOptions {
                branch: rn("refs/heads/main"),
                upstream: Some(rn("refs/remotes/origin/main"))
            }
        );
        let p = json!({ "branch": "main", "upstream": null });
        assert_eq!(
            code(&undo(&c, "branch.setUpstream", p.clone(), snapshot(), r.clone()).await),
            ErrorCode::UndoConflict
        );
        let mut moved = r;
        moved["previous"] = json!("refs/remotes/origin/x");
        assert_eq!(
            code(&redo(&c, "branch.setUpstream", p.clone(), snapshot(), moved).await),
            ErrorCode::UndoConflict
        );
        // Unchanged upstream: no port call.
        exec_ok(run(&c, "branch.setUpstream", p).await);
        assert_eq!(c.write.branch.calls_to("set_upstream").len(), 1);
        c.dispose().await;
    });
}

// --- tags ---------------------------------------------------------------------------------------

#[test]
fn tag_create_maps_options_refuses_an_existing_name_unless_forced() {
    block(async {
        let c = context(None).await;
        c.write.tag.expect_call("create").returns(ok(a_ref(
            "refs/tags/v9",
            &hex("9"),
            RefObjectType::Commit,
        )));
        let r = exec_ok(
            run(
                &c,
                "tag.create",
                json!({ "name": "v9", "target": "HEAD", "message": "m", "sign": true }),
            )
            .await,
        );
        assert_eq!(r, json!({ "ref": "refs/tags/v9", "oid": hex("9") }));
        assert_eq!(
            c.write.tag.calls_to("create")[0]
                .get::<TagCreateOptions>(1)
                .unwrap(),
            &TagCreateOptions {
                name: rn("refs/tags/v9"),
                target: Some(Revspec::parse("HEAD").unwrap()),
                message: Some("m".to_owned()),
                sign: SignMode::Sign,
                force: false,
            }
        );
        let exists = run(&c, "tag.create", json!({ "name": "v1" })).await;
        assert_eq!(pre_code(&exists), ErrorCode::PreconditionFailed);
        let forced = prepared("tag.create", json!({ "name": "v1", "force": true }))
            .preconditions(&c.ctx)
            .await;
        assert!(forced.is_ok());
        c.dispose().await;
    });
}

#[test]
fn tag_rename_is_one_command_create_under_the_new_name_then_delete_the_old_one_cas() {
    block(async {
        let c = context(None).await;
        c.write.ref_update.expect_call("update").returns(DONE);
        c.write.ref_update.expect_call("delete").returns(DONE);
        let r = exec_ok(
            run(
                &c,
                "tag.rename",
                json!({ "from": "v1", "to": "v1-renamed" }),
            )
            .await,
        );
        assert_eq!(r["ref"], json!("refs/tags/v1-renamed"));
        let update = &c.write.ref_update.calls_to("update")[0];
        assert_eq!(
            update.get::<UpdatableRef>(1).unwrap().as_str(),
            "refs/tags/v1-renamed"
        );
        assert_eq!(
            update.get::<ExpectedOld>(3).unwrap(),
            &ExpectedOld::MustNotExist
        );
        let target = update.get::<Oid>(2).unwrap().clone();
        let delete = &c.write.ref_update.calls_to("delete")[0];
        assert_eq!(delete.get::<RefName>(1).unwrap().as_str(), "refs/tags/v1");
        assert_eq!(delete.get::<Option<Oid>>(2).unwrap(), &Some(target));
        c.dispose().await;
    });
}

#[test]
fn a_rename_whose_delete_fails_removes_the_copy_again_not_journaled_no_second_tag() {
    block(async {
        let c = context(None).await;
        c.write.ref_update.expect_call("update").returns(DONE);
        c.write
            .ref_update
            .expect_call("delete")
            .returns(err::<()>(ErrorCode::Io));
        c.write.ref_update.expect_call("delete").returns(DONE);
        let r = run(
            &c,
            "tag.rename",
            json!({ "from": "v1", "to": "v1-renamed" }),
        )
        .await;
        assert_eq!(exec_code(r), ErrorCode::Io);
        let target = c.write.ref_update.calls_to("update")[0]
            .get::<Oid>(2)
            .unwrap()
            .clone();
        let delete = &c.write.ref_update.calls_to("delete")[1];
        assert_eq!(
            delete.get::<RefName>(1).unwrap().as_str(),
            "refs/tags/v1-renamed"
        );
        assert_eq!(delete.get::<Option<Oid>>(2).unwrap(), &Some(target));
        c.dispose().await;
    });
}

#[test]
fn a_bulk_delete_that_fails_part_way_re_creates_the_tags_it_already_deleted() {
    block(async {
        let c = context(None).await;
        let tags = c
            .ctx
            .engine
            .refs
            .list(
                c.ctx.info(),
                &RefListOptions {
                    patterns: vec!["refs/tags/".to_owned()],
                },
                &CallOptions::default(),
            )
            .await
            .unwrap();
        let v1 = tags
            .iter()
            .find(|t| t.name.as_str() == "refs/tags/v1")
            .expect("scenario has tag v1")
            .clone();
        c.write.tag.expect_call("delete").returns(DONE);
        c.write
            .tag
            .expect_call("delete")
            .returns(err::<()>(ErrorCode::Io));
        c.write.ref_update.expect_call("update").returns(DONE);
        let r = run(&c, "tag.delete", json!({ "names": ["v1", "v2"] })).await;
        assert_eq!(exec_code(r), ErrorCode::Io);
        let update = &c.write.ref_update.calls_to("update")[0];
        assert_eq!(
            update.get::<UpdatableRef>(1).unwrap().as_str(),
            "refs/tags/v1"
        );
        assert_eq!(update.get::<Oid>(2).unwrap(), &v1.oid);
        assert_eq!(
            update.get::<ExpectedOld>(3).unwrap(),
            &ExpectedOld::MustNotExist
        );
        c.dispose().await;
    });
}

#[test]
fn renaming_an_annotated_tag_re_creates_the_annotation() {
    block(async {
        let c = context(None).await;
        c.write.tag.expect_call("create").returns(ok(a_ref(
            "refs/tags/v3",
            &hex("3"),
            RefObjectType::Tag,
        )));
        c.write.ref_update.expect_call("delete").returns(DONE);
        exec_ok(run(&c, "tag.rename", json!({ "from": "v2", "to": "v3" })).await);
        let create = c.write.tag.calls_to("create")[0]
            .get::<TagCreateOptions>(1)
            .unwrap()
            .clone();
        assert_eq!(create.name.as_str(), "refs/tags/v3");
        assert_eq!(create.message.as_deref(), Some("Release 2\n\nNotes."));
        assert!(!create.force);
        c.dispose().await;
    });
}

#[test]
fn rename_and_move_preconditions() {
    block(async {
        let c = context(None).await;
        let cases = [
            (
                "tag.rename",
                json!({ "from": "v1", "to": "v1" }),
                ErrorCode::InvalidArgument,
            ),
            (
                "tag.rename",
                json!({ "from": "nope", "to": "x" }),
                ErrorCode::NotFound,
            ),
            (
                "tag.rename",
                json!({ "from": "v1", "to": "v2" }),
                ErrorCode::PreconditionFailed,
            ),
            (
                "tag.move",
                json!({ "name": "nope", "target": "HEAD" }),
                ErrorCode::NotFound,
            ),
            (
                "tag.move",
                json!({ "name": "v1", "target": "nope" }),
                ErrorCode::UnknownRevision,
            ),
            (
                "tag.delete",
                json!({ "names": ["v1", "nope"] }),
                ErrorCode::NotFound,
            ),
        ];
        for (kind, params, want) in cases {
            let r = run(&c, kind, params.clone()).await;
            assert_eq!(pre_code(&r), want, "{kind} {params}");
        }
        c.dispose().await;
    });
}

#[test]
fn move_points_lightweight_tags_with_compare_and_swap_and_annotated_tags_with_force() {
    block(async {
        let c = context(None).await;
        c.write.ref_update.expect_call("update").returns(DONE);
        let light = exec_ok(run(&c, "tag.move", json!({ "name": "v1", "target": "HEAD" })).await);
        let previous = Oid::parse(light["previous"].as_str().unwrap()).unwrap();
        assert_eq!(
            c.write.ref_update.calls_to("update")[0]
                .get::<ExpectedOld>(3)
                .unwrap(),
            &ExpectedOld::Oid(previous)
        );
        c.write.tag.expect_call("create").returns(ok(a_ref(
            "refs/tags/v2",
            &hex("4"),
            RefObjectType::Tag,
        )));
        let heavy =
            exec_ok(run(&c, "tag.move", json!({ "name": "v2", "target": "feature" })).await);
        assert_eq!(heavy["oid"], json!(hex("4")));
        assert!(
            c.write.tag.calls_to("create")[0]
                .get::<TagCreateOptions>(1)
                .unwrap()
                .force
        );
        c.dispose().await;
    });
}

// --- stash --------------------------------------------------------------------------------------

#[test]
fn push_maps_options_and_reports_an_empty_push_as_null() {
    block(async {
        let c = context(None).await;
        c.write
            .stash
            .expect_call("push")
            .returns(ok(None::<StashRef>));
        let p = json!({ "message": "m", "paths": ["a.txt"], "keepIndex": true });
        let r = prepared("stash.push", p.clone())
            .execute(&c.ctx)
            .await
            .unwrap();
        assert_eq!(r, json!({ "oid": null }));
        assert_eq!(
            c.write.stash.calls_to("push")[0]
                .get::<StashPushOptions>(1)
                .unwrap(),
            &StashPushOptions {
                message: Some("m".to_owned()),
                paths: specs(&["a.txt"]),
                include_untracked: false,
                keep_index: true,
                staged: false,
            }
        );
        undo(&c, "stash.push", p.clone(), snapshot(), r.clone())
            .await
            .unwrap();
        redo(&c, "stash.push", p, snapshot(), r).await.unwrap();
        c.dispose().await;
    });
}

#[test]
fn push_undo_refuses_when_the_top_entry_is_not_ours_redo_when_it_is_already_there() {
    block(async {
        let c = context(None).await;
        assert_eq!(
            code(
                &undo(
                    &c,
                    "stash.push",
                    json!({}),
                    snapshot(),
                    json!({ "oid": hex("0") })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        let stashes = c
            .ctx
            .engine
            .refs
            .stashes(c.ctx.info(), &CallOptions::default())
            .await
            .unwrap();
        let top = stashes.iter().find(|s| s.index == 0).unwrap();
        assert_eq!(
            code(
                &redo(
                    &c,
                    "stash.push",
                    json!({}),
                    snapshot(),
                    json!({ "oid": top.oid.as_str() })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn apply_pop_apply_paths_rename_check_the_index_drop_rejects_unknown_indices() {
    block(async {
        let c = context(None).await;
        for k in ["stash.apply", "stash.pop", "stash.rename"] {
            let params = if k == "stash.rename" {
                json!({ "index": 9, "message": "x" })
            } else {
                json!({ "index": 9 })
            };
            assert_eq!(
                pre_code(&run(&c, k, params).await),
                ErrorCode::NotFound,
                "{k}"
            );
        }
        let paths = run(
            &c,
            "stash.applyPaths",
            json!({ "index": 9, "paths": ["a"] }),
        )
        .await;
        assert_eq!(pre_code(&paths), ErrorCode::NotFound);
        let drop = run(&c, "stash.drop", json!({ "indices": [0, 9] })).await;
        assert_eq!(pre_code(&drop), ErrorCode::NotFound);
        c.dispose().await;
    });
}

fn drops(c: &UnitContext) -> Vec<u32> {
    c.write
        .stash
        .calls_to("drop")
        .iter()
        .map(|a| *a.get::<u32>(1).unwrap())
        .collect()
}

#[test]
fn drop_removes_the_highest_index_first_and_records_the_entries_in_index_order() {
    block(async {
        let c = context(None).await;
        c.write.stash.expect_call("drop").returns(DONE).times(2);
        let r = exec_ok(run(&c, "stash.drop", json!({ "indices": [0, 1, 1] })).await);
        assert_eq!(drops(&c), [1, 0]);
        let indices: Vec<u64> = r["dropped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["index"].as_u64().unwrap())
            .collect();
        assert_eq!(indices, [0, 1]);
        c.dispose().await;
    });
}

#[test]
fn a_failing_bulk_drop_stores_back_the_entries_it_already_dropped() {
    block(async {
        let mut c = context(None).await;
        let all = c
            .ctx
            .engine
            .refs
            .stashes(c.ctx.info(), &CallOptions::default())
            .await
            .unwrap();
        let (top, second) = (all[0].clone(), all[1].clone());
        // The listing before the run, then (once stash@{1} is gone) only the top entry.
        let calls = Arc::new(AtomicUsize::new(0));
        let inner = Arc::clone(&c.ctx.engine.refs);
        let only_top = vec![top.clone()];
        c.ctx.engine.refs = StashesOverride::wrap(inner, move || {
            if calls.fetch_add(1, Ordering::SeqCst) < 2 {
                all.clone()
            } else {
                only_top.clone()
            }
        });
        c.write.stash.expect_call("drop").returns(DONE);
        c.write
            .stash
            .expect_call("drop")
            .returns(err::<()>(ErrorCode::Io));
        // The rollback rewrites the list: drop the top entry, store both back bottom-up.
        c.write.stash.expect_call("drop").returns(DONE);
        c.write.stash.expect_call("store").returns(DONE).times(2);
        let r = run(&c, "stash.drop", json!({ "indices": [0, 1] })).await;
        assert_eq!(exec_code(r), ErrorCode::Io);
        assert_eq!(drops(&c), [1, 0, 0]);
        let stores: Vec<(Oid, String)> = c
            .write
            .stash
            .calls_to("store")
            .iter()
            .map(|a| {
                (
                    a.get::<Oid>(1).unwrap().clone(),
                    a.get::<String>(2).unwrap().clone(),
                )
            })
            .collect();
        assert_eq!(
            stores,
            [(second.oid, second.message), (top.oid, top.message)]
        );
        c.dispose().await;
    });
}

#[test]
fn pop_undo_refuses_when_the_entry_is_still_listed_redo_when_it_is_gone() {
    block(async {
        let c = context(None).await;
        let list = c
            .ctx
            .engine
            .refs
            .stashes(c.ctx.info(), &CallOptions::default())
            .await
            .unwrap();
        let entry = json!({ "index": 0, "oid": list[0].oid.as_str(), "message": list[0].message });
        let gone = json!({ "index": 0, "oid": hex("0"), "message": "m" });
        let pop = json!({ "index": 0, "reinstateIndex": false });
        assert_eq!(
            code(
                &undo(
                    &c,
                    "stash.pop",
                    pop.clone(),
                    snapshot(),
                    json!({ "entry": entry })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(&redo(&c, "stash.pop", pop, snapshot(), json!({ "entry": gone })).await),
            ErrorCode::UndoConflict
        );
        let drop = json!({ "indices": [0] });
        assert_eq!(
            code(
                &undo(
                    &c,
                    "stash.drop",
                    drop.clone(),
                    snapshot(),
                    json!({ "dropped": [entry] })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(
                &redo(
                    &c,
                    "stash.drop",
                    drop,
                    snapshot(),
                    json!({ "dropped": [gone] })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(
                &undo(
                    &c,
                    "stash.rename",
                    json!({ "index": 0, "message": "x" }),
                    snapshot(),
                    json!({ "previous": entry, "renamed": gone })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn rename_records_the_previous_and_the_renamed_entry() {
    block(async {
        let c = context(None).await;
        c.write
            .stash
            .expect_call("rename")
            .returns(ok(stash_ref("7", "new")));
        let r = exec_ok(run(&c, "stash.rename", json!({ "index": 0, "message": "new" })).await);
        assert_eq!(
            r["renamed"],
            json!({ "index": 0, "oid": hex("7"), "message": "new" })
        );
        assert_eq!(r["previous"]["index"], json!(0));
        c.dispose().await;
    });
}

// --- history ------------------------------------------------------------------------------------

#[test]
fn reset_resolves_the_target_and_maps_the_mode() {
    block(async {
        let c = context(None).await;
        c.write.reset.expect_call("reset").returns(DONE);
        let r = exec_ok(run(&c, "reset", json!({ "target": "feature", "mode": "keep" })).await);
        assert_eq!(
            c.write.reset.calls_to("reset")[0]
                .get::<ResetOptions>(1)
                .unwrap(),
            &ResetOptions {
                target: Revspec::parse(r["to"].as_str().unwrap()).unwrap(),
                mode: ResetMode::Keep,
                paths: Vec::new(),
            }
        );
        c.dispose().await;
    });
}

#[test]
fn reset_warns_before_dropping_a_published_commit_not_for_a_no_op_reset() {
    block(async {
        let data = repo_builder()
            .commit("a", file_commit(&[("a.txt", "a\n")]))
            .commit("b", file_commit(&[("a.txt", "b\n")]))
            .remote_branch("origin", "main", None)
            .build();
        let c = context(Some(data)).await;
        let back = prepared("reset", json!({ "target": "HEAD~1", "mode": "hard" }))
            .preconditions(&c.ctx)
            .await
            .unwrap();
        let codes: Vec<&str> = back.iter().map(|w| w.code.as_str()).collect();
        assert_eq!(codes, ["reset.dropsPublished"]);
        let same = prepared("reset", json!({ "target": "HEAD", "mode": "hard" }))
            .preconditions(&c.ctx)
            .await
            .unwrap();
        assert!(same.is_empty());
        assert_eq!(
            code(
                &prepared("reset", json!({ "target": "nope", "mode": "hard" }))
                    .preconditions(&c.ctx)
                    .await
            ),
            ErrorCode::UnknownRevision
        );
        c.dispose().await;
    });
}

#[test]
fn reset_undo_refuses_a_moved_head_and_a_skipped_backup() {
    block(async {
        let c = context(None).await;
        let p = json!({ "target": "HEAD~1", "mode": "hard" });
        let r = json!({ "from": hex("b"), "to": hex("0") });
        assert_eq!(
            code(&undo(&c, "reset", p.clone(), snapshot(), r.clone()).await),
            ErrorCode::UndoConflict
        );
        let mut no_backup = snapshot();
        no_backup.warnings = vec![warning("undo.backupUnavailable")];
        assert_eq!(
            code(&undo(&c, "reset", p.clone(), no_backup, r.clone()).await),
            ErrorCode::PreconditionFailed
        );
        let mut unborn = snapshot();
        unborn.head = HeadState {
            kind: HeadKind::Unborn,
            ref_name: None,
            oid: None,
        };
        assert_eq!(
            code(&undo(&c, "reset", p, unborn, r).await),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn revert_maps_oids_and_mainline_and_returns_the_new_head() {
    block(async {
        let c = context(None).await;
        c.write.revert.expect_call("revert").returns(DONE);
        let r = prepared(
            "revert",
            json!({ "oids": [hex("a")], "noCommit": false, "mainline": 2 }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        assert_eq!(
            c.write.revert.calls_to("revert")[0]
                .get::<RevertOptions>(1)
                .unwrap(),
            &RevertOptions {
                oids: vec![o("a")],
                no_commit: false,
                mainline: Some(2),
            }
        );
        assert_eq!(r["head"].as_str().unwrap().len(), 40);
        c.write
            .revert
            .expect_call("revert")
            .returns(err::<()>(ErrorCode::Conflict));
        let failed = prepared("revert", json!({ "oids": [hex("a")], "noCommit": false }))
            .execute(&c.ctx)
            .await;
        assert_eq!(code(&failed), ErrorCode::Conflict);
        c.dispose().await;
    });
}

#[test]
fn revert_redo_refuses_when_head_is_not_where_the_snapshot_left_it() {
    block(async {
        let c = context(None).await;
        let mut snap = snapshot();
        snap.head = on_branch("refs/heads/main", o("0"));
        assert_eq!(
            code(
                &redo(
                    &c,
                    "revert",
                    json!({ "oids": [hex("a")], "noCommit": true }),
                    snap,
                    json!({ "head": "x" })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

// --- worktrees ----------------------------------------------------------------------------------

fn wt(path: &str, locked: Option<&str>) -> Worktree {
    Worktree {
        path: RepoPath::parse(path).unwrap(),
        head: Some(o("a")),
        branch: None,
        is_bare: false,
        is_detached: true,
        locked: locked.map(|r| WorktreeFlag {
            reason: Some(r.to_owned()),
        }),
        prunable: None,
        is_main: path == "/repo",
    }
}

#[test]
fn add_maps_the_options_and_records_the_created_branch() {
    block(async {
        let c = context(None).await;
        c.write
            .worktree
            .expect_call("list")
            .returns(ok(vec![wt("/repo", None)]));
        c.write.worktree.expect_call("add").returns(ok(Worktree {
            path: RepoPath::parse("/wt/new").unwrap(),
            head: Some(o("a")),
            branch: Some(rn("refs/heads/n")),
            is_bare: false,
            is_detached: false,
            locked: None,
            prunable: None,
            is_main: false,
        }));
        let r = prepared(
            "worktree.add",
            json!({ "path": "/wt/new", "newBranch": "n", "commitish": "HEAD" }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        assert_eq!(
            r,
            json!({ "path": "/wt/new", "head": hex("a"), "branch": "refs/heads/n", "createdBranch": "refs/heads/n" })
        );
        assert_eq!(
            c.write.worktree.calls_to("add")[0]
                .get::<WorktreeAddOptions>(1)
                .unwrap(),
            &WorktreeAddOptions {
                new_branch: Some(rn("refs/heads/n")),
                commitish: Some(Revspec::parse("HEAD").unwrap()),
                ..WorktreeAddOptions::new(RepoPath::parse("/wt/new").unwrap())
            }
        );
        c.dispose().await;
    });
}

#[test]
fn add_undo_refuses_a_missing_worktree_or_a_moved_branch_and_a_dirty_one() {
    block(async {
        let c = context(None).await;
        c.write
            .worktree
            .expect_call("list")
            .returns(ok(vec![wt("/repo", None), wt("/wt/one", None)]))
            .persist();
        let p = json!({ "path": "/wt/x" });
        assert_eq!(
            code(
                &undo(
                    &c,
                    "worktree.add",
                    p.clone(),
                    snapshot(),
                    json!({ "path": "/wt/none" })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(
                &undo(
                    &c,
                    "worktree.add",
                    p.clone(),
                    snapshot(),
                    json!({ "path": "/wt/one", "createdBranch": "refs/heads/feature", "head": hex("0") })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.write
            .worktree
            .expect_call("remove")
            .returns(err::<()>(ErrorCode::UnstagedChanges));
        assert_eq!(
            code(
                &undo(
                    &c,
                    "worktree.add",
                    p.clone(),
                    snapshot(),
                    json!({ "path": "/wt/one" })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(
                &redo(
                    &c,
                    "worktree.add",
                    p,
                    snapshot(),
                    json!({ "path": "/wt/x", "createdBranch": "refs/heads/feature" })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn remove_refuses_the_main_worktree_unknown_paths_and_locked_worktrees_without_force() {
    block(async {
        let c = context(None).await;
        c.write
            .worktree
            .expect_call("list")
            .returns(ok(vec![wt("/repo", None), wt("/wt/locked", Some("usb"))]))
            .persist();
        let main = run(&c, "worktree.remove", json!({ "path": "/repo" })).await;
        assert_eq!(pre_code(&main), ErrorCode::PreconditionFailed);
        let nope = run(&c, "worktree.remove", json!({ "path": "/nope" })).await;
        assert_eq!(pre_code(&nope), ErrorCode::NotFound);
        let locked = run(&c, "worktree.remove", json!({ "path": "/wt/locked" })).await;
        assert_eq!(pre_code(&locked), ErrorCode::PreconditionFailed);
        c.write.worktree.expect_call("unlock").returns(DONE);
        c.write.worktree.expect_call("remove").returns(DONE);
        let r = exec_ok(
            run(
                &c,
                "worktree.remove",
                json!({ "path": "/wt/locked/", "force": true }),
            )
            .await,
        );
        assert_eq!(r["locked"], json!({ "reason": "usb" }));
        assert_eq!(
            code(
                &undo(
                    &c,
                    "worktree.remove",
                    json!({ "path": "/wt/locked" }),
                    snapshot(),
                    r
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn lock_unlock_preconditions_and_undo_checks() {
    block(async {
        let c = context(None).await;
        c.write
            .worktree
            .expect_call("list")
            .returns(ok(vec![
                wt("/repo", None),
                wt("/wt/l", Some("why")),
                wt("/wt/u", None),
            ]))
            .persist();
        let already = run(&c, "worktree.lock", json!({ "path": "/wt/l" })).await;
        assert_eq!(pre_code(&already), ErrorCode::PreconditionFailed);
        let not_locked = run(&c, "worktree.unlock", json!({ "path": "/wt/u" })).await;
        assert_eq!(pre_code(&not_locked), ErrorCode::PreconditionFailed);
        c.write.worktree.expect_call("lock").returns(DONE);
        let locked = exec_ok(
            run(
                &c,
                "worktree.lock",
                json!({ "path": "/wt/u", "reason": "r" }),
            )
            .await,
        );
        assert_eq!(locked, json!({ "path": "/wt/u", "wasLocked": false }));
        assert_eq!(
            code(
                &undo(
                    &c,
                    "worktree.lock",
                    json!({ "path": "/wt/u" }),
                    snapshot(),
                    locked
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(
                &redo(
                    &c,
                    "worktree.unlock",
                    json!({ "path": "/wt/u" }),
                    snapshot(),
                    json!({ "path": "/wt/u", "wasLocked": true })
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.write.worktree.expect_call("unlock").returns(DONE);
        let unlocked = exec_ok(run(&c, "worktree.unlock", json!({ "path": "/wt/l" })).await);
        assert_eq!(
            unlocked,
            json!({ "path": "/wt/l", "wasLocked": true, "previousReason": "why" })
        );
        c.dispose().await;
    });
}

fn missing(path: &str) -> Worktree {
    Worktree {
        prunable: Some(WorktreeFlag::default()),
        ..wt(path, None)
    }
}

#[test]
fn prune_forgets_the_named_worktrees_one_by_one_and_no_other() {
    block(async {
        let c = context(None).await;
        c.write.worktree.expect_call("list").returns(ok(vec![
            wt("/repo", None),
            missing("/wt/gone"),
            missing("/wt/pulled out"),
        ]));
        c.write.worktree.expect_call("forget").returns(DONE);
        // One that git does not know any more is no reason to stop.
        prepared(
            "worktree.prune",
            json!({ "paths": ["/wt/gone", "/wt/forgotten before"] }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        let calls = c.write.worktree.calls_to("forget");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].get::<RepoPath>(1).unwrap().as_str(), "/wt/gone");
        assert!(c.write.worktree.calls_to("prune").is_empty());
        c.dispose().await;
    });
}

#[test]
fn prune_refuses_a_worktree_that_is_back_or_locked_since() {
    block(async {
        let c = context(None).await;
        for now in [wt("/wt/gone", None), {
            Worktree {
                locked: Some(WorktreeFlag::default()),
                ..missing("/wt/gone")
            }
        }] {
            c.write
                .worktree
                .expect_call("list")
                .returns(ok(vec![wt("/repo", None), now]));
            let r = prepared("worktree.prune", json!({ "paths": ["/wt/gone"] }))
                .execute(&c.ctx)
                .await;
            assert_eq!(code(&r), ErrorCode::Stale);
        }
        c.dispose().await;
    });
}

// --- submodules ---------------------------------------------------------------------------------

fn sub(name: &str, path: &str, url: &str, state: SubmoduleState) -> Submodule {
    Submodule {
        name: name.to_owned(),
        path: RepoRelativePath::parse(path).unwrap(),
        url: Some(url.to_owned()),
        head: None,
        state,
    }
}

fn lib() -> Submodule {
    sub(
        "lib",
        "vendor/lib",
        "https://example.invalid/lib.git",
        SubmoduleState::Initialized,
    )
}

#[test]
fn submodule_add_maps_the_options_undo_refuses_when_the_submodule_is_gone() {
    block(async {
        let c = context(None).await;
        c.write.submodule.expect_call("add").returns(ok(lib()));
        let p = json!({ "url": "u", "path": "vendor/lib", "name": "lib", "branch": "main" });
        let r = prepared("submodule.add", p.clone())
            .execute(&c.ctx)
            .await
            .unwrap();
        assert_eq!(
            r,
            json!({ "name": "lib", "path": "vendor/lib", "url": "u" })
        );
        assert_eq!(
            c.write.submodule.calls_to("add")[0]
                .get::<SubmoduleAddOptions>(1)
                .unwrap(),
            &SubmoduleAddOptions {
                url: "u".to_owned(),
                path: RepoRelativePath::parse("vendor/lib").unwrap(),
                name: Some("lib".to_owned()),
                branch: Some("main".to_owned()),
            }
        );
        c.write
            .submodule
            .expect_call("list")
            .returns(ok(Vec::<Submodule>::new()))
            .persist();
        assert_eq!(
            code(&undo(&c, "submodule.add", p, snapshot(), r.clone()).await),
            ErrorCode::UndoConflict
        );
        let remove = json!({ "path": "vendor/lib" });
        assert_eq!(
            code(&redo(&c, "submodule.remove", remove.clone(), snapshot(), r).await),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            pre_code(&run(&c, "submodule.remove", remove).await),
            ErrorCode::NotFound
        );
        c.dispose().await;
    });
}

#[test]
fn submodule_remove_records_the_configured_url_undo_without_a_url_is_unsupported() {
    block(async {
        let c = context(None).await;
        let mut placeholder = lib();
        placeholder.url = Some("placeholder".to_owned());
        c.write
            .submodule
            .expect_call("list")
            .returns(ok(vec![placeholder]))
            .persist();
        c.write.submodule.expect_call("remove").returns(DONE);
        let remove = json!({ "path": "vendor/lib" });
        let r = exec_ok(run(&c, "submodule.remove", remove.clone()).await);
        assert_eq!(r["url"], json!("placeholder"));
        assert_eq!(
            code(
                &undo(
                    &c,
                    "submodule.remove",
                    remove.clone(),
                    snapshot(),
                    json!({ "name": "lib", "path": "vendor/lib" })
                )
                .await
            ),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code(&undo(&c, "submodule.remove", remove, snapshot(), r.clone()).await),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(
                &redo(
                    &c,
                    "submodule.add",
                    json!({ "url": "u", "path": "vendor/lib" }),
                    snapshot(),
                    r
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

#[test]
fn init_records_only_submodules_that_were_not_initialised_update_maps_its_options() {
    block(async {
        let c = context(None).await;
        let mut fresh = lib();
        fresh.state = SubmoduleState::Uninitialized;
        c.write.submodule.expect_call("list").returns(ok(vec![
            fresh,
            sub("b", "b", "u", SubmoduleState::Initialized),
        ]));
        c.write.submodule.expect_call("init").returns(DONE).times(2);
        let r = prepared("submodule.init", json!({}))
            .execute(&c.ctx)
            .await
            .unwrap();
        assert_eq!(
            r["initialized"],
            json!([{ "name": "lib", "path": "vendor/lib" }])
        );
        redo(&c, "submodule.init", json!({}), snapshot(), r)
            .await
            .unwrap();
        redo(
            &c,
            "submodule.init",
            json!({}),
            snapshot(),
            json!({ "initialized": [] }),
        )
        .await
        .unwrap();
        assert_eq!(c.write.submodule.calls_to("init").len(), 2);
        c.write.submodule.expect_call("update").returns(DONE);
        prepared(
            "submodule.update",
            json!({ "paths": ["vendor/lib/"], "init": false, "recursive": true }),
        )
        .execute(&c.ctx)
        .await
        .unwrap();
        assert_eq!(
            c.write.submodule.calls_to("update")[0]
                .get::<SubmoduleUpdateOptions>(1)
                .unwrap(),
            &SubmoduleUpdateOptions {
                paths: vec![RepoRelativePath::parse("vendor/lib").unwrap()],
                init: false,
                recursive: true,
            }
        );
        c.dispose().await;
    });
}

// --- hooks --------------------------------------------------------------------------------------

#[test]
fn set_enabled_toggles_only_when_the_state_differs_undo_redo_check_the_current_state() {
    block(async {
        let c = context(None).await;
        c.write
            .hooks
            .expect_call("list")
            .returns(ok(vec![HookInfo {
                name: "pre-commit".to_owned(),
                path: "/repo/.git/hooks/pre-commit".into(),
                enabled: true,
            }]))
            .persist();
        let same = exec_ok(
            run(
                &c,
                "hooks.setEnabled",
                json!({ "name": "pre-commit", "enabled": true }),
            )
            .await,
        );
        assert_eq!(
            same,
            json!({ "name": "pre-commit", "wasEnabled": true, "enabled": true })
        );
        let p = json!({ "name": "pre-commit", "enabled": true });
        undo(&c, "hooks.setEnabled", p.clone(), snapshot(), same)
            .await
            .unwrap();
        c.write.hooks.expect_call("set_enabled").returns(DONE);
        let off = exec_ok(
            run(
                &c,
                "hooks.setEnabled",
                json!({ "name": "pre-commit", "enabled": false }),
            )
            .await,
        );
        let call = &c.write.hooks.calls_to("set_enabled")[0];
        assert_eq!(call.get::<String>(1).unwrap(), "pre-commit");
        assert_eq!(call.get::<bool>(2), Some(&false));
        assert_eq!(
            code(&undo(&c, "hooks.setEnabled", p, snapshot(), off).await),
            ErrorCode::UndoConflict
        );
        let missing = run(
            &c,
            "hooks.setEnabled",
            json!({ "name": "post-commit", "enabled": true }),
        )
        .await;
        assert_eq!(pre_code(&missing), ErrorCode::NotFound);
        c.dispose().await;
    });
}

#[test]
fn set_hooks_path_writes_the_local_config_undo_refuses_when_it_changed() {
    block(async {
        let data = repo_builder()
            .commit("a", file_commit(&[("a.txt", "a\n")]))
            .config("core.hooksPath", ".husky", Some(ConfigScope::Local))
            .build();
        let c = context(Some(data)).await;
        let r = prepared("hooks.setHooksPath", json!({ "path": ".husky" }))
            .execute(&c.ctx)
            .await
            .unwrap();
        assert_eq!(r, json!({ "previous": ".husky", "path": ".husky" }));
        let changed = json!({ "previous": null, "path": ".githooks" });
        let p = json!({ "path": ".githooks" });
        assert_eq!(
            code(
                &undo(
                    &c,
                    "hooks.setHooksPath",
                    p.clone(),
                    snapshot(),
                    changed.clone()
                )
                .await
            ),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(&redo(&c, "hooks.setHooksPath", p, snapshot(), changed).await),
            ErrorCode::UndoConflict
        );
        c.dispose().await;
    });
}

// --- cancellation -------------------------------------------------------------------------------

#[test]
fn handlers_pass_the_context_signal_to_every_port_call() {
    block(async {
        let token = CancellationToken::new();
        let c = unit_context(
            None,
            UnitOptions {
                cancel: Some(token.clone()),
            },
        )
        .await;
        c.write.working_tree.expect_call("stage").returns(DONE);
        prepared("stage", json!({ "paths": ["a.txt"] }))
            .execute(&c.ctx)
            .await
            .unwrap();
        let recorded = c.write.working_tree.calls_to("stage")[0]
            .call_options()
            .unwrap()
            .clone();
        assert!(!recorded.cancel.is_cancelled());
        token.cancel();
        assert!(recorded.cancel.is_cancelled());
        c.dispose().await;
    });
}

#[test]
fn reads_answer_cancelled_once_the_signal_aborted() {
    block(async {
        let token = CancellationToken::new();
        token.cancel();
        let c = unit_context(
            None,
            UnitOptions {
                cancel: Some(token),
            },
        )
        .await;
        assert_eq!(
            code(
                &prepared("branch.delete", json!({ "names": ["feature"] }))
                    .preconditions(&c.ctx)
                    .await
            ),
            ErrorCode::Cancelled
        );
        c.dispose().await;
    });
}
