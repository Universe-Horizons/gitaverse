//! The undo extension: the pure decision of the next undo step (journal, abort-if-in-progress,
//! abort-then-undo, bisect), and `RewriteUndoService` driving the executor and the journal
//! (port of `undo.test.ts`).
//!
//! TS drives the service with a fake executor and a fake journal answering canned results. The
//! Rust service holds the real `CommandExecutor` and `UndoJournal`; the tests register a test
//! `rewrite.abort` handler and append entries to a real journal. Entries appended this way
//! carry no snapshot, so the journal's own undo refuses them (`PreconditionFailed`): the tests
//! check that the service delegates to it, and the successful journal undo after an abort is
//! covered by the real-git tests (`tests/merge_int.rs`, `tests/rebase_int.rs`,
//! `tests/cherry_pick_int.rs`).

use std::sync::{Arc, Mutex};

use gitaverse_app_commands::undo_support::{JournalLine, read_identity, worktree_key};
use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CancellationClass, CommandCategory, CommandContext,
    CommandHandler, EntryStatus, JournalEntry, OperationKind, RecordedMessage, RefsTouched,
    Warning, WarningDetail,
};
use gitaverse_domain::{ChangeArea, Oid, RepositoryOperationState};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{DocumentStorePort, Pathspec};
use serde_json::{Value, json};

use crate::services::undo::{
    RewriteUndoDeps, RewriteUndoService, RewriteUndoStep, decide_rewrite_undo,
};
use crate::test_support::fake_repo::Shared;
use crate::test_support::{
    FakeRepo, Recorder, block, executor_with, expect_err, expect_ok, fake_error,
};
use crate::types::{AbortResult, SequencerParams};

fn entry(entry_type: &str, result: Value, status: EntryStatus) -> JournalEntry {
    JournalEntry {
        id: format!("op-{entry_type}"),
        at: 1,
        entry_type: entry_type.to_owned(),
        params: json!({}),
        description: RecordedMessage::new("k", entry_type),
        touches: vec![],
        snapshot: None,
        snapshot_commit: None,
        result,
        after: None,
        status,
    }
}

fn stopped_merge() -> JournalEntry {
    entry(
        "merge",
        json!({ "status": "stopped", "operation": "merge" }),
        EntryStatus::Done,
    )
}

fn stopped_rebase() -> JournalEntry {
    entry(
        "rebase",
        json!({ "status": "stopped", "operation": "rebase" }),
        EntryStatus::Done,
    )
}

fn done() -> JournalEntry {
    entry("commit", json!({}), EntryStatus::Done)
}

fn rebase_state() -> RepositoryOperationState {
    RepositoryOperationState::Rebase {
        interactive: false,
        onto: None,
        head_name: None,
        current: None,
        total: None,
    }
}

// --- decideRewriteUndo ---

#[test]
fn undoes_the_journal_when_nothing_is_in_progress() {
    let none = RepositoryOperationState::None;
    assert_eq!(decide_rewrite_undo(&none, None), RewriteUndoStep::Nothing);
    assert_eq!(
        decide_rewrite_undo(&none, Some(&done())),
        RewriteUndoStep::Undo { entry: done() }
    );
    assert_eq!(
        decide_rewrite_undo(&none, Some(&stopped_merge())),
        RewriteUndoStep::Undo {
            entry: stopped_merge()
        }
    );
}

#[test]
fn aborts_first_and_undoes_the_entry_when_it_started_the_operation() {
    let merge = RepositoryOperationState::Merge { heads: vec![] };
    assert_eq!(
        decide_rewrite_undo(&merge, Some(&stopped_merge())),
        RewriteUndoStep::AbortThenUndo {
            operation: OperationKind::Merge,
            entry: stopped_merge()
        }
    );
    let abort_merge = RewriteUndoStep::Abort {
        operation: OperationKind::Merge,
    };
    assert_eq!(
        decide_rewrite_undo(&merge, Some(&stopped_rebase())),
        abort_merge
    );
    assert_eq!(decide_rewrite_undo(&merge, Some(&done())), abort_merge);
    assert_eq!(decide_rewrite_undo(&merge, None), abort_merge);
    let a = Oid::parse(&"a".repeat(40)).unwrap();
    assert_eq!(
        decide_rewrite_undo(
            &RepositoryOperationState::Revert { head: a.clone() },
            Some(&entry(
                "revert",
                json!({ "status": "stopped", "operation": "revert" }),
                EntryStatus::Done
            ))
        ),
        RewriteUndoStep::Abort {
            operation: OperationKind::Revert
        }
    );
    assert!(matches!(
        decide_rewrite_undo(
            &RepositoryOperationState::CherryPick { head: a },
            Some(&entry(
                "cherryPick",
                json!({ "status": "stopped", "operation": "cherryPick" }),
                EntryStatus::Done
            ))
        ),
        RewriteUndoStep::AbortThenUndo { .. }
    ));
    assert!(matches!(
        decide_rewrite_undo(
            &rebase_state(),
            Some(&entry("rebase", Value::Null, EntryStatus::Done))
        ),
        RewriteUndoStep::Abort { .. }
    ));
    assert!(matches!(
        decide_rewrite_undo(
            &rebase_state(),
            Some(&entry(
                "rebase",
                json!({ "status": "completed" }),
                EntryStatus::Done
            ))
        ),
        RewriteUndoStep::Abort { .. }
    ));
}

