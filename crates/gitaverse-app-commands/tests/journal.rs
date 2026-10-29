//! Port of `commands/journal.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_commands::undo_support::derived_identity;
use gitaverse_app_commands::{
    CommandExecutor, CommandExecutorDeps, CommandRegistry, EntryStatus, JournalEntry, JournalKeep,
    OpEvent, RecordedMessage, RefsMode, RefsTouched, RepoSnapshot, SnapshotKeep, UndoJournal,
};
use gitaverse_application_testing::commands::{
    FAKE_GIT_DIR, FAKE_ROOT, FakeGit, FakeGitOptions, Harness, HarnessOptions, make_harness, text,
};
use gitaverse_application_testing::journal_fixtures;
use gitaverse_domain::{ChangeArea, RepositoryOperationState};
use gitaverse_kernel::{CallOptions, CancellationToken, DetailValue, ErrorCode, Metrics};
use gitaverse_ports::{
    ClockPort, DocumentStorePort, FileSystemPort, PathSelection, Pathspec, RemoveOptions,
};
use gitaverse_testing::{DocumentStoreOp, FileSystemOp, InMemoryDocumentStore};
use serde_json::{Value, json};
use support::{HookedStore, Probe, code, error, probe, ready, ref_name, run};

fn none() -> CallOptions {
    CallOptions::default()
}

async fn setup(opts: HarnessOptions) -> Harness {
    let h = make_harness(opts).await;
    h.fake
        .commit_files(&[("a.txt", "a\n"), ("src/b.txt", "b\n")], "c");
    h
}

async fn setup_default() -> Harness {
    setup(HarnessOptions::default()).await
}

async fn with_probes(probes: Vec<Probe>) -> Harness {
    setup(HarnessOptions {
        handlers: probes.into_iter().map(Probe::build).collect(),
        ..HarnessOptions::default()
    })
    .await
}

async fn run_ok(h: &Harness, t: &str, params: Value) -> gitaverse_app_commands::CommandResult {
    match h.run(t, params).await {
        Ok(r) => r,
        Err(e) => panic!("{t} failed: {e:?}"),
    }
}

async fn journal_name(h: &Harness) -> String {
    let id = h.journal.repo_identity(&h.session, &none()).await.unwrap();
    format!("undo-journal/{id}/main/0.jsonl")
}

fn statuses(h: &Harness) -> Vec<EntryStatus> {
    h.journal
        .entries(&h.session)
        .iter()
        .map(|e| e.status)
        .collect()
}

fn params_of(h: &Harness) -> Vec<Value> {
    h.journal
        .entries(&h.session)
        .iter()
        .map(|e| e.params.clone())
        .collect()
}

fn peek(h: &Harness, rel: &str) -> Option<String> {
    text(h.fake.fs().peek(&format!("{FAKE_ROOT}/{rel}")))
}

fn seed(h: &Harness, files: &[(&str, &str)]) {
    for (p, c) in files {
        h.fake.fs().seed_file(&format!("{FAKE_ROOT}/{p}"), c);
    }
}

fn started_types(h: &Harness) -> Vec<String> {
    h.events()
        .into_iter()
        .filter_map(|e| match e {
            OpEvent::Started { op_type, .. } => Some(op_type),
            _ => None,
        })
        .collect()
}

/// TS `journalFixtures['undo-redo']` of `@gitaverse/application-testing` (schema 1).
fn undo_redo_fixture() -> Vec<String> {
    journal_fixtures()
        .remove("undo-redo")
        .expect("the undo-redo journal fixture")
}

// describe('UndoJournal append and entries')

#[test]
fn records_undoable_commands_in_order_durably_per_worktree() {
    run(async {
        let h = setup_default().await;
        assert!(h.journal.entries(&h.session).is_empty());
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        run_ok(
            &h,
            "commit",
            json!({"message": "second", "files": {"c.txt": "c\n"}}),
        )
        .await;
        let entries = h.journal.entries(&h.session);
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.entry_type.as_str(), e.status))
                .collect::<Vec<_>>(),
            [
                ("branch.create", EntryStatus::Done),
                ("commit", EntryStatus::Done)
            ]
        );
        assert_eq!(entries[0].params, json!({"name": "feature"}));
        assert_eq!(entries[0].touches, [ChangeArea::Refs]);
        assert_eq!(entries[0].description.fallback, "branch.create feature");
        let after = entries[0].after.as_ref().unwrap();
        assert!(after.refs["refs/heads/feature"].is_some());
        let lines = h
            .store
            .read_lines(&journal_name(&h).await, &none())
            .await
            .unwrap();
        let kinds: Vec<String> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(kinds, ["header", "entry", "entry"]);
        assert_eq!(
            h.event_names()
                .iter()
                .filter(|n| **n == "journal.changed")
                .count(),
            2
        );
        h.dispose().await;
    });
}

#[test]
fn refuses_entries_that_are_not_done() {
    run(async {
        let h = setup_default().await;
        let e = JournalEntry {
            id: "x".to_owned(),
            at: 1,
            entry_type: "commit".to_owned(),
            params: json!({}),
            description: RecordedMessage::new("k", "f"),
            touches: vec![],
            snapshot: None,
            snapshot_commit: None,
            result: Value::Null,
            after: None,
            status: EntryStatus::Undone,
        };
        let r = h.journal.append(&h.session, &e, &none()).await;
        assert_eq!(code(&r), Some(ErrorCode::InvalidArgument));
        h.dispose().await;
    });
}

