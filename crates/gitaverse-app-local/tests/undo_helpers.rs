//! Port of `local/undo-helpers.test.ts`: the undo building blocks (stash list rewriting with
//! minimal drops, bottom-up stores and a failure report; worktree restoration: which files come
//! from the backup, the index or are deleted; backup checks and HEAD compare-and-swap).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_app_local::local_internal::{
    ExpectedHead, StashSlot, check_backup, expect_head, expect_ref, expect_snapshot_head,
    move_head_commit, restore_index, restore_worktree, rewrite_stash_list,
};
use gitaverse_application_testing::local::{DONE, UnitContext, UnitOptions, unit_context};
use gitaverse_domain::{
    ConflictKind, HeadKind, HeadState, Oid, RepoRelativePath, RepositoryOperationState, Revspec,
    StashRef, StatusCode, StatusEntry, StatusModes, UntrackedMode, WorkingTreeStatus,
};
use gitaverse_kernel::{AppError, CallOptions, DetailValue, ErrorCode};
use gitaverse_ports::{
    ExpectedOld, PathSides, Pathspec, ReadTreeOptions, StatusPort, UpdatableRef,
};
use support::{
    FixedStatus, StashesOverride, block, branch_head, code, error, o, snapshot, stash_entry,
    warning,
};

async fn with_stashes(list: Vec<StashRef>) -> UnitContext {
    let mut c = unit_context(None, UnitOptions::default()).await;
    let inner = Arc::clone(&c.ctx.engine.refs);
    c.ctx.engine.refs = StashesOverride::wrap(inner, move || list.clone());
    c
}

fn slot(c: &str, message: &str) -> StashSlot {
    StashSlot {
        oid: c.repeat(40),
        message: message.to_owned(),
    }
}

fn drops(c: &UnitContext) -> Vec<u32> {
    c.write
        .stash
        .calls_to("drop")
        .iter()
        .map(|a| *a.get::<u32>(1).unwrap())
        .collect()
}

fn stores(c: &UnitContext) -> Vec<(Oid, String)> {
    c.write
        .stash
        .calls_to("store")
        .iter()
        .map(|a| {
            (
                a.get::<Oid>(1).unwrap().clone(),
                a.get::<String>(2).unwrap().clone(),
            )
        })
        .collect()
}

// rewriteStashList

#[test]
fn drops_only_above_the_common_tail_and_stores_the_missing_entries_bottom_up() {
    block(async {
        let c = with_stashes(vec![
            stash_entry(0, "3"),
            stash_entry(1, "2"),
            stash_entry(2, "1"),
        ])
        .await;
        c.write.stash.expect_call("drop").returns(DONE).persist();
        c.write.stash.expect_call("store").returns(DONE).persist();
        rewrite_stash_list(
            &c.ctx,
            &[
                slot("3", "m3"),
                slot("9", "m9"),
                slot("2", "m2"),
                slot("1", "m1"),
            ],
        )
        .await
        .unwrap();
        assert_eq!(drops(&c), [0]);
        assert_eq!(
            stores(&c),
            [(o("9"), "m9".to_owned()), (o("3"), "m3".to_owned())]
        );
        c.dispose().await;
    });
}

#[test]
fn treats_an_entry_with_the_same_commit_but_another_message_as_different_rename_undo() {
    block(async {
        let c = with_stashes(vec![
            stash_entry(0, "3"),
            stash_entry(1, "2"),
            stash_entry(2, "1"),
        ])
        .await;
        c.write.stash.expect_call("drop").returns(DONE).persist();
        c.write.stash.expect_call("store").returns(DONE).persist();
        rewrite_stash_list(
            &c.ctx,
            &[slot("3", "m3"), slot("2", "renamed"), slot("1", "m1")],
        )
        .await
        .unwrap();
        assert_eq!(drops(&c), [0, 0]);
        assert_eq!(
            stores(&c),
            [(o("2"), "renamed".to_owned()), (o("3"), "m3".to_owned())]
        );
        c.dispose().await;
    });
}

