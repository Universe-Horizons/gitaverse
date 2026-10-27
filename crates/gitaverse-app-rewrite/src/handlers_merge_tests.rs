//! The merge handlers (`merge`, `merge.fastForward`, `merge.squash`) on the in-memory model:
//! parameters, preconditions, the recorded outcome, and the undo/redo state machine (port of
//! `handlers-merge.test.ts`).

use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{CancellationClass, CommandCategory, CommandHandler, RefsTouched};
use gitaverse_domain::{
    ChangeArea, ConflictKind, Oid, RefName, RepositoryOperationState, Revspec, StatusCode,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    ConflictEntryType, FastForwardMode, MergeOptions, MergeOutcome, StopReason, StoppedOutcome,
};
use serde_json::json;

use crate::handlers::common::RewriteHandlerDeps;
use crate::handlers::merge::{FastForwardHandler, MergeHandler, SquashMergeHandler};
use crate::handlers::rewrite_handlers;
use crate::ports::RewritePorts;
use crate::test_support::fake_repo::Shared;
use crate::test_support::{
    FakeRepo, PortsBuilder, block, entry, expect_err, expect_ok, fake_error, fake_ports, snap,
    status_entry,
};
use crate::types::{
    ConflictSummary, FastForwardParams, MergeParams, RewriteHead, RewriteOperation, RewriteOutcome,
    RewriteRefChange, RewriteStatus, RewriteTarget, SquashMergeParams, StagedIndex,
};

fn deps(ports: Option<RewritePorts>) -> RewriteHandlerDeps {
    RewriteHandlerDeps {
        ports: ports.map(Into::into),
        ..RewriteHandlerDeps::default()
    }
}

fn merge_handler(ports: Option<RewritePorts>) -> MergeHandler {
    MergeHandler { deps: deps(ports) }
}

fn ff_handler(ports: Option<RewritePorts>) -> FastForwardHandler {
    FastForwardHandler { deps: deps(ports) }
}

fn squash_handler(ports: Option<RewritePorts>) -> SquashMergeHandler {
    SquashMergeHandler { deps: deps(ports) }
}

/// main: a ← b (HEAD); feature: a ← f.
fn diverged() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.commit("b", &["a"]);
    r.commit("f", &["a"]);
    r.move_head(&r.oid("b"));
    r.set_ref("refs/heads/feature", "f");
    r
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

type Seen = Arc<Mutex<Vec<MergeOptions>>>;

/// A merge port that applies `effect` to the model and answers its outcome.
fn merge_port(
    r: &FakeRepo,
    seen: &Seen,
    effect: impl Fn(&Shared, &MergeOptions) -> MergeOutcome + Send + Sync + 'static,
) -> RewritePorts {
    let shared = Arc::clone(&r.shared);
    let seen = Arc::clone(seen);
    PortsBuilder::default()
        .merge(move |o| {
            seen.lock().unwrap().push(o.clone());
            Ok(effect(&shared, o))
        })
        .build()
}

fn parse(h: &MergeHandler, v: &serde_json::Value) -> MergeParams {
    h.parse_params(v).unwrap()
}

fn head(r: Option<&str>, o: &str) -> RewriteHead {
    RewriteHead {
        ref_name: r.map(str::to_owned),
        oid: Some(o.to_owned()),
    }
}

// --- merge handler ---

#[test]
fn has_the_declared_shape_and_parameter_schema() {
    let h = merge_handler(None);
    assert_eq!(h.category(), CommandCategory::Rewrite);
    assert!(h.undoable());
    assert_eq!(h.cancellable(), CancellationClass::QueuedOnly);
    let p = parse(&h, &json!({ "source": "feature" }));
    assert_eq!(
        serde_json::to_value(&p).unwrap(),
        json!({ "source": "feature", "ff": "auto", "allowUnrelatedHistories": false, "noVerify": false })
    );
    assert!(h.parse_params(&json!({ "source": "-x" })).is_err());
    assert!(
        h.parse_params(&json!({ "source": "f", "message": "  " }))
            .is_err()
    );
    assert!(
        h.parse_params(&json!({ "source": "f", "ff": "sometimes" }))
            .is_err()
    );
    assert_eq!(h.describe(&p).fallback, "Merge feature");
    assert_eq!(
        h.touches(&p),
        [
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Worktree,
            ChangeArea::OpState
        ]
    );
    assert_eq!(h.refs_touched(&p), RefsTouched::Head);
    assert_eq!(h.discards_worktree(&p), None);
    assert!(
        rewrite_handlers()
            .iter()
            .any(|x| x.command_type() == "merge")
    );
}