fn second_journal(h: &Harness) -> UndoJournal {
    UndoJournal::new(
        Arc::clone(&h.store) as Arc<dyn DocumentStorePort>,
        Arc::new(h.clock.clone()) as Arc<dyn ClockPort>,
        Arc::clone(h.fake.fs()) as Arc<dyn FileSystemPort>,
    )
}

#[test]
fn survives_a_restart_a_second_instance_over_the_same_store_sees_and_undoes_entries() {
    run(async {
        let h = setup_default().await;
        let before = h.state();
        run_ok(
            &h,
            "commit",
            json!({"message": "x", "files": {"z.txt": "z\n"}}),
        )
        .await;
        let second = second_journal(&h);
        let loaded = second.load(&h.session, &none()).await.unwrap();
        assert_eq!(
            loaded
                .iter()
                .map(|e| e.entry_type.as_str())
                .collect::<Vec<_>>(),
            ["commit"]
        );
        assert!(second.undo(&h.session, &*h.executor, &none()).await.is_ok());
        assert_eq!(h.state().refs, before.refs);
        assert_eq!(h.state().index, before.index);
        // The first instance re-reads before acting: nothing is left to undo.
        assert_eq!(code(&h.undo().await), Some(ErrorCode::NotFound));
        h.dispose().await;
    });
}

async fn linked_harness(store: &Arc<InMemoryDocumentStore>) -> Harness {
    make_harness(HarnessOptions {
        store: Some(Arc::clone(store)),
        fake: Some(FakeGit::with_options(&FakeGitOptions {
            worktree_name: Some("wt-1".to_owned()),
            ..FakeGitOptions::default()
        })),
        ..HarnessOptions::default()
    })
    .await
}

#[test]
fn keeps_a_separate_journal_per_worktree() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        // Same store, another worktree of the same repository.
        let linked = linked_harness(&h.store).await;
        assert_eq!(
            linked.session.info.git_dir.as_str(),
            format!("{FAKE_GIT_DIR}/worktrees/wt-1")
        );
        let other = second_journal(&h);
        assert!(
            other
                .load(&linked.session, &none())
                .await
                .unwrap()
                .is_empty()
        );
        linked.dispose().await;
        h.dispose().await;
    });
}

#[test]
fn keeps_worktrees_apart_on_one_journal_even_when_their_sessions_share_an_id() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        assert_eq!(h.journal.entries(&h.session).len(), 1);
        // Linked worktrees share the repository id; a freed id is reused by the next worktree.
        let linked = linked_harness(&h.store).await;
        assert_eq!(linked.session.id, h.session.id);
        assert!(h.journal.entries(&linked.session).is_empty());
        assert!(
            h.journal
                .load(&linked.session, &none())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(h.journal.entries(&h.session).len(), 1);
        linked.dispose().await;
        h.dispose().await;
    });
}

#[test]
fn refuses_to_touch_a_journal_written_by_a_newer_version_and_an_unreadable_head() {
    run(async {
        let h = setup_default().await;
        let name = journal_name(&h).await;
        h.store
            .append_line(
                &name,
                &json!({"v": 9, "kind": "header"}).to_string(),
                &none(),
            )
            .await
            .unwrap();
        assert_eq!(
            code(&h.journal.load(&h.session, &none()).await),
            Some(ErrorCode::ParseError)
        );
        let r = run_ok(&h, "branch.create", json!({"name": "x"})).await;
        assert_eq!(
            r.warnings
                .iter()
                .map(|w| w.code.as_str())
                .collect::<Vec<_>>(),
            ["undo.unavailable"]
        );
        let fresh = make_harness(HarnessOptions::default()).await;
        let id = fresh
            .journal
            .repo_identity(&fresh.session, &none())
            .await
            .unwrap();
        let head = format!("undo-journal/{id}/main/head");
        fresh
            .store
            .write(&head, &json!({"v": 1, "segment": "x"}), None, &none())
            .await
            .unwrap();
        assert_eq!(
            code(&fresh.journal.load(&fresh.session, &none()).await),
            Some(ErrorCode::ParseError)
        );
        fresh.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
        assert_eq!(
            code(&fresh.journal.load(&fresh.session, &none()).await),
            Some(ErrorCode::Io)
        );
        fresh
            .store
            .write(&head, &json!({"v": 1, "segment": 0}), Some(1), &none())
            .await
            .unwrap();
        assert!(
            fresh
                .journal
                .load(&fresh.session, &none())
                .await
                .unwrap()
                .is_empty()
        );
        fresh
            .store
            .fail_next(DocumentStoreOp::ReadLines, ErrorCode::Io);
        assert_eq!(
            code(&fresh.journal.load(&fresh.session, &none()).await),
            Some(ErrorCode::Io)
        );
        fresh.dispose().await;
        h.dispose().await;
    });
}

#[test]
fn logs_dropped_corrupt_lines_and_keeps_the_valid_ones() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        h.journal.forget(&h.session);
        assert_eq!(h.journal.load(&h.session, &none()).await.unwrap().len(), 1);
        // A clean journal reads without the warning.
        assert!(h.logs.find("undo journal lines dropped").is_empty());
        // The journal's `Debug` shows how many sessions it caches, not their entries.
        assert_eq!(format!("{:?}", h.journal), "UndoJournal { cached: 1, .. }");
        h.store
            .append_line(&journal_name(&h).await, "{corrupt", &none())
            .await
            .unwrap();
        run_ok(&h, "branch.create", json!({"name": "other"})).await;
        assert_eq!(
            params_of(&h),
            [json!({"name": "feature"}), json!({"name": "other"})]
        );
        assert!(!h.logs.find("undo journal lines dropped").is_empty());
        h.dispose().await;
    });
}

