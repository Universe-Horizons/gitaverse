//! The sequencer handlers (continue / skip / abort) and the conflict handlers (take a side,
//! resolve with content or deletion, mark resolved with the leftover-marker warning) on the
//! in-memory model and an in-memory file system (port of `handlers-ops.test.ts`).

use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{
    AllowDuringOperation, CommandHandler, OperationKind, RefsTouched, WarningDetail,
};
use gitaverse_domain::{ChangeArea, ConflictKind, Oid, RepositoryOperationState};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    ConflictEntry, ConflictEntryType, ConflictSide, FileSystemPort, SequenceOutcome, StopReason,
    StoppedOutcome,
};
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};

use crate::handlers::common::RewriteHandlerDeps;
use crate::handlers::conflicts::{MarkResolvedHandler, ResolveHandler, TakeSideHandler};
use crate::handlers::sequencer::{AbortHandler, Step, StepHandler};
use crate::ports::RewritePorts;
use crate::test_support::{
    FakeRepo, PortsBuilder, block, entry, expect_err, expect_ok, fake_error,
};
use crate::types::{
    AbortResult, ConflictSummary, MarkResolvedParams, ResolveParams, ResolvedContent,
    ResolvedResult, RewriteOperation, SequenceResult, SequenceStatus, SequencerParams,
    TakeSideParams,
};

fn deps(ports: Option<RewritePorts>, fs: Option<Arc<InMemoryFileSystem>>) -> RewriteHandlerDeps {
    RewriteHandlerDeps {
        ports: ports.map(Into::into),
        fs: fs.map(|f| f as Arc<dyn FileSystemPort>),
        published: None,
    }
}

fn step(step: Step, ports: Option<RewritePorts>) -> StepHandler {
    StepHandler {
        step,
        deps: deps(ports, None),
    }
}

fn abort(ports: Option<RewritePorts>) -> AbortHandler {
    AbortHandler {
        deps: deps(ports, None),
    }
}

fn repo() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r
}

fn expect(kind: Option<OperationKind>) -> SequencerParams {
    SequencerParams { expect: kind }
}

fn file(path: &str) -> ConflictEntry {
    entry(path, ConflictEntryType::File)
}

// --- sequencer handlers ---

#[test]
fn run_during_any_operation_and_are_not_journaled() {
    let during = AllowDuringOperation::Only(vec![
        OperationKind::Merge,
        OperationKind::Rebase,
        OperationKind::CherryPick,
        OperationKind::Revert,
    ]);
    let p = expect(None);
    let check = |h: &dyn Fn() -> (
        bool,
        AllowDuringOperation,
        RefsTouched,
        Vec<ChangeArea>,
        bool,
    )| {
        let (undoable, allow, refs, touches, discards) = h();
        assert!(!undoable);
        assert_eq!(allow, during);
        assert_eq!(refs, RefsTouched::Names(vec![]));
        assert!(touches.contains(&ChangeArea::Index));
        assert!(!discards);
    };
    for s in [Step::Continue, Step::Skip] {
        let h = step(s, None);
        check(&|| {
            (
                h.undoable(),
                h.allow_during_operation(),
                h.refs_touched(&p),
                h.touches(&p),
                h.discards_worktree(&p).is_some(),
            )
        });
        assert!(
            h.parse_params(&serde_json::json!({ "expect": "nonsense" }))
                .is_err()
        );
    }
    let h = abort(None);
    check(&|| {
        (
            h.undoable(),
            h.allow_during_operation(),
            h.refs_touched(&p),
            h.touches(&p),
            h.discards_worktree(&p).is_some(),
        )
    });
    assert!(
        h.parse_params(&serde_json::json!({ "expect": "nonsense" }))
            .is_err()
    );
    assert_eq!(
        step(Step::Continue, None)
            .describe(&expect(Some(OperationKind::Rebase)))
            .fallback,
        "Continue rebase"
    );
    assert_eq!(
        step(Step::Skip, None).describe(&expect(None)).fallback,
        "Skip the operation"
    );
    assert_eq!(
        abort(None)
            .describe(&expect(Some(OperationKind::Merge)))
            .fallback,
        "Abort merge"
    );
}