#[test]
fn is_blocked_during_a_bisect() {
    assert_eq!(
        decide_rewrite_undo(&RepositoryOperationState::Bisect, Some(&done())),
        RewriteUndoStep::Blocked {
            operation: OperationKind::Bisect
        }
    );
}

// --- RewriteUndoService ---

/// A `rewrite.abort` handler that ends the operation on the model (warning `w1`), or fails.
struct TestAbort {
    shared: Arc<Shared>,
    fail: Option<ErrorCode>,
    runs: Arc<Mutex<Vec<Value>>>,
}

impl CommandHandler for TestAbort {
    type Params = SequencerParams;
    type Output = AbortResult;

    fn command_type(&self) -> &'static str {
        "rewrite.abort"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn describe(&self, _p: &SequencerParams) -> Message {
        Message::new("test.abort", "Abort")
    }

    fn touches(&self, _p: &SequencerParams) -> Vec<ChangeArea> {
        vec![]
    }

    fn refs_touched(&self, _p: &SequencerParams) -> RefsTouched {
        RefsTouched::Names(vec![])
    }

    fn discards_worktree(&self, _p: &SequencerParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a SequencerParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(vec![Warning::new(
            "w1",
            RecordedMessage::new("w", "w"),
        )])))
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        p: &'a SequencerParams,
    ) -> BoxFuture<'a, Result<AbortResult>> {
        self.runs
            .lock()
            .unwrap()
            .push(serde_json::to_value(p).unwrap());
        let out = self.fail.map_or_else(
            || {
                let mut m = self.shared.model();
                let aborted = OperationKind::of(&m.op).unwrap_or(OperationKind::Merge);
                m.op = RepositoryOperationState::None;
                Ok(AbortResult {
                    aborted,
                    head: m.head.oid.clone(),
                })
            },
            |code| Err(fake_error(code)),
        );
        Box::pin(std::future::ready(out))
    }
}

struct Setup {
    r: FakeRepo,
    rec: Recorder,
    runs: Arc<Mutex<Vec<Value>>>,
    svc: RewriteUndoService,
}

fn setup(entries: &[JournalEntry], fail: Option<ErrorCode>) -> Setup {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    let runs: Arc<Mutex<Vec<Value>>> = Arc::default();
    let rec = executor_with(vec![Arc::new(TestAbort {
        shared: Arc::clone(&r.shared),
        fail,
        runs: Arc::clone(&runs),
    }) as Arc<dyn AnyCommandHandler>]);
    let session = r.session();
    for e in entries {
        expect_ok(block(rec.journal.append(
            &session,
            e,
            &CallOptions::default(),
        )));
    }
    let svc = RewriteUndoService::new(RewriteUndoDeps {
        executor: Arc::clone(&rec.executor),
        journal: Arc::clone(&rec.journal),
    });
    Setup { r, rec, runs, svc }
}

fn none() -> CallOptions {
    CallOptions::default()
}

/// Marks the journal entry `id` undone by writing the `undone` line into the journal segment
/// (the journal API appends only `done` entries; its own undo needs a snapshot), then reloads
/// the journal.
fn mark_undone(s: &Setup, id: &str) {
    let session = s.r.session();
    let identity = expect_ok(block(read_identity(&*s.rec.fs, &session.info, &none())));
    let segment = format!(
        "undo-journal/{identity}/{}/0.jsonl",
        worktree_key(&session.info)
    );
    let line = serde_json::to_string(&JournalLine::Undone {
        id: id.to_owned(),
        at: 2,
    })
    .unwrap();
    expect_ok(block(s.rec.store.append_line(&segment, &line, &none())));
    let entries = expect_ok(block(s.rec.journal.load(&session, &none())));
    assert_eq!(
        entries.last().map(|e| (e.id.as_str(), e.status)),
        Some((id, EntryStatus::Undone))
    );
}

#[test]
fn next_reads_the_operation_and_the_newest_done_entry() {
    let s = setup(&[stopped_merge(), done()], None);
    mark_undone(&s, &done().id);
    s.r.m().op = RepositoryOperationState::Merge { heads: vec![] };
    assert_eq!(
        expect_ok(block(s.svc.next(&s.r.session(), &none()))),
        RewriteUndoStep::AbortThenUndo {
            operation: OperationKind::Merge,
            entry: stopped_merge()
        }
    );
    s.r.fail_next("discovery.operationState", fake_error(ErrorCode::Io));
    expect_err(block(s.svc.next(&s.r.session(), &none())), ErrorCode::Io);
}