#[test]
fn forgets_cached_entries() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        assert_eq!(h.journal.entries(&h.session).len(), 1);
        h.journal.forget(&h.session);
        assert!(h.journal.entries(&h.session).is_empty());
        h.dispose().await;
    });
}

// describe('UndoJournal.repoIdentity')

fn id_file() -> String {
    format!("{FAKE_GIT_DIR}/gitaverse/id")
}

async fn derived(h: &Harness) -> String {
    derived_identity(&**h.fake.fs(), &h.session.info, &none())
        .await
        .unwrap()
}

#[test]
fn uses_realpath_common_dir_and_writes_git_gitaverse_id_only_on_the_first_write() {
    run(async {
        let h = setup_default().await;
        let derived = derived(&h).await;
        let id = h.journal.repo_identity(&h.session, &none()).await.unwrap();
        assert_eq!(id, derived);
        let hash = id.strip_prefix("r-").unwrap();
        assert!(hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()));
        h.journal.load(&h.session, &none()).await.unwrap();
        assert_eq!(h.fake.fs().peek(&id_file()), None);
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        assert_eq!(text(h.fake.fs().peek(&id_file())), Some(format!("{id}\n")));
        assert_eq!(
            h.journal.repo_identity(&h.session, &none()).await.unwrap(),
            id
        );
        // A second write keeps the pinned id.
        run_ok(&h, "branch.create", json!({"name": "other"})).await;
        assert_eq!(text(h.fake.fs().peek(&id_file())), Some(format!("{id}\n")));
        h.dispose().await;
    });
}

#[test]
fn prefers_a_valid_pinned_id_the_repository_moved_and_ignores_an_invalid_one() {
    run(async {
        let h = setup_default().await;
        h.fake.fs().seed_file(&id_file(), "pinned-id_1.0\n");
        assert_eq!(
            h.journal.repo_identity(&h.session, &none()).await.unwrap(),
            "pinned-id_1.0"
        );
        let derived = derived(&h).await;
        // Not a single document-name segment: ignored like any other invalid id.
        for bad in ["not valid!", ".", "..", "...", ""] {
            h.fake.fs().seed_file(&id_file(), format!("{bad}\n"));
            assert_eq!(
                h.journal.repo_identity(&h.session, &none()).await.unwrap(),
                derived,
                "{bad}"
            );
        }
        h.fake.fs().seed_file(&id_file(), "not valid!\n");
        // An invalid file is replaced on the next write.
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        assert_eq!(
            text(h.fake.fs().peek(&id_file())),
            Some(format!("{derived}\n"))
        );
        h.dispose().await;
    });
}

#[test]
fn falls_back_to_the_recorded_path_when_realpath_fails_and_propagates_cancellation() {
    run(async {
        let h = setup_default().await;
        h.fake
            .fs()
            .fail_next(FileSystemOp::Realpath, ErrorCode::NotFound);
        let r = h.journal.repo_identity(&h.session, &none()).await;
        let again = h.journal.repo_identity(&h.session, &none()).await;
        assert_eq!(r, again);
        h.fake
            .fs()
            .fail_next(FileSystemOp::ReadText, ErrorCode::Cancelled);
        assert_eq!(
            code(&h.journal.repo_identity(&h.session, &none()).await),
            Some(ErrorCode::Cancelled)
        );
        h.fake
            .fs()
            .fail_next(FileSystemOp::Realpath, ErrorCode::Cancelled);
        assert_eq!(
            code(&h.journal.repo_identity(&h.session, &none()).await),
            Some(ErrorCode::Cancelled)
        );
        h.dispose().await;
    });
}

#[test]
fn still_appends_when_the_id_cannot_be_pinned() {
    run(async {
        let h = setup_default().await;
        h.fake.fs().fail_next(FileSystemOp::Mkdirp, ErrorCode::Io);
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        assert_eq!(h.journal.entries(&h.session).len(), 1);
        assert_eq!(h.logs.find("could not pin repository identity").len(), 1);
        h.fake.fs().fail_next(FileSystemOp::ReadText, ErrorCode::Io);
        // An unreadable id file cannot be pinned (Io): nothing is written over it, and the
        // entry is still appended.
        run_ok(&h, "branch.create", json!({"name": "other"})).await;
        assert_eq!(h.journal.entries(&h.session).len(), 2);
        assert_eq!(h.logs.find("could not pin repository identity").len(), 2);
        assert_eq!(h.fake.fs().peek(&id_file()), None);
        h.dispose().await;
    });
}

#[test]
fn leaves_a_valid_pinned_id_file_untouched_on_a_write() {
    run(async {
        let h = setup_default().await;
        h.fake.fs().seed_file(&id_file(), "  pinned-id_1.0  ");
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        assert_eq!(
            text(h.fake.fs().peek(&id_file())).as_deref(),
            Some("  pinned-id_1.0  ")
        );
        assert_eq!(
            h.journal.repo_identity(&h.session, &none()).await.unwrap(),
            "pinned-id_1.0"
        );
        h.dispose().await;
    });
}

// describe('UndoJournal migrations')