#[test]
fn refuse_when_nothing_is_in_progress_another_operation_is_or_a_bisect() {
    let r = repo();
    let h = step(Step::Continue, None);
    expect_err(
        block(h.preconditions(&r.ctx(), &expect(None))),
        ErrorCode::PreconditionFailed,
    );
    r.m().op = RepositoryOperationState::Merge { heads: vec![] };
    expect_err(
        block(h.preconditions(&r.ctx(), &expect(Some(OperationKind::Rebase)))),
        ErrorCode::Stale,
    );
    expect_ok(block(
        h.preconditions(&r.ctx(), &expect(Some(OperationKind::Merge))),
    ));
    r.m().op = RepositoryOperationState::Bisect;
    expect_err(
        block(h.preconditions(&r.ctx(), &expect(None))),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h.preconditions(&FakeRepo::bare().ctx(), &expect(None))),
        ErrorCode::PreconditionFailed,
    );
    r.fail_next("discovery.operationState", fake_error(ErrorCode::Io));
    expect_err(
        block(h.preconditions(&r.ctx(), &expect(None))),
        ErrorCode::Io,
    );
}

#[test]
fn continue_and_skip_map_the_outcome() {
    let r = repo();
    let op = RepositoryOperationState::Rebase {
        interactive: false,
        onto: None,
        head_name: None,
        current: None,
        total: None,
    };
    r.m().op = op.clone();
    let a = r.oid("a");
    let head = Oid::parse(&a).unwrap();
    let ports = PortsBuilder::default()
        .continue_op(move || {
            Ok(SequenceOutcome::Completed {
                head: Some(head.clone()),
                autostash: None,
            })
        })
        .skip(move || {
            Ok(SequenceOutcome::Stopped(StoppedOutcome {
                reason: StopReason::Conflicts,
                operation: op.clone(),
                conflicts: vec![file("x")],
                head: None,
            }))
        })
        .build();
    assert_eq!(
        expect_ok(block(
            step(Step::Continue, Some(ports.clone())).execute(&r.ctx(), &expect(None))
        )),
        SequenceResult {
            status: SequenceStatus::Completed,
            reason: None,
            operation: None,
            conflicts: vec![],
            head: Some(a),
        }
    );
    assert_eq!(
        expect_ok(block(
            step(Step::Skip, Some(ports)).execute(&r.ctx(), &expect(None))
        )),
        SequenceResult {
            status: SequenceStatus::Stopped,
            reason: Some(StopReason::Conflicts),
            operation: Some(RewriteOperation::Rebase),
            conflicts: vec![ConflictSummary {
                path: "x".to_owned(),
                kind: ConflictKind::BothModified,
                entry_type: ConflictEntryType::File,
            }],
            head: None,
        }
    );
    expect_err(
        block(step(Step::Continue, None).execute(&r.ctx(), &expect(None))),
        ErrorCode::Unsupported,
    );
    let failing = PortsBuilder::default()
        .continue_op(|| Err(fake_error(ErrorCode::Conflict)))
        .build();
    expect_err(
        block(step(Step::Continue, Some(failing)).execute(&r.ctx(), &expect(None))),
        ErrorCode::Conflict,
    );
}