#[test]
fn checks_the_worktree_a_born_head_and_the_source_before_running() {
    let h = merge_handler(None);
    let p = parse(&h, &json!({ "source": "feature" }));
    expect_err(
        block(h.preconditions(&FakeRepo::bare().ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h.preconditions(&FakeRepo::new().ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    let r = diverged();
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &p))).is_empty());
    let nope = MergeParams {
        source: "nope".to_owned(),
        ..p
    };
    expect_err(
        block(h.preconditions(&r.ctx(), &nope)),
        ErrorCode::UnknownRevision,
    );
}

#[test]
fn answers_unsupported_without_rewrite_ports() {
    let r = diverged();
    let h = merge_handler(None);
    let p = parse(&h, &json!({ "source": "feature" }));
    expect_err(block(h.execute(&r.ctx(), &p)), ErrorCode::Unsupported);
}

#[test]
fn records_a_merge_commit_outcome_and_passes_every_option_to_the_port() {
    let r = diverged();
    let mc = r.commit("mc", &["b", "f"]);
    let seen: Seen = Arc::default();
    let at = mc.clone();
    let ports = merge_port(&r, &seen, move |s, _| {
        s.model().move_head(&at);
        MergeOutcome::Merged {
            head: Some(oid(&at)),
        }
    });
    let h = merge_handler(Some(ports));
    let out = expect_ok(block(h.execute(
        &r.ctx(),
        &MergeParams {
            source: "feature".to_owned(),
            ff: FastForwardMode::No,
            message: Some("Msg".to_owned()),
            allow_unrelated_histories: true,
            no_verify: true,
        },
    )));
    assert_eq!(
        *seen.lock().unwrap(),
        [MergeOptions {
            source: Revspec::parse("feature").unwrap(),
            ff: FastForwardMode::No,
            squash: false,
            message: Some("Msg".to_owned()),
            allow_unrelated_histories: true,
            no_verify: true,
        }]
    );
    let b = r.oid("b");
    assert_eq!(
        out,
        RewriteOutcome {
            status: RewriteStatus::Merged,
            reason: None,
            operation: None,
            conflicts: vec![],
            autostash: None,
            pre: head(Some("refs/heads/main"), &b),
            post: head(Some("refs/heads/main"), &mc),
            target: RewriteTarget {
                ref_name: Some("refs/heads/main".to_owned()),
                before: b.clone(),
            },
            refs: vec![RewriteRefChange {
                ref_name: "refs/heads/main".to_owned(),
                before: Some(b.clone()),
                after: Some(mc.clone()),
            }],
            index_before: Some(r.tree_of(&b)),
            staged: None,
        }
    );
    // TS also checks that an `index` refresh was requested (`session.refreshes`): the Rust
    // scheduler takes the request into its queue, run by the executor's refresh (PARITY.md).
}

#[test]
fn records_a_stop_with_its_reason_operation_and_conflicts() {
    let r = diverged();
    let f = oid(&r.oid("f"));
    let b = oid(&r.oid("b"));
    let ports = merge_port(&r, &Arc::default(), move |s, _| {
        let mut m = s.model();
        m.op = RepositoryOperationState::Merge {
            heads: vec![f.clone()],
        };
        m.index = None;
        MergeOutcome::Stopped(StoppedOutcome {
            reason: StopReason::Conflicts,
            operation: m.op.clone(),
            conflicts: vec![entry("x.txt", ConflictEntryType::File)],
            head: Some(b.clone()),
        })
    });
    let out = expect_ok(block(
        merge_handler(Some(ports)).execute(&r.ctx(), &MergeParams::new("feature")),
    ));
    assert_eq!(out.status, RewriteStatus::Stopped);
    assert_eq!(out.reason, Some(StopReason::Conflicts));
    assert_eq!(out.operation, Some(RewriteOperation::Merge));
    assert_eq!(
        out.conflicts,
        [ConflictSummary {
            path: "x.txt".to_owned(),
            kind: ConflictKind::BothModified,
            entry_type: ConflictEntryType::File,
        }]
    );
    assert!(out.refs.is_empty());
}