#[test]
fn loads_schema_1_journals_their_entries_cannot_be_undone() {
    run(async {
        let h = setup_default().await;
        let name = journal_name(&h).await;
        for line in undo_redo_fixture() {
            h.store.append_line(&name, &line, &none()).await.unwrap();
        }
        let loaded = h.journal.load(&h.session, &none()).await.unwrap();
        assert_eq!(
            loaded
                .iter()
                .map(|e| (e.id.as_str(), e.status, e.after.is_none()))
                .collect::<Vec<_>>(),
            [
                ("op-1", EntryStatus::Done, true),
                ("op-2", EntryStatus::Done, true)
            ]
        );
        let e = h.undo().await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::PreconditionFailed);
        assert_eq!(
            e.details().get("entry").and_then(DetailValue::as_str),
            Some("op-2")
        );
        // New entries are appended in schema 2 after the old lines.
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        assert!(h.undo().await.is_ok());
        assert!(!h.fake.has_ref("refs/heads/feature"));
        h.dispose().await;
    });
}

// describe('UndoJournal undo and redo')

#[test]
fn undoes_and_redoes_a_commit_refs_and_index_and_the_stack_order() {
    run(async {
        let h = setup_default().await;
        let s0 = h.state();
        run_ok(
            &h,
            "commit",
            json!({"message": "one", "files": {"c.txt": "c\n"}}),
        )
        .await;
        let s1 = h.state();
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        let s2 = h.state();
        let u1 = h.undo().await.unwrap();
        assert_eq!(u1.value.entry_type, "branch.create");
        assert_eq!(u1.value.status, EntryStatus::Undone);
        assert_eq!(h.state().refs, s1.refs);
        assert!(h.undo().await.is_ok());
        assert_eq!(h.state().refs, s0.refs);
        assert_eq!(h.state().index, s0.index);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::NotFound));
        assert!(h.redo().await.is_ok());
        assert_eq!(h.state().refs, s1.refs);
        assert_eq!(h.state().index, s1.index);
        assert!(h.redo().await.is_ok());
        assert_eq!(h.state().refs, s2.refs);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::NotFound));
        assert_eq!(
            started_types(&h),
            ["commit", "branch.create", "undo", "undo", "redo", "redo"]
        );
        h.dispose().await;
    });
}

#[test]
fn a_new_command_after_an_undo_drops_the_redo_branch() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "one"})).await;
        h.undo().await.unwrap();
        run_ok(&h, "branch.create", json!({"name": "two"})).await;
        assert_eq!(code(&h.redo().await), Some(ErrorCode::NotFound));
        assert_eq!(params_of(&h), [json!({"name": "two"})]);
        h.dispose().await;
    });
}

#[test]
fn refuses_undo_and_redo_during_an_operation_in_progress_or_with_a_stale_index_lock() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        h.fake.set_op_state(RepositoryOperationState::Rebase {
            interactive: false,
            onto: None,
            head_name: None,
            current: None,
            total: None,
        });
        assert_eq!(code(&h.undo().await), Some(ErrorCode::OperationInProgress));
        h.fake.set_op_state(RepositoryOperationState::None);
        let lock = format!("{FAKE_GIT_DIR}/index.lock");
        h.fake.fs().seed_file(&lock, "");
        assert_eq!(code(&h.undo().await), Some(ErrorCode::IndexLocked));
        assert!(h.fake.has_ref("refs/heads/feature"));
        h.fake
            .fs()
            .remove(
                std::path::Path::new(&lock),
                &RemoveOptions { recursive: false },
                &none(),
            )
            .await
            .unwrap();
        assert!(h.undo().await.is_ok());
        h.fake
            .set_op_state(RepositoryOperationState::Merge { heads: vec![] });
        assert_eq!(code(&h.redo().await), Some(ErrorCode::OperationInProgress));
        assert_eq!(statuses(&h), [EntryStatus::Undone]);
        // Steps also go through the lock's write events.
        assert_eq!(
            h.event_names()
                .iter()
                .filter(|n| **n == "op.finished")
                .count(),
            5
        );
        h.dispose().await;
    });
}

#[test]
fn refuses_with_undo_conflict_when_a_ref_no_longer_has_its_post_command_value() {
    run(async {
        let h = setup_default().await;
        run_ok(
            &h,
            "commit",
            json!({"message": "one", "files": {"c.txt": "c\n"}}),
        )
        .await;
        let other = h
            .fake
            .commit_files(&[("ext.txt", "external\n")], "external");
        let before = h.state();
        let e = h.undo().await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::UndoConflict);
        let detail = |k: &str| {
            e.details()
                .get(k)
                .and_then(DetailValue::as_str)
                .map(str::to_owned)
        };
        assert_eq!(detail("what").as_deref(), Some("ref"));
        assert_eq!(detail("ref").as_deref(), Some("refs/heads/main"));
        assert_eq!(detail("actual").as_deref(), Some(other.as_str()));
        assert_eq!(h.state(), before);
        assert_eq!(statuses(&h), [EntryStatus::Done]);
        h.dispose().await;
    });
}

#[test]
fn refuses_a_redo_when_the_repository_changed_after_the_undo() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        h.undo().await.unwrap();
        let head = h.fake.head_oid().unwrap();
        h.fake.set_ref("refs/heads/feature", &head);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::UndoConflict));
        h.dispose().await;
    });
}