#[test]
fn abort_reports_what_it_aborted_and_where_head_is() {
    let r = repo();
    let shared = Arc::clone(&r.shared);
    let ports = PortsBuilder::default()
        .abort(move || {
            shared.model().op = RepositoryOperationState::None;
            Ok(())
        })
        .build();
    let h = abort(Some(ports));
    expect_err(
        block(h.execute(&r.ctx(), &expect(None))),
        ErrorCode::PreconditionFailed,
    );
    let a = Oid::parse(&r.oid("a")).unwrap();
    r.m().op = RepositoryOperationState::CherryPick { head: a.clone() };
    assert_eq!(
        expect_ok(block(
            h.execute(&r.ctx(), &expect(Some(OperationKind::CherryPick)))
        )),
        AbortResult {
            aborted: OperationKind::CherryPick,
            head: Some(r.oid("a")),
        }
    );
    r.m().op = RepositoryOperationState::Merge { heads: vec![] };
    expect_err(
        block(h.execute(&r.ctx(), &expect(Some(OperationKind::Rebase)))),
        ErrorCode::Stale,
    );
    expect_err(
        block(abort(None).execute(&r.ctx(), &expect(None))),
        ErrorCode::Unsupported,
    );
    let failing = PortsBuilder::default()
        .abort(|| Err(fake_error(ErrorCode::GitFailed)))
        .build();
    expect_err(
        block(abort(Some(failing)).execute(&r.ctx(), &expect(None))),
        ErrorCode::GitFailed,
    );
    r.fail_next("discovery.head", fake_error(ErrorCode::Io));
    expect_err(block(h.execute(&r.ctx(), &expect(None))), ErrorCode::Io);
}

/// Conflict ports over a mutable list of conflicted entries, recording calls.
fn conflict_ports(
    list: &Arc<Mutex<Vec<ConflictEntry>>>,
    calls: &Arc<Mutex<Vec<String>>>,
) -> RewritePorts {
    let (l1, l2, l3) = (Arc::clone(list), Arc::clone(list), Arc::clone(list));
    let (c1, c2) = (Arc::clone(calls), Arc::clone(calls));
    PortsBuilder::default()
        .list(move || Ok(l1.lock().unwrap().clone()))
        .take_side(move |paths, side| {
            let side = match side {
                ConflictSide::Ours => "ours",
                ConflictSide::Theirs => "theirs",
            };
            let names: Vec<&str> = paths
                .iter()
                .map(gitaverse_domain::RepoRelativePath::as_str)
                .collect();
            c1.lock()
                .unwrap()
                .push(format!("take {side} {}", names.join(",")));
            l2.lock()
                .unwrap()
                .retain(|e| !names.contains(&e.path.as_str()));
            Ok(())
        })
        .mark(move |paths| {
            let names: Vec<&str> = paths
                .iter()
                .map(gitaverse_domain::RepoRelativePath::as_str)
                .collect();
            c2.lock().unwrap().push(format!("mark {}", names.join(",")));
            l3.lock()
                .unwrap()
                .retain(|e| !names.contains(&e.path.as_str()));
            Ok(())
        })
        .build()
}

fn shared_list(entries: Vec<ConflictEntry>) -> Arc<Mutex<Vec<ConflictEntry>>> {
    Arc::new(Mutex::new(entries))
}

fn take(paths: &[&str], side: ConflictSide) -> TakeSideParams {
    TakeSideParams {
        paths: paths.iter().map(|p| (*p).to_owned()).collect(),
        side,
    }
}

// --- conflict.takeSide ---