#[test]
fn does_nothing_when_the_list_already_matches() {
    block(async {
        let c = with_stashes(vec![stash_entry(0, "1")]).await;
        rewrite_stash_list(&c.ctx, &[slot("1", "m1")])
            .await
            .unwrap();
        assert!(c.write.stash.calls().is_empty());
        c.dispose().await;
    });
}

#[test]
fn reports_the_entries_still_to_store_when_a_store_fails() {
    block(async {
        let c = with_stashes(Vec::new()).await;
        c.write.stash.expect_call("store").returns(DONE);
        c.write
            .stash
            .expect_call("store")
            .returns(Err::<(), AppError>(error(ErrorCode::GitFailed)));
        let e = rewrite_stash_list(&c.ctx, &[slot("1", "a"), slot("2", "b"), slot("3", "c")])
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Io);
        assert_eq!(
            e.details().get("missing"),
            Some(&DetailValue::List(vec![
                DetailValue::from("1".repeat(40)),
                DetailValue::from("2".repeat(40)),
            ]))
        );
        c.dispose().await;
    });
}

#[test]
fn propagates_a_failing_drop_and_a_malformed_object_id() {
    block(async {
        let c = with_stashes(vec![stash_entry(0, "1")]).await;
        c.write
            .stash
            .expect_call("drop")
            .returns(Err::<(), AppError>(error(ErrorCode::NotFound)));
        assert_eq!(
            code(&rewrite_stash_list(&c.ctx, &[]).await),
            ErrorCode::NotFound
        );
        let d = with_stashes(Vec::new()).await;
        let bad = StashSlot {
            oid: "not-an-oid".to_owned(),
            message: "x".to_owned(),
        };
        assert_eq!(
            code(&rewrite_stash_list(&d.ctx, &[bad]).await),
            ErrorCode::InvalidArgument
        );
        c.dispose().await;
        d.dispose().await;
    });
}

// restoreWorktree

fn st(path: &str, index: StatusCode, worktree: StatusCode) -> StatusEntry {
    StatusEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        orig_path: None,
        index,
        worktree,
        submodule: None,
        modes: StatusModes {
            head: "100644".to_owned(),
            index: "100644".to_owned(),
            worktree: "100644".to_owned(),
        },
        conflict: None,
        path_lossy: false,
    }
}

async fn with_status(entries: Vec<StatusEntry>) -> UnitContext {
    let mut c = unit_context(None, UnitOptions::default()).await;
    c.ctx.engine.status = Arc::new(FixedStatus(WorkingTreeStatus {
        head: HeadState {
            kind: HeadKind::Unborn,
            ref_name: None,
            oid: None,
        },
        upstream: None,
        entries,
        stash_count: None,
        operation: RepositoryOperationState::None,
        untracked_mode: UntrackedMode::All,
        truncated: false,
    })) as Arc<dyn StatusPort>;
    c
}

fn specs(paths: &[&str]) -> Vec<Pathspec> {
    paths.iter().map(|p| Pathspec::new(*p)).collect()
}

fn dot() -> Vec<Pathspec> {
    vec![Pathspec::new(".")]
}

const WORKTREE_ONLY: PathSides = PathSides {
    staged: false,
    worktree: true,
};