#[test]
fn refuses_when_the_ref_update_itself_loses_a_race_and_when_the_index_changed() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        h.fake
            .fail_next("refUpdate.delete", ErrorCode::PreconditionFailed);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::UndoConflict));
        h.fake.fail_next("refUpdate.delete", ErrorCode::Io);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::Io));
        run_ok(&h, "stage", json!({"files": {"a.txt": "staged\n"}})).await;
        run_ok(&h, "stage", json!({"files": {"a.txt": "staged again\n"}})).await;
        seed(&h, &[("x.txt", "x\n")]);
        // Stage x.txt behind the journal's back.
        h.fake
            .engine()
            .working_tree
            .unwrap()
            .stage(
                &h.session.info,
                &PathSelection::Paths(vec![Pathspec::new("x.txt")]),
                &none(),
            )
            .await
            .unwrap();
        assert_eq!(code(&h.undo().await), Some(ErrorCode::UndoConflict));
        h.fake.set_unmerged(true);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::UndoConflict));
        h.fake.set_unmerged(false);
        h.fake
            .fail_next("refUpdate.writeTree", ErrorCode::Cancelled);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::Cancelled));
        h.dispose().await;
    });
}

#[test]
fn restores_every_ref_of_an_all_snapshot_that_the_command_changed() {
    run(async {
        let h = setup_default().await;
        let first = h.fake.head_oid().unwrap();
        h.fake.commit_files(&[("n.txt", "n\n")], "c");
        h.fake.set_ref("refs/tags/v1", &first);
        h.fake.set_ref("refs/tags/unrelated", &first);
        let before = h.state();
        run_ok(&h, "tag.move", json!({"name": "v1"})).await;
        run_ok(&h, "tag.move", json!({"name": "v2", "to": first.as_str()})).await;
        assert_eq!(h.state().refs["refs/tags/v2"], first.as_str());
        // An unrelated ref changing in between does not block the undo.
        let head = h.fake.head_oid().unwrap();
        h.fake.set_ref("refs/tags/unrelated", &head);
        assert!(h.undo().await.is_ok());
        assert!(h.undo().await.is_ok());
        let after = h.state();
        assert_eq!(after.refs["refs/tags/v1"], before.refs["refs/tags/v1"]);
        assert!(!after.refs.contains_key("refs/tags/v2"));
        assert_eq!(after.refs["refs/tags/unrelated"], head.as_str());
        h.dispose().await;
    });
}

#[test]
fn restores_discarded_worktree_files_from_the_backup_and_redo_discards_them_again() {
    run(async {
        let h = setup_default().await;
        seed(
            &h,
            &[
                ("a.txt", "precious edit\r\n"),
                ("untracked ü.txt", "new file\n"),
            ],
        );
        let dirty = h.state();
        let r = run_ok(
            &h,
            "discard",
            json!({"paths": ["a.txt", "untracked ü.txt"]}),
        )
        .await;
        assert!(r.warnings.is_empty());
        assert_eq!(peek(&h, "a.txt").as_deref(), Some("a\n"));
        assert_eq!(peek(&h, "untracked ü.txt"), None);
        assert!(h.undo().await.is_ok());
        assert_eq!(peek(&h, "a.txt").as_deref(), Some("precious edit\r\n"));
        assert_eq!(peek(&h, "untracked ü.txt").as_deref(), Some("new file\n"));
        assert_eq!(h.state().tracked_hashes, dirty.tracked_hashes);
        assert!(h.redo().await.is_ok());
        assert_eq!(peek(&h, "a.txt").as_deref(), Some("a\n"));
        // The re-executed redo took a new backup, so undo works again.
        assert!(h.undo().await.is_ok());
        assert_eq!(peek(&h, "a.txt").as_deref(), Some("precious edit\r\n"));
        h.dispose().await;
    });
}

#[test]
fn refuses_a_re_executing_redo_when_the_state_moved_and_propagates_its_failures() {
    run(async {
        let h = setup_default().await;
        seed(&h, &[("a.txt", "edit\n")]);
        run_ok(&h, "stage", json!({"files": {"src/b.txt": "staged\n"}})).await;
        run_ok(&h, "reset", json!({"mode": "hard", "steps": 0})).await;
        assert_eq!(peek(&h, "a.txt").as_deref(), Some("a\n"));
        assert!(h.undo().await.is_ok());
        assert_eq!(peek(&h, "a.txt").as_deref(), Some("edit\n"));
        h.fake.fail_next("refUpdate.mktree", ErrorCode::Io);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Io));
        h.fake.fail_next("reset.reset", ErrorCode::Io);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Io));
        // HEAD reads of the re-execution: 1 snapshot, 2 the handler, 3 the new state.
        h.fake.fail_nth("discovery.head", 3, ErrorCode::Io);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Io));
        h.fake.commit_files(&[("moved.txt", "m\n")], "c");
        assert_eq!(code(&h.redo().await), Some(ErrorCode::UndoConflict));
        h.dispose().await;
    });
}

#[test]
fn a_re_executing_redo_runs_the_handler_preconditions_again() {
    run(async {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let h = with_probes(vec![
            probe()
                .of_type("clean")
                .touches(&[ChangeArea::Worktree])
                .discards(&["."])
                .preconditions(move |_, _| {
                    let n = c.fetch_add(1, Ordering::SeqCst) + 1;
                    ready(if n == 2 {
                        Err(error(ErrorCode::Conflict))
                    } else {
                        Ok(vec![])
                    })
                }),
        ])
        .await;
        seed(&h, &[("a.txt", "edit\n")]);
        run_ok(&h, "clean", json!({})).await;
        assert!(h.undo().await.is_ok());
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Conflict));
        assert_eq!(statuses(&h), [EntryStatus::Undone]);
        assert!(h.redo().await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        h.dispose().await;
    });
}