#[test]
fn takes_a_side_for_conflicted_paths_and_reports_what_is_left() {
    let r = repo();
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let list = shared_list(vec![file("a.txt"), file("b.txt"), file("c.txt")]);
    let h = TakeSideHandler {
        deps: deps(Some(conflict_ports(&list, &calls)), None),
    };
    assert_eq!(h.allow_during_operation(), AllowDuringOperation::Any);
    assert!(!h.undoable());
    assert_eq!(
        h.describe(&take(&["a"], ConflictSide::Ours)).fallback,
        "Take current for 1 file(s)"
    );
    assert_eq!(
        h.describe(&take(&["a"], ConflictSide::Theirs)).fallback,
        "Take incoming for 1 file(s)"
    );
    assert!(
        h.parse_params(&serde_json::json!({ "paths": ["../x"], "side": "ours" }))
            .is_err()
    );
    assert!(
        h.parse_params(&serde_json::json!({ "paths": [], "side": "ours" }))
            .is_err()
    );
    let p = take(&["a"], ConflictSide::Ours);
    assert_eq!(h.touches(&p), [ChangeArea::Index, ChangeArea::Worktree]);
    assert_eq!(h.refs_touched(&p), RefsTouched::Names(vec![]));
    assert_eq!(h.discards_worktree(&p), None);
    expect_ok(block(
        h.preconditions(&r.ctx(), &take(&["a.txt"], ConflictSide::Ours)),
    ));
    expect_err(
        block(h.preconditions(
            &FakeRepo::bare().ctx(),
            &take(&["a.txt"], ConflictSide::Ours),
        )),
        ErrorCode::PreconditionFailed,
    );
    let out = expect_ok(block(
        h.execute(&r.ctx(), &take(&["a.txt", "b.txt"], ConflictSide::Theirs)),
    ));
    assert_eq!(
        out,
        ResolvedResult {
            paths: vec!["a.txt".to_owned(), "b.txt".to_owned()],
            remaining: 1,
        }
    );
    assert_eq!(*calls.lock().unwrap(), ["take theirs a.txt,b.txt"]);
    expect_err(
        block(h.execute(&r.ctx(), &take(&["zzz"], ConflictSide::Ours))),
        ErrorCode::NotFound,
    );
    expect_err(
        block(TakeSideHandler::default().execute(&r.ctx(), &take(&["c.txt"], ConflictSide::Ours))),
        ErrorCode::Unsupported,
    );
}

#[test]
fn passes_port_failures_through() {
    let r = repo();
    let failing = PortsBuilder::default()
        .list(|| Err(fake_error(ErrorCode::Io)))
        .build();
    expect_err(
        block(
            TakeSideHandler {
                deps: deps(Some(failing), None),
            }
            .execute(&r.ctx(), &take(&["a"], ConflictSide::Ours)),
        ),
        ErrorCode::Io,
    );
    let take_fails = PortsBuilder::default()
        .list(|| Ok(vec![file("a")]))
        .take_side(|_, _| Err(fake_error(ErrorCode::GitFailed)))
        .build();
    expect_err(
        block(
            TakeSideHandler {
                deps: deps(Some(take_fails), None),
            }
            .execute(&r.ctx(), &take(&["a"], ConflictSide::Ours)),
        ),
        ErrorCode::GitFailed,
    );
}

// --- conflict.resolve ---

struct Setup {
    r: FakeRepo,
    fs: Arc<InMemoryFileSystem>,
    calls: Arc<Mutex<Vec<String>>>,
    list: Arc<Mutex<Vec<ConflictEntry>>>,
    h: ResolveHandler,
}

fn setup(entry_type: ConflictEntryType) -> Setup {
    let r = repo();
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed([(
        "/repo/dir/file.txt",
        "<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n",
    )]);
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let list = shared_list(vec![entry("dir/file.txt", entry_type), file("other.txt")]);
    let h = ResolveHandler {
        deps: deps(Some(conflict_ports(&list, &calls)), Some(Arc::clone(&fs))),
    };
    Setup {
        r,
        fs,
        calls,
        list,
        h,
    }
}

fn resolve(path: &str, content: ResolvedContent) -> ResolveParams {
    ResolveParams {
        path: path.to_owned(),
        content,
    }
}

fn text(t: &str) -> ResolvedContent {
    ResolvedContent::Text { text: t.to_owned() }
}

#[test]
fn writes_the_text_exactly_crlf_unicode_then_marks_the_path_resolved() {
    let s = setup(ConflictEntryType::File);
    assert_eq!(
        s.h.describe(&resolve("p", ResolvedContent::Delete))
            .fallback,
        "Resolve p"
    );
    let out = expect_ok(block(
        s.h.execute(&s.r.ctx(), &resolve("dir/file.txt", text("a\r\nü ✓\r\n"))),
    ));
    assert_eq!(
        out,
        ResolvedResult {
            paths: vec!["dir/file.txt".to_owned()],
            remaining: 1,
        }
    );
    assert_eq!(
        s.fs.peek_text("/repo/dir/file.txt").as_deref(),
        Some("a\r\nü ✓\r\n")
    );
    assert_eq!(*s.calls.lock().unwrap(), ["mark dir/file.txt"]);
}