#[test]
fn restores_backed_up_files_from_the_backup_others_from_the_index_and_deletes_new_untracked_files()
{
    block(async {
        let mut sub = st("sub", StatusCode::Unmodified, StatusCode::Modified);
        sub.modes = StatusModes {
            head: "160000".to_owned(),
            index: "160000".to_owned(),
            worktree: "160000".to_owned(),
        };
        let mut conflicted = st("conflicted.txt", StatusCode::Unmerged, StatusCode::Unmerged);
        conflicted.conflict = Some(ConflictKind::BothModified);
        let c = with_status(vec![
            st("backed.txt", StatusCode::Unmodified, StatusCode::Modified),
            st("changed.txt", StatusCode::Unmodified, StatusCode::Modified),
            st("deleted.txt", StatusCode::Unmodified, StatusCode::Deleted),
            st("new.txt", StatusCode::Untracked, StatusCode::Untracked),
            sub,
            conflicted,
        ])
        .await;
        c.write.working_tree.expect_call("discard").returns(DONE);
        c.write
            .working_tree
            .expect_call("clean")
            .returns(Ok::<Vec<RepoRelativePath>, AppError>(Vec::new()));
        c.write.working_tree.expect_call("restore").returns(DONE);
        let mut snap = snapshot();
        snap.backup = Some(o("e"));
        snap.backup_paths = vec!["backed.txt".to_owned(), "gone.txt".to_owned()];
        restore_worktree(&c.ctx, &snap, &dot()).await.unwrap();
        let discard = &c.write.working_tree.calls_to("discard")[0];
        assert_eq!(
            discard.get::<Vec<Pathspec>>(1).unwrap(),
            &specs(&["changed.txt", "deleted.txt"])
        );
        assert_eq!(discard.get::<PathSides>(2).unwrap(), &WORKTREE_ONLY);
        let clean = &c.write.working_tree.calls_to("clean")[0];
        assert_eq!(
            clean.get::<Option<Vec<Pathspec>>>(1).unwrap(),
            &Some(specs(&["new.txt"]))
        );
        let restore = &c.write.working_tree.calls_to("restore")[0];
        assert_eq!(restore.get::<Revspec>(1).unwrap().as_str(), "e".repeat(40));
        assert_eq!(
            restore.get::<Vec<Pathspec>>(2).unwrap(),
            &specs(&["backed.txt", "gone.txt"])
        );
        assert_eq!(restore.get::<PathSides>(3).unwrap(), &WORKTREE_ONLY);
        c.dispose().await;
    });
}

#[test]
fn does_nothing_for_a_clean_scope_an_empty_scope_or_a_bare_repository() {
    block(async {
        let c = with_status(Vec::new()).await;
        restore_worktree(&c.ctx, &snapshot(), &dot()).await.unwrap();
        restore_worktree(&c.ctx, &snapshot(), &[]).await.unwrap();
        assert!(c.write.working_tree.calls().is_empty());
        c.dispose().await;
    });
}

#[test]
fn propagates_port_failures() {
    block(async {
        let fail = || Err::<(), AppError>(error(ErrorCode::Io));
        let c = with_status(vec![
            st("a", StatusCode::Unmodified, StatusCode::Modified),
            st("n", StatusCode::Untracked, StatusCode::Untracked),
        ])
        .await;
        c.write.working_tree.expect_call("discard").returns(fail());
        assert_eq!(
            code(&restore_worktree(&c.ctx, &snapshot(), &dot()).await),
            ErrorCode::Io
        );
        c.write.working_tree.expect_call("discard").returns(DONE);
        c.write
            .working_tree
            .expect_call("clean")
            .returns(Err::<Vec<RepoRelativePath>, AppError>(error(ErrorCode::Io)));
        assert_eq!(
            code(&restore_worktree(&c.ctx, &snapshot(), &dot()).await),
            ErrorCode::Io
        );
        c.write.working_tree.expect_call("discard").returns(DONE);
        c.write
            .working_tree
            .expect_call("clean")
            .returns(Ok::<Vec<RepoRelativePath>, AppError>(Vec::new()));
        c.write.working_tree.expect_call("restore").returns(fail());
        let mut snap = snapshot();
        snap.backup = Some(o("e"));
        snap.backup_paths = vec!["x".to_owned()];
        assert_eq!(
            code(&restore_worktree(&c.ctx, &snap, &dot()).await),
            ErrorCode::Io
        );
        c.dispose().await;
    });
}

// checks

#[test]
fn check_backup_refuses_snapshots_whose_backup_was_skipped() {
    check_backup(&snapshot()).unwrap();
    let mut snap = snapshot();
    snap.warnings = vec![warning("undo.backupTooLarge")];
    assert_eq!(code(&check_backup(&snap)), ErrorCode::PreconditionFailed);
}