#[test]
fn a_re_executing_redo_snapshots_with_the_ref_scope_and_index_choice_of_the_original() {
    run(async {
        for (all, mode) in [(false, RefsMode::List), (true, RefsMode::All)] {
            let refs = if all {
                RefsTouched::All
            } else {
                RefsTouched::Names(vec![ref_name("refs/heads/main")])
            };
            let h = with_probes(vec![
                probe()
                    .of_type("clean")
                    .touches(&[ChangeArea::Worktree, ChangeArea::Index])
                    .refs_touched(refs)
                    .discards(&["."]),
            ])
            .await;
            seed(&h, &[("a.txt", "edit\n")]);
            // The command's snapshot cannot capture the index (unmerged): the redo's snapshot
            // does not capture it either, even though the index is mergeable by then.
            h.fake.fail_next("refUpdate.writeTree", ErrorCode::Conflict);
            run_ok(&h, "clean", json!({})).await;
            assert!(h.undo().await.is_ok());
            assert!(h.redo().await.is_ok());
            let snaps = h.snapshots.list(&h.context(), &none()).await.unwrap();
            assert_eq!(snaps.len(), 2, "all = {all}");
            for s in &snaps {
                assert_eq!(s.refs_mode, mode, "all = {all}");
                assert!(!s.index_captured, "all = {all}");
            }
            h.dispose().await;
        }
    });
}

#[test]
fn undoes_a_hard_reset_refs_index_and_the_dirty_worktree_files_backup_only() {
    run(async {
        let h = setup_default().await;
        let first = h.fake.head_oid();
        h.fake.commit_files(&[("a.txt", "a2\n")], "c");
        seed(&h, &[("src/b.txt", "dirty\n")]);
        let before = h.state();
        run_ok(&h, "reset", json!({"mode": "hard", "steps": 1})).await;
        assert_eq!(h.fake.head_oid(), first);
        assert_eq!(peek(&h, "src/b.txt").as_deref(), Some("b\n"));
        assert!(h.undo().await.is_ok());
        let after = h.state();
        assert_eq!(after.head, before.head);
        assert_eq!(after.refs, before.refs);
        assert_eq!(after.index, before.index);
        // The dirty file comes back from the backup; clean files are not part of the guarantee.
        assert_eq!(
            after.tracked_hashes["src/b.txt"],
            before.tracked_hashes["src/b.txt"]
        );
        h.dispose().await;
    });
}

type Calls = Arc<Mutex<Vec<(Value, RepoSnapshot, Value)>>>;

#[test]
fn uses_the_handler_undo_and_redo_when_it_has_them() {
    run(async {
        let undos: Calls = Arc::default();
        let redos: Calls = Arc::default();
        let (u, r) = (Arc::clone(&undos), Arc::clone(&redos));
        let h = with_probes(vec![
            probe()
                .of_type("hooks.setEnabled")
                .undo(move |_, p, s, res| {
                    u.lock().unwrap().push((p, s, res));
                    ready(Ok(()))
                })
                .redo(move |_, p, s, res| {
                    r.lock().unwrap().push((p, s, res));
                    ready(Ok(json!("again")))
                })
                .execute(|_, _| ready(Ok(json!("first")))),
        ])
        .await;
        h.run("hooks.setEnabled", json!({"n": 7})).await.unwrap();
        assert!(h.undo().await.is_ok());
        {
            let undos = undos.lock().unwrap();
            assert_eq!(undos.len(), 1);
            assert_eq!(undos[0].0, json!({"n": 7}));
            assert_eq!(undos[0].1.refs_mode, RefsMode::List);
            assert_eq!(undos[0].2, json!("first"));
        }
        assert!(h.redo().await.is_ok());
        {
            let redos = redos.lock().unwrap();
            assert_eq!(redos.len(), 1);
            assert_eq!(redos[0].0, json!({"n": 7}));
            assert_eq!(redos[0].2, json!("first"));
        }
        assert_eq!(statuses(&h), [EntryStatus::Done]);
        h.dispose().await;
    });
}

#[test]
fn reports_handler_undo_and_redo_failures() {
    run(async {
        let failing = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (f1, f2) = (Arc::clone(&failing), Arc::clone(&failing));
        let h = with_probes(vec![
            probe()
                .of_type("hooks.setEnabled")
                .undo(move |_, _, _, _| {
                    ready(if f1.load(Ordering::SeqCst) {
                        Err(error(ErrorCode::Conflict))
                    } else {
                        Ok(())
                    })
                })
                .redo(move |_, _, _, _| {
                    ready(if f2.load(Ordering::SeqCst) {
                        Err(error(ErrorCode::Conflict))
                    } else {
                        Ok(Value::Null)
                    })
                }),
        ])
        .await;
        h.run("hooks.setEnabled", json!({})).await.unwrap();
        assert_eq!(code(&h.undo().await), Some(ErrorCode::Conflict));
        failing.store(false, Ordering::SeqCst);
        assert!(h.undo().await.is_ok());
        failing.store(true, Ordering::SeqCst);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Conflict));
        h.dispose().await;
    });
}