#[test]
fn creates_a_missing_parent_directory_and_deletes_for_a_deletion() {
    let s = setup(ConflictEntryType::File);
    let list2 = shared_list(vec![file("new/dir/f.txt"), file("other.txt")]);
    let h2 = ResolveHandler {
        deps: deps(
            Some(conflict_ports(&list2, &Arc::default())),
            Some(Arc::clone(&s.fs)),
        ),
    };
    expect_ok(block(
        h2.execute(&s.r.ctx(), &resolve("new/dir/f.txt", text("n"))),
    ));
    assert_eq!(s.fs.peek_text("/repo/new/dir/f.txt").as_deref(), Some("n"));
    expect_ok(block(s.h.execute(
        &s.r.ctx(),
        &resolve("dir/file.txt", ResolvedContent::Delete),
    )));
    assert_eq!(s.fs.peek("/repo/dir/file.txt"), None);
}

#[test]
fn refuses_without_a_file_system_for_paths_not_conflicted_and_for_link_conflicts() {
    let s = setup(ConflictEntryType::Symlink);
    let no_fs = ResolveHandler {
        deps: deps(Some(conflict_ports(&s.list, &s.calls)), None),
    };
    expect_err(
        block(no_fs.execute(
            &s.r.ctx(),
            &resolve("dir/file.txt", ResolvedContent::Delete),
        )),
        ErrorCode::Unsupported,
    );
    expect_err(
        block(s.h.execute(&s.r.ctx(), &resolve("nope", ResolvedContent::Delete))),
        ErrorCode::NotFound,
    );
    expect_err(
        block(s.h.execute(&s.r.ctx(), &resolve("dir/file.txt", text("x")))),
        ErrorCode::PreconditionFailed,
    );
    expect_ok(block(s.h.execute(
        &s.r.ctx(),
        &resolve("dir/file.txt", ResolvedContent::Delete),
    )));
    let without_ports = ResolveHandler {
        deps: deps(None, Some(Arc::new(InMemoryFileSystem::new()))),
    };
    expect_err(
        block(without_ports.execute(&s.r.ctx(), &resolve("x", ResolvedContent::Delete))),
        ErrorCode::Unsupported,
    );
}

#[test]
fn refuses_a_path_whose_directory_resolves_outside_the_worktree() {
    let r = repo();
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed_dir("/repo");
    fs.seed_dir("/elsewhere");
    fs.symlink("/repo/dir", "/elsewhere");
    let list = shared_list(vec![file("dir/f.txt")]);
    let h = ResolveHandler {
        deps: deps(
            Some(conflict_ports(&list, &Arc::default())),
            Some(Arc::clone(&fs)),
        ),
    };
    expect_err(
        block(h.execute(&r.ctx(), &resolve("dir/f.txt", text("x")))),
        ErrorCode::InvalidArgument,
    );
    assert_eq!(fs.peek("/elsewhere/f.txt"), None);
}

#[test]
fn passes_file_system_failures_through_writing_nothing_further() {
    let s = setup(ConflictEntryType::File);
    let ctx = s.r.ctx();
    s.fs.fail_next(FileSystemOp::WriteFileAtomic, fake_error(ErrorCode::Io));
    expect_err(
        block(s.h.execute(&ctx, &resolve("dir/file.txt", text("x")))),
        ErrorCode::Io,
    );
    s.fs.fail_next(FileSystemOp::Remove, fake_error(ErrorCode::Io));
    expect_err(
        block(s.h.execute(&ctx, &resolve("dir/file.txt", ResolvedContent::Delete))),
        ErrorCode::Io,
    );
    s.fs.fail_next(FileSystemOp::Realpath, fake_error(ErrorCode::Io));
    expect_err(
        block(s.h.execute(&ctx, &resolve("dir/file.txt", ResolvedContent::Delete))),
        ErrorCode::Io,
    );
    s.fs.fail_next(FileSystemOp::Mkdirp, fake_error(ErrorCode::Io));
    expect_err(
        block(s.h.execute(&ctx, &resolve("dir/file.txt", text("x")))),
        ErrorCode::Io,
    );
    assert!(s.calls.lock().unwrap().is_empty());
    let bare = FakeRepo::bare();
    bare.commit("a", &[]);
    expect_err(
        block(s.h.execute(
            &bare.ctx(),
            &resolve("dir/file.txt", ResolvedContent::Delete),
        )),
        ErrorCode::PreconditionFailed,
    );
}