#[test]
fn passes_port_errors_through_and_fails_when_the_state_cannot_be_read_before() {
    let r = diverged();
    let failing = PortsBuilder::default()
        .merge(|_| Err(fake_error(ErrorCode::NonFastForward)))
        .build();
    let p = MergeParams {
        ff: FastForwardMode::Only,
        ..MergeParams::new("feature")
    };
    let h = merge_handler(Some(failing));
    expect_err(block(h.execute(&r.ctx(), &p)), ErrorCode::NonFastForward);
    r.fail_next("refs.list", fake_error(ErrorCode::Io));
    expect_err(block(h.execute(&r.ctx(), &p)), ErrorCode::Io);
    r.fail_next("write-tree", fake_error(ErrorCode::Cancelled));
    expect_err(block(h.execute(&r.ctx(), &p)), ErrorCode::Cancelled);
}

// --- merge undo and redo ---

/// A finished merge outcome on the model: main moved from b to mc.
fn merged() -> (FakeRepo, RewriteOutcome) {
    let r = diverged();
    let mc = r.commit("mc", &["b", "f"]);
    let ports = merge_port(&r, &Arc::default(), move |s, _| {
        s.model().move_head(&mc);
        MergeOutcome::Merged {
            head: Some(oid(&mc)),
        }
    });
    let out = expect_ok(block(merge_handler(Some(ports)).execute(
        &r.ctx(),
        &MergeParams {
            ff: FastForwardMode::No,
            ..MergeParams::new("feature")
        },
    )));
    r.clear_calls();
    (r, out)
}

#[test]
fn undo_resets_the_branch_back_with_keep_redo_moves_it_forward_again() {
    let (r, out) = merged();
    let h = merge_handler(None);
    let p = MergeParams::new("feature");
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/main"), Some(r.oid("b")));
    assert_eq!(r.calls(), [format!("reset keep {}", r.oid("b"))]);
    r.clear_calls();
    assert_eq!(expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out))), out);
    assert_eq!(r.ref_oid("refs/heads/main"), Some(r.oid("mc")));
    assert_eq!(r.calls(), [format!("reset keep {}", r.oid("mc"))]);
}

#[test]
fn undo_refuses_undo_conflict_when_head_moved_or_switched_since_changing_nothing() {
    let (r, out) = merged();
    let h = merge_handler(None);
    let p = MergeParams::new("feature");
    r.commit("later", &["mc"]);
    r.move_head(&r.oid("later"));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.on_branch("feature", None);
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    assert!(r.calls().is_empty());
}

#[test]
fn redo_refuses_when_head_is_not_where_the_command_started() {
    let (r, out) = merged();
    let h = merge_handler(None);
    expect_err(
        block(h.redo(&r.ctx(), &MergeParams::new("feature"), &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}

#[test]
fn a_stopped_merge_no_op_when_aborted_reset_when_concluded_refused_otherwise() {
    let r = diverged();
    let h = merge_handler(None);
    let p = MergeParams::new("feature");
    let b = r.oid("b");
    let stopped = RewriteOutcome {
        status: RewriteStatus::Stopped,
        reason: Some(StopReason::Conflicts),
        operation: Some(RewriteOperation::Merge),
        conflicts: vec![],
        autostash: None,
        pre: head(Some("refs/heads/main"), &b),
        post: head(Some("refs/heads/main"), &b),
        target: RewriteTarget {
            ref_name: Some("refs/heads/main".to_owned()),
            before: b.clone(),
        },
        refs: vec![],
        index_before: None,
        staged: None,
    };
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &stopped)));
    assert!(r.calls().is_empty());
    // Concluded later: HEAD is a merge whose first parent is the old tip.
    r.commit("concluded", &["b", "f"]);
    r.move_head(&r.oid("concluded"));
    r.clear_calls();
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &stopped)));
    assert_eq!(r.ref_oid("refs/heads/main"), Some(b));
    // Not a conclusion: an ordinary commit on top.
    r.commit("other", &["b"]);
    r.move_head(&r.oid("other"));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &stopped)),
        ErrorCode::UndoConflict,
    );
    // On another branch.
    r.on_branch("feature", None);
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &stopped)),
        ErrorCode::UndoConflict,
    );
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &stopped)),
        ErrorCode::PreconditionFailed,
    );
}