#[test]
fn undo_without_an_operation_is_the_journal_undo() {
    let s = setup(&[done()], None);
    let session = s.r.session();
    let direct = block(s.rec.journal.undo(&session, &*s.rec.executor, &none()))
        .expect_err("the entry has no snapshot");
    let e = expect_err(block(s.svc.undo(&session, &none())), direct.code());
    assert_eq!(e.message().key, direct.message().key);
    assert!(s.runs.lock().unwrap().is_empty());
    let direct = block(s.rec.journal.redo(&session, &*s.rec.executor, &none()))
        .expect_err("nothing to redo");
    expect_err(block(s.svc.redo(&session, &none())), direct.code());
}

#[test]
fn nothing_to_undo_is_the_journal_not_found() {
    let s = setup(&[], None);
    expect_err(
        block(s.svc.undo(&s.r.session(), &none())),
        ErrorCode::NotFound,
    );
}

#[test]
fn aborts_an_operation_started_elsewhere_without_touching_the_journal() {
    let s = setup(&[done()], None);
    s.r.m().op = RepositoryOperationState::Rebase {
        interactive: true,
        onto: None,
        head_name: None,
        current: None,
        total: None,
    };
    let session = s.r.session();
    let u = expect_ok(block(s.svc.undo(&session, &none())));
    assert_eq!(u.aborted, Some(OperationKind::Rebase));
    assert_eq!(u.entry, None);
    assert_eq!(
        u.warnings
            .iter()
            .map(|w| w.code.as_str())
            .collect::<Vec<_>>(),
        ["w1"]
    );
    assert_eq!(*s.runs.lock().unwrap(), [json!({ "expect": "rebase" })]);
    let entries = expect_ok(block(s.rec.journal.load(&session, &none())));
    assert!(entries.iter().all(|e| e.status == EntryStatus::Done));
}

#[test]
fn aborts_and_then_undoes_the_entry_that_started_the_operation() {
    let s = setup(&[stopped_merge()], None);
    s.r.m().op = RepositoryOperationState::Merge { heads: vec![] };
    let u = expect_ok(block(s.svc.undo(&s.r.session(), &none())));
    assert_eq!(u.aborted, Some(OperationKind::Merge));
    assert_eq!(*s.runs.lock().unwrap(), [json!({ "expect": "merge" })]);
    assert_eq!(s.r.m().op, RepositoryOperationState::None);
    // The journal's undo of the entry ran after the abort (it refuses this snapshot-less entry,
    // see the module comment).
    assert_eq!(
        u.warnings.last().map(|w| w.code.as_str()),
        Some("rewrite.undoAfterAbort")
    );
}

#[test]
fn keeps_the_abort_and_warns_when_the_entry_cannot_be_undone_afterwards() {
    let s = setup(&[stopped_merge()], None);
    s.r.m().op = RepositoryOperationState::Merge { heads: vec![] };
    let u = expect_ok(block(s.svc.undo(&s.r.session(), &none())));
    assert_eq!(u.aborted, Some(OperationKind::Merge));
    assert_eq!(u.entry, None);
    let warnings: Vec<(String, Option<WarningDetail>)> = u
        .warnings
        .iter()
        .map(|w| {
            (
                w.code.clone(),
                w.details.as_ref().map(|d| d["code"].clone()),
            )
        })
        .collect();
    // TS answers `UndoConflict` from its fake journal; the real one refuses with
    // `PreconditionFailed` (no snapshot).
    assert_eq!(
        warnings,
        [
            ("w1".to_owned(), None),
            (
                "rewrite.undoAfterAbort".to_owned(),
                Some(WarningDetail::Text("PreconditionFailed".to_owned()))
            ),
        ]
    );
}

#[test]
fn returns_a_failed_abort_and_refuses_during_a_bisect() {
    let failing = setup(&[stopped_merge()], Some(ErrorCode::GitFailed));
    failing.r.m().op = RepositoryOperationState::Merge { heads: vec![] };
    expect_err(
        block(failing.svc.undo(&failing.r.session(), &none())),
        ErrorCode::GitFailed,
    );
    let b = setup(&[], None);
    b.r.m().op = RepositoryOperationState::Bisect;
    expect_err(
        block(b.svc.undo(&b.r.session(), &none())),
        ErrorCode::PreconditionFailed,
    );
    let broken = setup(&[], None);
    broken
        .r
        .fail_next("discovery.operationState", fake_error(ErrorCode::Io));
    expect_err(
        block(broken.svc.undo(&broken.r.session(), &none())),
        ErrorCode::Io,
    );
}