#[test]
fn expect_head_expect_snapshot_head_expect_ref_compare_and_swap_against_the_scenario() {
    block(async {
        let c = unit_context(None, UnitOptions::default()).await;
        let head = c
            .ctx
            .engine
            .discovery
            .head(c.ctx.info(), &CallOptions::default())
            .await
            .unwrap();
        let oid = head.oid.as_ref().unwrap().as_str().to_owned();
        let branch = head.ref_name.as_ref().map(|r| r.as_str().to_owned());
        expect_head(
            &c.ctx,
            &ExpectedHead {
                ref_name: branch.clone(),
                oid: oid.clone(),
            },
        )
        .await
        .unwrap();
        let detached = ExpectedHead {
            ref_name: None,
            oid: oid.clone(),
        };
        assert_eq!(
            code(&expect_head(&c.ctx, &detached).await),
            ErrorCode::UndoConflict
        );
        let moved = ExpectedHead {
            ref_name: branch,
            oid: "0".repeat(40),
        };
        assert_eq!(
            code(&expect_head(&c.ctx, &moved).await),
            ErrorCode::UndoConflict
        );
        let mut snap = snapshot();
        snap.head = head.clone();
        expect_snapshot_head(&c.ctx, &snap).await.unwrap();
        snap.head = HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: head.oid.clone(),
        };
        assert_eq!(
            code(&expect_snapshot_head(&c.ctx, &snap).await),
            ErrorCode::UndoConflict
        );
        expect_ref(&c.ctx, "refs/heads/nope", None).await.unwrap();
        assert_eq!(
            code(&expect_ref(&c.ctx, "refs/heads/main", None).await),
            ErrorCode::UndoConflict
        );
        assert_eq!(
            code(&expect_ref(&c.ctx, "bad name", None).await),
            ErrorCode::InvalidArgument
        );
        c.dispose().await;
    });
}

#[test]
fn move_head_commit_updates_the_branch_or_head_with_compare_and_swap() {
    block(async {
        let c = unit_context(None, UnitOptions::default()).await;
        c.write.ref_update.expect_call("update").returns(DONE);
        c.write
            .ref_update
            .expect_call("update")
            .returns(Err::<(), AppError>(error(ErrorCode::PreconditionFailed)));
        move_head_commit(
            &c.ctx,
            &branch_head("refs/heads/main", None),
            &o("1"),
            &o("2"),
            "r",
        )
        .await
        .unwrap();
        let detached = HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(o("1")),
        };
        assert_eq!(
            code(&move_head_commit(&c.ctx, &detached, &o("1"), &o("2"), "r").await),
            ErrorCode::UndoConflict
        );
        let calls: Vec<(String, Oid, ExpectedOld)> = c
            .write
            .ref_update
            .calls_to("update")
            .iter()
            .map(|a| {
                (
                    a.get::<UpdatableRef>(1).unwrap().as_str().to_owned(),
                    a.get::<Oid>(2).unwrap().clone(),
                    a.get::<ExpectedOld>(3).unwrap().clone(),
                )
            })
            .collect();
        assert_eq!(
            calls,
            [
                (
                    "refs/heads/main".to_owned(),
                    o("2"),
                    ExpectedOld::Oid(o("1"))
                ),
                ("HEAD".to_owned(), o("2"), ExpectedOld::Oid(o("1"))),
            ]
        );
        c.dispose().await;
    });
}

#[test]
fn restore_index_reads_the_captured_tree_only() {
    block(async {
        let c = unit_context(None, UnitOptions::default()).await;
        restore_index(&c.ctx, &snapshot()).await.unwrap();
        c.write.ref_update.expect_call("read_tree").returns(DONE);
        let mut snap = snapshot();
        snap.index_captured = true;
        snap.index_tree = Some(o("7"));
        restore_index(&c.ctx, &snap).await.unwrap();
        let read = &c.write.ref_update.calls_to("read_tree")[0];
        assert_eq!(read.get::<Revspec>(1).unwrap().as_str(), "7".repeat(40));
        assert_eq!(
            read.get::<ReadTreeOptions>(2).unwrap(),
            &ReadTreeOptions {
                reset: true,
                index_file: None
            }
        );
        c.dispose().await;
    });
}