#[test]
fn reads_back_a_staged_index_of_the_time_before_when_it_differs_from_its_commit() {
    let (r, out) = merged();
    let h = merge_handler(None);
    let e = "e".repeat(40);
    let staged = RewriteOutcome {
        index_before: Some(e.clone()),
        ..out
    };
    expect_ok(block(h.undo(
        &r.ctx(),
        &MergeParams::new("feature"),
        &snap(),
        &staged,
    )));
    assert_eq!(
        r.calls(),
        [
            format!("reset keep {}", r.oid("b")),
            format!("read-tree {e}")
        ]
    );
    assert_eq!(r.m().index.clone(), Some(e));
}

#[test]
fn undo_surfaces_a_refused_reset_local_changes_in_the_way() {
    let (r, out) = merged();
    r.fail_next("reset", fake_error(ErrorCode::WouldOverwrite));
    expect_err(
        block(merge_handler(None).undo(&r.ctx(), &MergeParams::new("feature"), &snap(), &out)),
        ErrorCode::WouldOverwrite,
    );
}

// --- fast-forward handler ---

/// main: a ← b (HEAD); behind: a.
fn behind() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.commit("b", &["a"]);
    r.move_head(&r.oid("b"));
    r.set_ref("refs/heads/behind", "a");
    r
}

fn ff(branch: Option<&str>, target: &str) -> FastForwardParams {
    FastForwardParams {
        branch: branch.map(str::to_owned),
        target: target.to_owned(),
    }
}

#[test]
fn declares_its_refs_and_validates_the_branch_name() {
    let h = ff_handler(None);
    assert_eq!(h.refs_touched(&ff(None, "main")), RefsTouched::Head);
    assert_eq!(
        h.refs_touched(&ff(Some("behind"), "main")),
        RefsTouched::Names(vec![RefName::parse("refs/heads/behind").unwrap()])
    );
    assert!(
        h.parse_params(&json!({ "branch": "-x", "target": "main" }))
            .is_err()
    );
    assert!(
        h.parse_params(&json!({ "branch": "refs/tags/x", "target": "main" }))
            .is_err()
    );
    assert_eq!(
        h.describe(&ff(None, "main")).fallback,
        "Fast-forward HEAD to main"
    );
    assert_eq!(
        h.describe(&ff(Some("refs/heads/x"), "main")).fallback,
        "Fast-forward x to main"
    );
}

#[test]
fn moves_another_branch_with_compare_and_swap_undo_and_redo_move_it_back_and_forth() {
    let r = behind();
    let h = ff_handler(Some(fake_ports()));
    let p = ff(Some("behind"), "main");
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &p))).is_empty());
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    assert_eq!(out.status, RewriteStatus::FastForward);
    assert_eq!(
        out.target,
        RewriteTarget {
            ref_name: Some("refs/heads/behind".to_owned()),
            before: r.oid("a"),
        }
    );
    assert_eq!(r.ref_oid("refs/heads/behind"), Some(r.oid("b")));
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/behind"), Some(r.oid("a")));
    expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/behind"), Some(r.oid("b")));
    r.set_ref("refs/heads/behind", "a");
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}

#[test]
fn is_up_to_date_when_the_branch_is_already_there() {
    let r = behind();
    let out = expect_ok(block(
        ff_handler(Some(fake_ports())).execute(&r.ctx(), &ff(Some("behind"), &r.oid("a"))),
    ));
    assert_eq!(out.status, RewriteStatus::UpToDate);
    assert!(out.refs.is_empty());
}