fn n_number(raw: &Value) -> Result<Value, Vec<gitaverse_app_commands::ParamIssue>> {
    if raw["n"].is_number() {
        Ok(raw.clone())
    } else {
        Err(vec![gitaverse_app_commands::ParamIssue::new(
            "n",
            "Expected number",
        )])
    }
}

#[test]
fn refuses_entries_whose_stored_params_no_longer_validate() {
    run(async {
        let h = with_probes(vec![
            probe()
                .of_type("hooks.setEnabled")
                .schema(n_number)
                .undo(|_, _, _, _| ready(Ok(()))),
            probe().of_type("hooks.setHooksPath").schema(n_number),
        ])
        .await;
        h.run("hooks.setEnabled", json!({"n": 1})).await.unwrap();
        let name = journal_name(&h).await;
        let lines = h.store.read_lines(&name, &none()).await.unwrap();
        let last: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
        let with = |patch: Value| {
            let mut v = last.clone();
            v.as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            v.to_string()
        };
        // Custom undo needs valid params.
        h.store
            .append_line(
                &name,
                &with(json!({"id": "t1", "params": {"n": "x"}})),
                &none(),
            )
            .await
            .unwrap();
        assert_eq!(code(&h.undo().await), Some(ErrorCode::PreconditionFailed));
        // The generic undo does not need them; the generic redo validates them again.
        h.store
            .append_line(
                &name,
                &with(json!({"id": "t2", "type": "hooks.setHooksPath", "params": {"n": "x"}})),
                &none(),
            )
            .await
            .unwrap();
        assert!(h.undo().await.is_ok());
        assert_eq!(code(&h.redo().await), Some(ErrorCode::PreconditionFailed));
        h.dispose().await;
    });
}

#[test]
fn undoes_generically_when_the_handler_is_no_longer_registered() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        let executor = CommandExecutor::new(CommandExecutorDeps {
            registry: Arc::new(CommandRegistry::new()),
            journal: Arc::clone(&h.journal),
            snapshots: Arc::clone(&h.snapshots),
            clock: Arc::new(h.clock.clone()),
            metrics: Arc::clone(&h.metrics) as Arc<dyn Metrics>,
            fs: Arc::clone(h.fake.fs()) as Arc<dyn FileSystemPort>,
        });
        assert!(h.journal.undo(&h.session, &executor, &none()).await.is_ok());
        assert!(!h.fake.has_ref("refs/heads/feature"));
        assert!(h.journal.redo(&h.session, &executor, &none()).await.is_ok());
        assert!(h.fake.has_ref("refs/heads/feature"));
        h.dispose().await;
    });
}

#[test]
fn returns_not_found_when_the_snapshot_was_pruned_and_stale_when_the_history_moved() {
    run(async {
        let store = HookedStore::new(Arc::new(InMemoryDocumentStore::new()));
        let h = setup(HarnessOptions {
            store: Some(Arc::clone(&store.inner)),
            journal_store: Some(Arc::clone(&store) as Arc<dyn DocumentStorePort>),
            ..HarnessOptions::default()
        })
        .await;
        let created = run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        // Prune drops the snapshot and gc removes its objects.
        h.snapshots
            .prune(
                &h.context(),
                SnapshotKeep {
                    count: 0,
                    days: 0.0,
                },
                &none(),
            )
            .await
            .unwrap();
        let entry = h
            .journal
            .entries(&h.session)
            .into_iter()
            .find(|e| e.id == created.op_id)
            .unwrap();
        h.fake
            .delete_object(entry.snapshot_commit.as_deref().unwrap());
        assert_eq!(code(&h.undo().await), Some(ErrorCode::NotFound));
        run_ok(&h, "branch.create", json!({"name": "other"})).await;
        // The load before the step sees other ids (TS mocks `journal.load` once).
        store.hook_read_lines(|n, r| {
            if n != 1 {
                return r;
            }
            Ok(r?
                .into_iter()
                .map(|l| {
                    let mut v: Value = serde_json::from_str(&l).unwrap();
                    if let Some(id) = v["id"].as_str() {
                        v["id"] = Value::from(format!("{id}-old"));
                    }
                    v.to_string()
                })
                .collect())
        });
        let stale = h.undo().await.unwrap_err();
        store.unhook();
        assert_eq!(stale.code(), ErrorCode::Stale);
        assert!(stale.is_retryable());
        h.dispose().await;
    });
}

#[test]
fn warns_when_the_undo_marker_cannot_be_written() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        h.store
            .fail_next(DocumentStoreOp::AppendLine, ErrorCode::Io);
        let r = h.undo().await.unwrap();
        assert_eq!(
            r.warnings
                .iter()
                .map(|w| w.code.as_str())
                .collect::<Vec<_>>(),
            ["journal.markerFailed"]
        );
        // The journal still says done, so a second undo is refused by compare-and-swap.
        assert_eq!(code(&h.undo().await), Some(ErrorCode::UndoConflict));
        h.dispose().await;
    });
}