// --- conflict.markResolved ---

fn mark(paths: &[&str]) -> MarkResolvedParams {
    MarkResolvedParams {
        paths: paths.iter().map(|p| (*p).to_owned()).collect(),
    }
}

#[test]
fn warns_about_leftover_markers_in_text_files_best_effort_and_stages_the_paths() {
    let r = repo();
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed([
        (
            "/repo/marked.txt",
            "a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> x\n",
        ),
        ("/repo/clean.txt", "resolved\n"),
    ]);
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let list = shared_list(vec![
        file("marked.txt"),
        file("clean.txt"),
        file("gone.txt"),
        entry("sub", ConflictEntryType::Submodule),
    ]);
    let h = MarkResolvedHandler {
        deps: deps(Some(conflict_ports(&list, &calls)), Some(Arc::clone(&fs))),
    };
    assert_eq!(
        h.describe(&mark(&["a", "b"])).fallback,
        "Mark 2 file(s) resolved"
    );
    let w = expect_ok(block(h.preconditions(
        &r.ctx(),
        &mark(&["marked.txt", "clean.txt", "gone.txt", "sub"]),
    )));
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].code, "conflict.markersRemain");
    assert_eq!(
        w[0].details.as_ref().unwrap()["paths"],
        WarningDetail::Text("marked.txt".to_owned())
    );
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &mark(&["clean.txt"])))).is_empty());
    expect_err(
        block(h.preconditions(&r.ctx(), &mark(&["zzz"]))),
        ErrorCode::NotFound,
    );
    assert_eq!(
        expect_ok(block(h.execute(&r.ctx(), &mark(&["clean.txt"])))),
        ResolvedResult {
            paths: vec!["clean.txt".to_owned()],
            remaining: 3,
        }
    );
    fs.fail_next(FileSystemOp::Stat, fake_error(ErrorCode::Cancelled));
    expect_err(
        block(h.preconditions(&r.ctx(), &mark(&["marked.txt"]))),
        ErrorCode::Cancelled,
    );
    fs.fail_next(FileSystemOp::Stat, fake_error(ErrorCode::Io));
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &mark(&["marked.txt"])))).is_empty());
}

#[test]
fn skips_the_marker_check_without_a_file_system_and_checks_its_own_preconditions() {
    let r = repo();
    let list = shared_list(vec![file("a")]);
    let h = MarkResolvedHandler {
        deps: deps(Some(conflict_ports(&list, &Arc::default())), None),
    };
    assert!(expect_ok(block(h.preconditions(&r.ctx(), &mark(&["a"])))).is_empty());
    expect_err(
        block(h.preconditions(&FakeRepo::bare().ctx(), &mark(&["a"]))),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(MarkResolvedHandler::default().preconditions(&r.ctx(), &mark(&["a"]))),
        ErrorCode::Unsupported,
    );
    expect_err(
        block(MarkResolvedHandler::default().execute(&r.ctx(), &mark(&["a"]))),
        ErrorCode::Unsupported,
    );
    let failing = PortsBuilder::default()
        .list(|| Err(fake_error(ErrorCode::Io)))
        .mark(|_| Err(fake_error(ErrorCode::GitFailed)))
        .build();
    let hf = MarkResolvedHandler {
        deps: deps(Some(failing), None),
    };
    expect_err(
        block(hf.preconditions(&r.ctx(), &mark(&["a"]))),
        ErrorCode::Io,
    );
    expect_err(
        block(hf.execute(&r.ctx(), &mark(&["a"]))),
        ErrorCode::GitFailed,
    );
}