#[test]
fn uses_merge_ff_only_for_the_checked_out_branch() {
    let r = behind();
    r.on_branch("behind", None);
    let seen: Seen = Arc::default();
    let b = r.oid("b");
    let at = b.clone();
    let ports = merge_port(&r, &seen, move |s, _| {
        s.model().move_head(&at);
        MergeOutcome::FastForward {
            head: Some(oid(&at)),
        }
    });
    let h = ff_handler(Some(ports));
    expect_ok(block(h.preconditions(&r.ctx(), &ff(None, "main"))));
    let out = expect_ok(block(h.execute(&r.ctx(), &ff(None, "main"))));
    assert_eq!(
        *seen.lock().unwrap(),
        [MergeOptions::new(
            Revspec::parse(&b).unwrap(),
            FastForwardMode::Only
        )]
    );
    assert_eq!(out.post, head(Some("refs/heads/behind"), &b));
    expect_err(
        block(ff_handler(None).execute(&r.ctx(), &ff(None, "main"))),
        ErrorCode::Unsupported,
    );
}

#[test]
fn refuses_a_detached_head_a_missing_branch_another_worktree_and_a_divergence() {
    let r = behind();
    let h = ff_handler(Some(fake_ports()));
    expect_err(
        block(h.preconditions(&r.ctx(), &ff(Some("nope"), "main"))),
        ErrorCode::NotFound,
    );
    expect_err(
        block(h.execute(&r.ctx(), &ff(Some("nope"), "main"))),
        ErrorCode::NotFound,
    );
    r.m()
        .worktree_paths
        .insert("refs/heads/behind".to_owned(), "/elsewhere".to_owned());
    expect_err(
        block(h.preconditions(&r.ctx(), &ff(Some("behind"), "main"))),
        ErrorCode::PreconditionFailed,
    );
    r.m().worktree_paths.clear();
    r.commit("c", &["a"]);
    r.set_ref("refs/heads/side", "c");
    expect_err(
        block(h.preconditions(&r.ctx(), &ff(Some("side"), "main"))),
        ErrorCode::NonFastForward,
    );
    expect_err(
        block(h.preconditions(&r.ctx(), &ff(Some("side"), "zzz"))),
        ErrorCode::UnknownRevision,
    );
    r.detach("a");
    expect_err(
        block(h.preconditions(&r.ctx(), &ff(None, "main"))),
        ErrorCode::DetachedHead,
    );
    let bare = FakeRepo::bare();
    bare.commit("a", &[]);
    expect_err(
        block(h.preconditions(&bare.ctx(), &ff(None, "main"))),
        ErrorCode::PreconditionFailed,
    );
}

#[test]
fn reports_stale_when_the_branch_moved_between_the_check_and_the_update() {
    let r = behind();
    let h = ff_handler(Some(fake_ports()));
    r.fail_next("update-ref", fake_error(ErrorCode::PreconditionFailed));
    expect_err(
        block(h.execute(&r.ctx(), &ff(Some("behind"), "main"))),
        ErrorCode::Stale,
    );
    r.fail_next("update-ref", fake_error(ErrorCode::Io));
    expect_err(
        block(h.execute(&r.ctx(), &ff(Some("behind"), "main"))),
        ErrorCode::Io,
    );
}

// --- squash merge handler ---

fn squashed() -> (FakeRepo, RewriteOutcome, RewritePorts) {
    let r = diverged();
    let staged = "f".repeat(40);
    let b = oid(&r.oid("b"));
    let shared = Arc::clone(&r.shared);
    let ports = PortsBuilder::default()
        .merge(move |o| {
            assert!(o.squash);
            let mut m = shared.model();
            m.index = Some(staged.clone());
            m.status = vec![
                status_entry("f.txt", StatusCode::Added, StatusCode::Unmodified),
                status_entry("b.txt", StatusCode::Modified, StatusCode::Unmodified),
            ];
            Ok(MergeOutcome::Squashed {
                head: Some(b.clone()),
            })
        })
        .build();
    let out = expect_ok(block(squash_handler(Some(ports.clone())).execute(
        &r.ctx(),
        &SquashMergeParams {
            source: "feature".to_owned(),
            allow_unrelated_histories: false,
        },
    )));
    r.clear_calls();
    (r, out, ports)
}