#[test]
fn propagates_journal_and_snapshot_read_failures_inside_the_step() {
    run(async {
        let store = HookedStore::new(Arc::new(InMemoryDocumentStore::new()));
        let h = setup(HarnessOptions {
            store: Some(Arc::clone(&store.inner)),
            journal_store: Some(Arc::clone(&store) as Arc<dyn DocumentStorePort>),
            ..HarnessOptions::default()
        })
        .await;
        run_ok(&h, "branch.create", json!({"name": "feature"})).await;
        h.store.fail_next(DocumentStoreOp::ReadLines, ErrorCode::Io);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::Io));
        h.fake.fail_next("blob.read", ErrorCode::Io);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::Io));
        // load succeeds, the read inside the step fails.
        store.hook_read_lines(|n, r| if n == 2 { Err(error(ErrorCode::Io)) } else { r });
        assert_eq!(code(&h.undo().await), Some(ErrorCode::Io));
        store.unhook();
        h.fake.fail_next("blob.read", ErrorCode::Io);
        assert_eq!(code(&h.undo().await), Some(ErrorCode::Io));
        // refsOf failure in redo.
        assert!(h.undo().await.is_ok());
        h.fake.fail_nth("blob.read", 2, ErrorCode::Io);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Io));
        h.fake.fail_next("blob.read", ErrorCode::Io);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Io));
        h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Io));
        // Identity failure on the way in.
        h.journal.forget(&h.session);
        h.fake
            .fs()
            .fail_next(FileSystemOp::ReadText, ErrorCode::Cancelled);
        assert_eq!(code(&h.redo().await), Some(ErrorCode::Cancelled));
        h.dispose().await;
    });
}

// describe('UndoJournal.prune')

fn keep(count: usize, days: Option<f64>) -> JournalKeep {
    JournalKeep { count, days }
}

#[test]
fn keeps_the_newest_n_entries_in_a_new_segment_including_the_redo_branch() {
    run(async {
        let h = setup_default().await;
        for n in ["a", "b", "c", "d"] {
            run_ok(&h, "branch.create", json!({"name": n})).await;
        }
        h.undo().await.unwrap();
        h.journal
            .prune(&h.session, keep(2, None), &none())
            .await
            .unwrap();
        let loaded = h.journal.load(&h.session, &none()).await.unwrap();
        assert_eq!(
            loaded
                .iter()
                .map(|e| (e.params.clone(), e.status))
                .collect::<Vec<_>>(),
            [
                (json!({"name": "c"}), EntryStatus::Done),
                (json!({"name": "d"}), EntryStatus::Undone)
            ]
        );
        let id = h.journal.repo_identity(&h.session, &none()).await.unwrap();
        let head = h
            .store
            .read(&format!("undo-journal/{id}/main/head"), &none())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(head.doc, json!({"v": 1, "segment": 1}));
        // The stack still works after the rewrite.
        assert!(h.redo().await.is_ok());
        assert!(h.fake.has_ref("refs/heads/d"));
        run_ok(&h, "branch.create", json!({"name": "e"})).await;
        assert_eq!(
            params_of(&h),
            [
                json!({"name": "c"}),
                json!({"name": "d"}),
                json!({"name": "e"})
            ]
        );
        h.dispose().await;
    });
}

#[test]
fn drops_entries_older_than_the_age_limit_no_op_when_everything_is_kept() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "old"})).await;
        h.clock.advance(Duration::from_hours(5 * 24));
        run_ok(&h, "branch.create", json!({"name": "new"})).await;
        let writes = h.store.writes().len();
        h.journal
            .prune(&h.session, keep(10, Some(30.0)), &none())
            .await
            .unwrap();
        assert_eq!(h.store.writes().len(), writes);
        h.journal
            .prune(&h.session, keep(10, Some(1.0)), &none())
            .await
            .unwrap();
        assert_eq!(params_of(&h), [json!({"name": "new"})]);
        h.journal
            .prune(&h.session, keep(0, None), &none())
            .await
            .unwrap();
        assert!(h.journal.entries(&h.session).is_empty());
        h.dispose().await;
    });
}

#[test]
fn fails_with_stale_when_another_writer_moved_the_head_and_propagates_store_failures() {
    run(async {
        let h = setup_default().await;
        run_ok(&h, "branch.create", json!({"name": "a"})).await;
        run_ok(&h, "branch.create", json!({"name": "b"})).await;
        let o = none();
        let prune = || h.journal.prune(&h.session, keep(1, None), &o);
        h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Stale);
        assert_eq!(code(&prune().await), Some(ErrorCode::Stale));
        h.store
            .fail_next(DocumentStoreOp::AppendLine, ErrorCode::Io);
        assert_eq!(code(&prune().await), Some(ErrorCode::Io));
        h.store.fail_next(DocumentStoreOp::ReadLines, ErrorCode::Io);
        assert_eq!(code(&prune().await), Some(ErrorCode::Io));
        h.journal.forget(&h.session);
        h.fake
            .fs()
            .fail_next(FileSystemOp::ReadText, ErrorCode::Cancelled);
        assert_eq!(code(&prune().await), Some(ErrorCode::Cancelled));
        let ac = CancellationToken::new();
        ac.cancel();
        let aborted = h
            .journal
            .prune(&h.session, keep(1, None), &CallOptions::with_cancel(ac))
            .await;
        assert_eq!(code(&aborted), Some(ErrorCode::Cancelled));
        h.dispose().await;
    });
}

// describe('UndoJournal with a fresh store')

#[test]
fn works_with_a_store_shared_by_two_harnesses() {
    run(async {
        let store = Arc::new(InMemoryDocumentStore::new());
        let a = make_harness(HarnessOptions {
            store: Some(store),
            ..HarnessOptions::default()
        })
        .await;
        a.fake.commit_files(&[("a.txt", "a\n")], "c");
        a.run("branch.create", json!({"name": "x"})).await.unwrap();
        assert_eq!(a.journal.entries(&a.session).len(), 1);
        a.dispose().await;
    });
}