fn squash_params(h: &SquashMergeHandler) -> SquashMergeParams {
    h.parse_params(&json!({ "source": "feature" })).unwrap()
}

#[test]
fn records_the_index_it_left_undo_puts_index_and_files_back() {
    let (r, out, _) = squashed();
    assert_eq!(out.status, RewriteStatus::Squashed);
    assert_eq!(
        out.staged,
        Some(StagedIndex {
            index: Some("f".repeat(40))
        })
    );
    let h = squash_handler(None);
    let p = squash_params(&h);
    assert_eq!(
        h.touches(&p),
        [
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Worktree,
            ChangeArea::OpState
        ]
    );
    // After reading the old index back, f.txt is untracked and b.txt modified.
    {
        let mut m = r.m();
        let orig = m.status.clone();
        m.status_script.push_back(orig);
        m.status_script.push_back(vec![
            status_entry("f.txt", StatusCode::Untracked, StatusCode::Untracked),
            status_entry("b.txt", StatusCode::Unmodified, StatusCode::Modified),
        ]);
    }
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(
        r.calls(),
        [
            format!("read-tree --reset {}", r.tree_of(&r.oid("b"))),
            "discard b.txt".to_owned(),
            "clean f.txt".to_owned(),
        ]
    );
}

#[test]
fn undo_refuses_when_the_index_changed_or_a_file_was_edited_afterwards() {
    let (r, out, _) = squashed();
    let h = squash_handler(None);
    let p = squash_params(&h);
    r.m().index = Some("1".repeat(40));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    {
        let mut m = r.m();
        m.index = Some("f".repeat(40));
        m.status = vec![status_entry(
            "b.txt",
            StatusCode::Modified,
            StatusCode::Modified,
        )];
    }
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.move_head(&r.oid("a"));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}

#[test]
fn undo_with_nothing_staged_any_more_is_a_no_op_with_unmerged_paths_it_skips_the_index_check() {
    let (r, out, _) = squashed();
    let h = squash_handler(None);
    let p = squash_params(&h);
    r.m().status = vec![];
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert!(r.calls().is_empty());
    let conflicted = RewriteOutcome {
        status: RewriteStatus::Stopped,
        staged: Some(StagedIndex { index: None }),
        ..out
    };
    {
        let mut m = r.m();
        let mut x = status_entry("x", StatusCode::Unmerged, StatusCode::Unmerged);
        x.conflict = Some(ConflictKind::BothModified);
        m.status = vec![x];
        m.index = None;
    }
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &conflicted)));
    assert_eq!(
        r.calls()[0],
        format!("read-tree --reset {}", r.tree_of(&r.oid("b")))
    );
}

#[test]
fn redo_stages_again_from_the_same_state_refuses_another_head_or_index() {
    let (r, out, ports) = squashed();
    let h = squash_handler(Some(ports));
    let p = squash_params(&h);
    r.m().index = Some("1".repeat(40));
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.m().index = out.index_before.clone();
    let again = expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(again.status, RewriteStatus::Squashed);
    r.move_head(&r.oid("a"));
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}

#[test]
fn checks_preconditions_like_merge() {
    let h = squash_handler(None);
    let p = squash_params(&h);
    assert_eq!(h.describe(&p).fallback, "Squash merge feature");
    expect_err(
        block(h.preconditions(&FakeRepo::new().ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h.preconditions(&FakeRepo::bare().ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    expect_ok(block(h.preconditions(&diverged().ctx(), &p)));
    let x = SquashMergeParams {
        source: "x".to_owned(),
        ..p.clone()
    };
    expect_err(
        block(h.preconditions(&diverged().ctx(), &x)),
        ErrorCode::UnknownRevision,
    );
    expect_err(
        block(h.execute(&diverged().ctx(), &p)),
        ErrorCode::Unsupported,
    );
}
