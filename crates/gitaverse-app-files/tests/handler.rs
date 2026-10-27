//! Port of `files/handler.test.ts`: the `file.write` handler against an in-memory file system
//! and scripted write ports: schema, static contract, preconditions (symlinks, stale versions,
//! encoding), execution with staging and rollback, and the compare-and-swap refusals and
//! restore paths of undo and redo.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitaverse_app_commands::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandHandler, RecordedMessage,
    RefsMode, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_app_files::files_internal::{FileWriteHandler, file_write_handler};
use gitaverse_app_files::{
    ExpectedVersion, FileVersion, FileWriteParams, WorkingFileHandlerDeps, WritableEncoding,
    WriteEol, WrittenFile, file_fingerprint, parse_file_write_params,
};
use gitaverse_application_testing::local::{
    DONE, UnitContext, UnitOptions, commit_files, repo_builder, unit_context,
};
use gitaverse_domain::{ChangeArea, HeadState, Oid, RepoPath, Revspec};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, MessageParam};
use gitaverse_ports::{
    FileKind, FileSystemPort, PathSelection, PathSides, Pathspec, ReadTreeOptions, RemoveOptions,
};
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};
use serde_json::{Value, json};
use support::{HookedFs, block, error, error_of, failure, o, value_of};

fn base() -> FileWriteParams {
    FileWriteParams {
        path: "a.txt".to_owned(),
        content: "new\n".to_owned(),
        encoding: WritableEncoding::Utf8,
        eol: WriteEol::Keep,
        bom: false,
        stage: false,
        expected: ExpectedVersion::Any,
    }
}

fn with_path(path: &str) -> FileWriteParams {
    FileWriteParams {
        path: path.to_owned(),
        ..base()
    }
}

fn staged() -> FileWriteParams {
    FileWriteParams {
        stage: true,
        ..base()
    }
}

struct Setup {
    c: UnitContext,
    fs: Arc<InMemoryFileSystem>,
    hooked: Arc<HookedFs>,
    h: FileWriteHandler,
    head: HeadState,
}

impl Setup {
    fn ctx(&self) -> &gitaverse_app_commands::CommandContext {
        &self.c.ctx
    }

    fn handler(&self, max: u64) -> FileWriteHandler {
        file_write_handler(&WorkingFileHandlerDeps {
            fs: Arc::clone(&self.hooked) as Arc<dyn FileSystemPort>,
            max_file_bytes: Some(max),
        })
    }

    fn put(&self, path: &str, text: &str) {
        self.fs.seed_file(path, text);
    }

    fn text(&self, path: &str) -> Option<String> {
        self.fs.peek_text(path)
    }

    fn paths(&self) -> Vec<String> {
        self.fs.list().into_iter().map(|e| e.path).collect()
    }
}

async fn setup_with(max_file_bytes: Option<u64>) -> Setup {
    let c = unit_context(
        Some(
            repo_builder()
                .commit("a", commit_files(&[("a.txt", "old\n")]))
                .build(),
        ),
        UnitOptions::default(),
    )
    .await;
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed_dir("/repo");
    fs.seed_dir("/outside");
    fs.seed([("/repo/a.txt", "old\n")]);
    let hooked = Arc::new(HookedFs::new(Arc::clone(&fs)));
    let h = file_write_handler(&WorkingFileHandlerDeps {
        fs: Arc::clone(&hooked) as Arc<dyn FileSystemPort>,
        max_file_bytes,
    });
    let head = c
        .ctx
        .engine
        .discovery
        .head(c.ctx.info(), &CallOptions::default())
        .await
        .expect("no head");
    Setup {
        c,
        fs,
        hooked,
        h,
        head,
    }
}

async fn setup() -> Setup {
    setup_with(None).await
}

fn snapshot(head: &HeadState) -> RepoSnapshot {
    RepoSnapshot {
        id: "snap".to_owned(),
        worktree: RepoPath::parse("/repo").unwrap(),
        head: head.clone(),
        refs: o("c"),
        refs_mode: RefsMode::List,
        index_tree: None,
        index_captured: false,
        backup: None,
        backup_paths: Vec::new(),
        at: 0,
        commit: o("d"),
        warnings: Vec::new(),
    }
}

fn warning(code: &str) -> Warning {
    Warning::new(code, RecordedMessage::new("x", "x"))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the scripted value is the port's Result"
)]
fn ok_tree(oid: &Oid) -> gitaverse_kernel::Result<Oid> {
    Ok(oid.clone())
}

fn old_bytes() -> &'static [u8] {
    b"old\n"
}

fn new_bytes() -> &'static [u8] {
    b"new\n"
}

fn key_of(e: &AppError) -> String {
    e.message().key.to_string()
}

fn detail<'a>(e: &'a AppError, key: &str) -> Option<&'a str> {
    if key == "path" {
        return e.details().path();
    }
    e.details().get(key).and_then(|v| v.as_str())
}

// schema

#[test]
fn schema_fills_the_defaults_and_keeps_expected() {
    let r = parse_file_write_params(
        &json!({ "path": "a", "content": "", "encoding": "utf-8", "eol": "lf" }),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&r).unwrap(),
        json!({ "path": "a", "content": "", "encoding": "utf-8", "eol": "lf", "bom": false, "stage": false })
    );
    let e = parse_file_write_params(&json!({
        "path": "a", "content": "x", "encoding": "latin1", "eol": "keep",
        "expected": { "mtimeMs": 1.5, "size": 0 }
    }))
    .unwrap();
    assert_eq!(
        e.expected,
        ExpectedVersion::Version(FileVersion {
            mtime_ms: 1.5,
            size: 0
        })
    );
    let n = parse_file_write_params(
        &json!({ "path": "a", "content": "x", "encoding": "utf-8", "eol": "lf", "expected": null }),
    )
    .unwrap();
    assert_eq!(n.expected, ExpectedVersion::Absent);
    assert_eq!(
        serde_json::to_value(&n).unwrap()["expected"],
        Value::Null,
        "null stays null in the journal"
    );
}

#[test]
fn schema_rejects_what_must_never_reach_the_handler() {
    let ok1 = json!({ "path": "a", "content": "x", "encoding": "utf-8", "eol": "lf" });
    let with = |key: &str, v: Value| {
        let mut x = ok1.clone();
        x[key] = v;
        x
    };
    for bad in [
        json!({}),
        with("path", json!("../x")),
        with("path", json!("/abs")),
        with("path", json!("a\u{0}b")),
        with("path", json!("")),
        with("path", json!("x".repeat(4097))),
        with("content", json!(5)),
        with("encoding", json!("binary")),
        with("encoding", json!("utf8")),
        with("eol", json!("cr")),
        with("stage", json!("yes")),
        // JSON has no NaN: `json!(f64::NAN)` is `null`, which a number field refuses too.
        with("expected", json!({ "mtimeMs": f64::NAN, "size": 1 })),
        with("expected", json!({ "mtimeMs": 1, "size": -1 })),
        with("expected", json!({ "mtimeMs": 1, "size": 1.5 })),
        with("expected", json!(7)),
    ] {
        assert!(parse_file_write_params(&bad).is_err(), "{bad}");
    }
}

#[test]
fn schema_rejects_a_non_finite_modification_time_in_typed_parameters() {
    let s = block(setup());
    let p = FileWriteParams {
        expected: ExpectedVersion::Version(FileVersion {
            mtime_ms: f64::NAN,
            size: 1,
        }),
        ..base()
    };
    assert_eq!(s.h.validate(&p).len(), 1);
    assert!(s.h.validate(&base()).is_empty());
    block(s.c.dispose());
}

// static contract

#[test]
fn is_an_undoable_local_queued_only_command_usable_during_an_operation() {
    block(async {
        let s = setup().await;
        assert_eq!(s.h.command_type(), "file.write");
        assert_eq!(s.h.category(), CommandCategory::Local);
        assert!(s.h.undoable());
        assert_eq!(s.h.cancellable(), CancellationClass::QueuedOnly);
        assert_eq!(s.h.allow_during_operation(), AllowDuringOperation::Any);
        assert!(s.h.has_undo() && s.h.has_redo());
        s.c.dispose().await;
    });
}

#[test]
fn touches_the_index_only_when_staging_never_refs_and_backs_up_the_file() {
    block(async {
        let s = setup().await;
        assert_eq!(s.h.touches(&base()), vec![ChangeArea::Worktree]);
        assert_eq!(
            s.h.touches(&staged()),
            vec![ChangeArea::Worktree, ChangeArea::Index]
        );
        assert_eq!(s.h.refs_touched(&base()), RefsTouched::Names(Vec::new()));
        assert_eq!(
            s.h.discards_worktree(&with_path("src/x.ts")),
            Some(vec![Pathspec::new("src/x.ts")])
        );
        assert!(s.h.discards_ignored(&base()));
        let d = s.h.describe(&with_path("src/x.ts"));
        assert_eq!(d.key, "files.write.describe");
        assert_eq!(d.fallback, "Save src/x.ts");
        assert_eq!(
            d.param("path"),
            Some(&MessageParam::Text("src/x.ts".to_owned()))
        );
        assert_eq!(
            d,
            Message::new("files.write.describe", "Save src/x.ts").with_param("path", "src/x.ts")
        );
        s.c.dispose().await;
    });
}

// preconditions

#[test]
fn accepts_a_plain_overwrite_and_a_new_file() {
    block(async {
        let s = setup().await;
        assert!(value_of(s.h.preconditions(s.ctx(), &base()).await).is_empty());
        assert!(
            value_of(
                s.h.preconditions(s.ctx(), &with_path("new/dir/b.txt"))
                    .await
            )
            .is_empty()
        );
        s.c.dispose().await;
    });
}

#[test]
fn refuses_symbolic_links_escapes_directories_and_git() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/outside/s.txt", "s")]);
        s.fs.symlink("/repo/ln.txt", "/repo/a.txt");
        s.fs.symlink("/repo/out", "/outside");
        s.fs.seed_dir("/repo/d");
        let key = |path: &str| {
            let p = with_path(path);
            let h = &s.h;
            let ctx = s.ctx();
            async move { key_of(&error_of(h.preconditions(ctx, &p).await)) }
        };
        assert_eq!(key("ln.txt").await, "files.symlink");
        assert_eq!(key("out/s.txt").await, "files.path.escape");
        assert_eq!(key("out/new.txt").await, "files.path.escape");
        let d = key("d").await;
        assert!(d == "files.notAFile" || d.starts_with("files.path"), "{d}");
        assert_eq!(key(".git/config").await, "files.path.gitDir");
        assert!(key("../x").await.starts_with("files.path"));
        s.c.dispose().await;
    });
}

#[test]
fn refuses_text_the_encoding_cannot_hold_and_content_over_the_cap() {
    block(async {
        let s = setup_with(Some(4)).await;
        let latin = FileWriteParams {
            content: "日本".to_owned(),
            encoding: WritableEncoding::Latin1,
            ..base()
        };
        assert_eq!(
            key_of(&error_of(s.h.preconditions(s.ctx(), &latin).await)),
            "files.unencodable"
        );
        let big = FileWriteParams {
            content: "12345".to_owned(),
            ..base()
        };
        assert_eq!(
            key_of(&error_of(s.h.preconditions(s.ctx(), &big).await)),
            "files.tooLarge"
        );
        s.c.dispose().await;
    });
}

fn expecting(v: Option<FileVersion>) -> FileWriteParams {
    FileWriteParams {
        expected: ExpectedVersion::from(v),
        ..base()
    }
}

#[test]
fn stale_detection_passes_when_size_and_mtime_match_fails_when_either_differs() {
    block(async {
        let s = setup().await;
        let st = value_of(
            s.fs.stat(std::path::Path::new("/repo/a.txt"), &CallOptions::default())
                .await,
        )
        .expect("missing");
        let expected = FileVersion::of(st.mtime_ms, st.size);
        assert!(value_of(s.h.preconditions(s.ctx(), &expecting(Some(expected))).await).is_empty());
        let mtime = error_of(
            s.h.preconditions(
                s.ctx(),
                &expecting(Some(FileVersion {
                    mtime_ms: expected.mtime_ms + 1.0,
                    ..expected
                })),
            )
            .await,
        );
        assert_eq!(mtime.code(), ErrorCode::Stale);
        assert!(!mtime.is_retryable());
        assert_eq!(detail(&mtime, "what"), Some("modified"));
        let size = error_of(
            s.h.preconditions(
                s.ctx(),
                &expecting(Some(FileVersion {
                    size: expected.size + 1,
                    ..expected
                })),
            )
            .await,
        );
        assert_eq!(detail(&size, "what"), Some("modified"));
        s.c.dispose().await;
    });
}

#[test]
fn stale_detection_detects_deletion_and_creation() {
    block(async {
        let s = setup().await;
        let gone = error_of(
            s.h.preconditions(
                s.ctx(),
                &FileWriteParams {
                    path: "gone.txt".to_owned(),
                    ..expecting(Some(FileVersion {
                        mtime_ms: 0.0,
                        size: 1,
                    }))
                },
            )
            .await,
        );
        assert_eq!(gone.code(), ErrorCode::Stale);
        assert_eq!(detail(&gone, "what"), Some("deleted"));
        let created = error_of(s.h.preconditions(s.ctx(), &expecting(None)).await);
        assert_eq!(created.code(), ErrorCode::Stale);
        assert_eq!(detail(&created, "what"), Some("created"));
        assert_eq!(detail(&created, "path"), Some("a.txt"));
        let fresh = FileWriteParams {
            path: "fresh.txt".to_owned(),
            ..expecting(None)
        };
        assert!(value_of(s.h.preconditions(s.ctx(), &fresh).await).is_empty());
        s.c.dispose().await;
    });
}

#[test]
fn stale_detection_is_skipped_when_no_version_is_expected() {
    block(async {
        let s = setup().await;
        s.put("/repo/a.txt", "changed externally");
        assert!(value_of(s.h.preconditions(s.ctx(), &base()).await).is_empty());
        s.c.dispose().await;
    });
}

// execute

#[test]
fn overwrites_a_file_and_reports_what_changed() {
    block(async {
        let s = setup().await;
        let r = value_of(s.h.execute(s.ctx(), &base()).await);
        assert_eq!(s.text("/repo/a.txt").as_deref(), Some("new\n"));
        assert_eq!(r.path, "a.txt");
        assert!(!r.created && r.changed && !r.staged);
        assert_eq!(r.bytes, 4);
        assert!(r.created_dirs.is_empty());
        assert_eq!(r.before, Some(file_fingerprint(old_bytes())));
        assert_eq!(r.after, file_fingerprint(new_bytes()));
        assert_eq!(r.index_after, None);
        assert_eq!(r.version.size, 4);
        s.c.dispose().await;
    });
}

#[test]
fn creates_a_file_with_its_missing_directories_and_lists_them() {
    block(async {
        let s = setup().await;
        let r = value_of(s.h.execute(s.ctx(), &with_path("x/y/z.txt")).await);
        assert_eq!(s.text("/repo/x/y/z.txt").as_deref(), Some("new\n"));
        assert!(r.created);
        assert_eq!(r.before, None);
        assert_eq!(r.created_dirs, vec!["x", "x/y"]);
        s.c.dispose().await;
    });
}

#[test]
fn leaves_the_file_alone_when_the_bytes_are_identical() {
    block(async {
        let s = setup().await;
        let before = s.fs.writes().len();
        let p = FileWriteParams {
            content: "old\n".to_owned(),
            ..base()
        };
        let r = value_of(s.h.execute(s.ctx(), &p).await);
        assert_eq!(s.fs.writes().len(), before);
        assert!(!r.changed);
        assert_eq!(r.before.as_deref(), Some(r.after.as_str()));
        s.c.dispose().await;
    });
}

#[test]
fn applies_encoding_bom_and_line_endings() {
    block(async {
        let s = setup().await;
        let p = FileWriteParams {
            content: "a\nb".to_owned(),
            encoding: WritableEncoding::Utf16Be,
            eol: WriteEol::Crlf,
            bom: true,
            ..base()
        };
        value_of(s.h.execute(s.ctx(), &p).await);
        assert_eq!(
            s.fs.peek("/repo/a.txt").unwrap(),
            vec![0xfe, 0xff, 0, 0x61, 0, 0x0d, 0, 0x0a, 0, 0x62]
        );
        s.c.dispose().await;
    });
}

#[test]
fn stages_the_file_by_literal_path_and_records_the_resulting_index_tree() {
    block(async {
        let s = setup().await;
        let tree = o("1");
        s.c.write.working_tree.expect_call("stage").returns(DONE);
        s.c.write
            .ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&tree));
        let p = FileWriteParams {
            stage: true,
            ..with_path("dir/ü file.txt")
        };
        let r = value_of(s.h.execute(s.ctx(), &p).await);
        let calls = s.c.write.working_tree.calls_to("stage");
        assert_eq!(
            calls[0].get::<PathSelection>(1),
            Some(&PathSelection::Paths(vec![Pathspec::new("dir/ü file.txt")]))
        );
        assert!(r.staged);
        assert_eq!(r.index_after.as_deref(), Some(tree.as_str()));
        s.c.dispose().await;
    });
}

#[test]
fn records_no_index_tree_when_the_index_cannot_be_written_unmerged_paths_remain() {
    block(async {
        let s = setup().await;
        s.c.write.working_tree.expect_call("stage").returns(DONE);
        s.c.write
            .ref_update
            .expect_call("write_tree")
            .returns(failure::<Oid>(ErrorCode::Conflict));
        assert_eq!(
            value_of(s.h.execute(s.ctx(), &staged()).await).index_after,
            None
        );
        s.c.dispose().await;
    });
}

#[test]
fn failures_rolls_an_overwritten_file_back_when_staging_fails_and_reports_the_staging_error() {
    block(async {
        let s = setup().await;
        s.c.write
            .working_tree
            .expect_call("stage")
            .returns(failure::<()>(ErrorCode::IndexLocked));
        let e = error_of(s.h.execute(s.ctx(), &staged()).await);
        assert_eq!(s.text("/repo/a.txt").as_deref(), Some("old\n"));
        assert_eq!(e.code(), ErrorCode::IndexLocked);
        assert!(e.is_retryable());
        assert_eq!(key_of(&e), "files.stageFailed");
        assert_eq!(detail(&e, "rollback"), Some("ok"));
        assert_eq!(detail(&e, "path"), Some("a.txt"));
        assert_eq!(detail(&e, "reason"), Some("test.failure"));
        s.c.dispose().await;
    });
}

#[test]
fn failures_removes_a_newly_created_file_and_its_directories_when_staging_fails() {
    block(async {
        let s = setup().await;
        s.c.write
            .working_tree
            .expect_call("stage")
            .returns(failure::<()>(ErrorCode::GitFailed));
        let p = FileWriteParams {
            stage: true,
            ..with_path("p/q/new.txt")
        };
        error_of(s.h.execute(s.ctx(), &p).await);
        assert!(!s.paths().contains(&"/repo/p".to_owned()));
        assert_eq!(s.fs.peek("/repo/p/q/new.txt"), None);
        s.c.dispose().await;
    });
}

#[test]
fn failures_reports_a_failed_rollback() {
    block(async {
        let s = setup().await;
        s.c.write
            .working_tree
            .expect_call("stage")
            .returns(failure::<()>(ErrorCode::IndexLocked));
        s.hooked
            .on_write(|_, n| (n != 1).then(|| error(ErrorCode::Io)));
        let e = error_of(s.h.execute(s.ctx(), &staged()).await);
        assert_eq!(detail(&e, "rollback"), Some("failed"));
        // The new content stays, so the user does not lose the save either.
        assert_eq!(s.text("/repo/a.txt").as_deref(), Some("new\n"));
        s.c.dispose().await;
    });
}

#[test]
fn failures_leaves_nothing_behind_when_the_write_itself_fails() {
    block(async {
        let s = setup().await;
        s.fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
        let e = error_of(s.h.execute(s.ctx(), &with_path("n/m/f.txt")).await);
        assert_eq!(e.code(), ErrorCode::Io);
        assert!(!s.paths().contains(&"/repo/n".to_owned()));
        s.fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
        error_of(s.h.execute(s.ctx(), &base()).await);
        assert_eq!(s.text("/repo/a.txt").as_deref(), Some("old\n"));
        s.c.dispose().await;
    });
}

#[test]
fn failures_passes_a_directory_creation_failure_through() {
    block(async {
        let s = setup().await;
        s.fs.fail_next(FileSystemOp::Mkdirp, ErrorCode::Io);
        assert_eq!(
            error_of(s.h.execute(s.ctx(), &with_path("d/e.txt")).await).code(),
            ErrorCode::Io
        );
        s.c.dispose().await;
    });
}

#[test]
fn failures_refuses_to_overwrite_a_file_above_the_cap() {
    block(async {
        let s = setup_with(Some(6)).await;
        s.put("/repo/big.txt", &"x".repeat(7));
        assert_eq!(
            key_of(&error_of(s.h.execute(s.ctx(), &with_path("big.txt")).await)),
            "files.tooLarge"
        );
        s.c.dispose().await;
    });
}

#[test]
fn failures_refuses_a_directory_or_special_target() {
    block(async {
        let s = setup().await;
        s.fs.seed_dir("/repo/dir");
        assert_eq!(
            error_of(s.h.execute(s.ctx(), &with_path("dir")).await).code(),
            ErrorCode::InvalidArgument
        );
        s.c.dispose().await;
    });
}

// undo

struct AfterWrite {
    s: Setup,
    p: FileWriteParams,
    r: WrittenFile,
    stage_tree: Oid,
}

async fn after_write(p: FileWriteParams) -> AfterWrite {
    let s = setup().await;
    let stage_tree = o("2");
    if p.stage {
        s.c.write.working_tree.expect_call("stage").returns(DONE);
        s.c.write
            .ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&stage_tree));
    }
    let r = value_of(s.h.execute(s.ctx(), &p).await);
    AfterWrite {
        s,
        p,
        r,
        stage_tree,
    }
}

impl AfterWrite {
    async fn undo(&self, snap: &RepoSnapshot) -> gitaverse_kernel::Result<()> {
        self.s.h.undo(self.s.ctx(), &self.p, snap, &self.r).await
    }

    fn snap(&self) -> RepoSnapshot {
        snapshot(&self.s.head)
    }
}

#[test]
fn undo_restores_a_dirty_file_from_the_backup_commit() {
    block(async {
        let a = after_write(base()).await;
        let backup = o("b");
        a.s.c
            .write
            .working_tree
            .expect_call("restore")
            .returns(DONE);
        let snap = RepoSnapshot {
            backup: Some(backup.clone()),
            backup_paths: vec!["a.txt".to_owned()],
            ..a.snap()
        };
        value_of(a.undo(&snap).await);
        let call = &a.s.c.write.working_tree.calls_to("restore")[0];
        assert_eq!(call.get::<Revspec>(1), Some(&Revspec::from(backup)));
        assert_eq!(
            call.get::<Vec<Pathspec>>(2),
            Some(&vec![Pathspec::new("a.txt")])
        );
        assert_eq!(
            call.get::<PathSides>(3),
            Some(&PathSides {
                staged: false,
                worktree: true
            })
        );
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_checks_a_clean_file_out_from_the_index_when_it_was_not_in_the_backup() {
    block(async {
        let a = after_write(base()).await;
        a.s.c
            .write
            .working_tree
            .expect_call("discard")
            .returns(DONE);
        value_of(a.undo(&a.snap()).await);
        let call = &a.s.c.write.working_tree.calls_to("discard")[0];
        assert_eq!(
            call.get::<Vec<Pathspec>>(1),
            Some(&vec![Pathspec::new("a.txt")])
        );
        assert_eq!(
            call.get::<PathSides>(2),
            Some(&PathSides {
                staged: false,
                worktree: true
            })
        );
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_deletes_a_created_file_and_the_directories_the_save_created() {
    block(async {
        let a = after_write(with_path("m/n/f.txt")).await;
        value_of(a.undo(&a.snap()).await);
        assert_eq!(a.s.fs.peek("/repo/m/n/f.txt"), None);
        assert!(!a.s.paths().contains(&"/repo/m".to_owned()));
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_keeps_a_created_directory_that_has_other_content_now() {
    block(async {
        let a = after_write(with_path("m/f.txt")).await;
        a.s.put("/repo/m/other.txt", "mine");
        value_of(a.undo(&a.snap()).await);
        assert_eq!(a.s.fs.peek("/repo/m/f.txt"), None);
        assert_eq!(a.s.text("/repo/m/other.txt").as_deref(), Some("mine"));
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_does_nothing_to_the_file_when_the_save_changed_nothing() {
    block(async {
        let a = after_write(FileWriteParams {
            content: "old\n".to_owned(),
            ..base()
        })
        .await;
        let writes = a.s.fs.writes().len();
        value_of(a.undo(&a.snap()).await);
        assert_eq!(a.s.fs.writes().len(), writes);
        assert_eq!(a.s.text("/repo/a.txt").as_deref(), Some("old\n"));
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_refuses_when_the_file_was_edited_after_the_save() {
    block(async {
        let a = after_write(base()).await;
        a.s.put("/repo/a.txt", "edited since");
        let e = error_of(a.undo(&a.snap()).await);
        assert_eq!(e.code(), ErrorCode::UndoConflict);
        assert_eq!(detail(&e, "what"), Some("file"));
        assert_eq!(a.s.text("/repo/a.txt").as_deref(), Some("edited since"));
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_refuses_when_the_file_was_deleted_after_the_save() {
    block(async {
        let a = after_write(base()).await;
        value_of(
            a.s.fs
                .remove(
                    std::path::Path::new("/repo/a.txt"),
                    &RemoveOptions { recursive: false },
                    &CallOptions::default(),
                )
                .await,
        );
        assert_eq!(
            error_of(a.undo(&a.snap()).await).code(),
            ErrorCode::UndoConflict
        );
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_refuses_when_head_moved() {
    block(async {
        let a = after_write(base()).await;
        let moved = HeadState {
            oid: Some(o("9")),
            ..a.s.head.clone()
        };
        let e = error_of(a.undo(&snapshot(&moved)).await);
        assert_eq!(e.code(), ErrorCode::UndoConflict);
        assert_eq!(detail(&e, "what"), Some("head"));
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_refuses_without_a_backup_when_one_was_needed_but_not_taken() {
    block(async {
        let a = after_write(base()).await;
        for code in ["undo.backupTooLarge", "undo.backupUnavailable"] {
            let snap = RepoSnapshot {
                warnings: vec![warning(code)],
                ..a.snap()
            };
            assert_eq!(
                key_of(&error_of(a.undo(&snap).await)),
                "files.undo.noBackup"
            );
        }
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_does_not_need_a_backup_for_a_created_file_or_a_no_op_save() {
    block(async {
        let created = after_write(with_path("fresh.txt")).await;
        let snap = RepoSnapshot {
            warnings: vec![warning("undo.backupTooLarge")],
            ..created.snap()
        };
        value_of(created.undo(&snap).await);
        created.s.c.dispose().await;
        let noop = after_write(FileWriteParams {
            content: "old\n".to_owned(),
            ..base()
        })
        .await;
        let snap = RepoSnapshot {
            warnings: vec![warning("undo.backupTooLarge")],
            ..noop.snap()
        };
        value_of(noop.undo(&snap).await);
        noop.s.c.dispose().await;
    });
}

#[test]
fn undo_with_staging_restores_the_index_from_the_snapshot_before_the_file() {
    block(async {
        let a = after_write(staged()).await;
        let before = o("3");
        let w = &a.s.c.write;
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&a.stage_tree));
        w.ref_update.expect_call("read_tree").returns(DONE);
        w.working_tree.expect_call("discard").returns(DONE);
        let snap = RepoSnapshot {
            index_captured: true,
            index_tree: Some(before.clone()),
            ..a.snap()
        };
        value_of(a.undo(&snap).await);
        let rt = &w.ref_update.calls_to("read_tree")[0];
        assert_eq!(rt.get::<Revspec>(1), Some(&Revspec::from(before)));
        assert_eq!(
            rt.get::<ReadTreeOptions>(2),
            Some(&ReadTreeOptions {
                reset: true,
                index_file: None
            })
        );
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_with_staging_refuses_when_the_index_changed_since_the_save() {
    block(async {
        let a = after_write(staged()).await;
        let w = &a.s.c.write;
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&o("4")));
        let snap = RepoSnapshot {
            index_captured: true,
            index_tree: Some(o("3")),
            ..a.snap()
        };
        let e = error_of(a.undo(&snap).await);
        assert_eq!(e.code(), ErrorCode::UndoConflict);
        assert_eq!(detail(&e, "what"), Some("index"));
        assert!(w.ref_update.calls_to("read_tree").is_empty());
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_with_staging_refuses_when_the_snapshot_could_not_capture_the_index_unmerged() {
    block(async {
        let a = after_write(staged()).await;
        let e = error_of(a.undo(&a.snap()).await);
        assert_eq!(key_of(&e), "files.undo.noIndex");
        assert!(a.s.c.write.ref_update.calls_to("read_tree").is_empty());
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_with_staging_is_repeatable_after_a_partial_failure_index_restored_file_not_yet() {
    block(async {
        let a = after_write(staged()).await;
        let before = o("3");
        let snap = RepoSnapshot {
            index_captured: true,
            index_tree: Some(before.clone()),
            ..a.snap()
        };
        let w = &a.s.c.write;
        // First attempt: the index is restored, the checkout of the file fails.
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&a.stage_tree));
        w.ref_update.expect_call("read_tree").returns(DONE);
        w.working_tree
            .expect_call("discard")
            .returns(failure::<()>(ErrorCode::Io));
        assert_eq!(error_of(a.undo(&snap).await).code(), ErrorCode::Io);
        // Second attempt: the index already equals the snapshot's; the file still holds the save.
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&before));
        w.ref_update.expect_call("read_tree").returns(DONE);
        w.working_tree.expect_call("discard").returns(DONE);
        value_of(a.undo(&snap).await);
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_passes_a_restore_failure_through() {
    block(async {
        let a = after_write(base()).await;
        a.s.c
            .write
            .working_tree
            .expect_call("discard")
            .returns(failure::<()>(ErrorCode::GitFailed));
        assert_eq!(
            error_of(a.undo(&a.snap()).await).code(),
            ErrorCode::GitFailed
        );
        a.s.c.dispose().await;
    });
}

#[test]
fn undo_is_idempotent_for_a_file_that_is_already_back_to_its_earlier_state() {
    block(async {
        let a = after_write(base()).await;
        a.s.put("/repo/a.txt", "old\n");
        a.s.c
            .write
            .working_tree
            .expect_call("discard")
            .returns(DONE);
        value_of(a.undo(&a.snap()).await);
        a.s.c.dispose().await;
    });
}

// guards that only redo can reach

#[test]
fn refuses_content_over_the_cap_when_redo_writes_again() {
    block(async {
        let s = setup().await;
        let r = value_of(s.h.execute(s.ctx(), &base()).await);
        let small = s.handler(2);
        s.put("/repo/a.txt", "old\n");
        let snap = snapshot(&s.head);
        // The file is above the new cap too, so reading it back for the compare-and-swap fails
        // first.
        assert_eq!(
            key_of(&error_of(small.redo(s.ctx(), &base(), &snap, &r).await)),
            "files.tooLarge"
        );
        s.c.dispose().await;
    });
}

#[test]
fn refuses_over_cap_content_on_a_file_that_does_not_exist_yet() {
    block(async {
        let s = setup().await;
        let p = with_path("n.txt");
        let r = value_of(s.h.execute(s.ctx(), &p).await);
        value_of(
            s.fs.remove(
                std::path::Path::new("/repo/n.txt"),
                &RemoveOptions { recursive: false },
                &CallOptions::default(),
            )
            .await,
        );
        let small = s.handler(2);
        assert_eq!(
            key_of(&error_of(
                small.redo(s.ctx(), &p, &snapshot(&s.head), &r).await
            )),
            "files.tooLarge"
        );
        s.c.dispose().await;
    });
}

#[test]
fn falls_back_to_the_written_size_when_the_file_cannot_be_stat_ed_after_the_write() {
    block(async {
        let s = setup().await;
        let written = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&written);
        s.hooked
            .after_write(move |_| flag.store(true, Ordering::SeqCst));
        let flag = Arc::clone(&written);
        s.hooked
            .on_stat(move |_, _, _| flag.load(Ordering::SeqCst).then_some(Ok(None)));
        let r = value_of(s.h.execute(s.ctx(), &base()).await);
        assert_eq!(
            r.version,
            FileVersion {
                mtime_ms: 0.0,
                size: 4
            }
        );
        s.c.dispose().await;
    });
}

// redo

struct Undone {
    s: Setup,
    p: FileWriteParams,
    r: WrittenFile,
    snap: RepoSnapshot,
}

async fn undone(p: FileWriteParams) -> Undone {
    let s = setup().await;
    if p.stage {
        s.c.write.working_tree.expect_call("stage").returns(DONE);
        s.c.write
            .ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&o("2")));
    }
    let r = value_of(s.h.execute(s.ctx(), &p).await);
    // Put the file back to what it was, as undo would.
    if r.before.is_none() {
        value_of(
            s.fs.remove(
                std::path::Path::new("/repo/a.txt"),
                &RemoveOptions { recursive: false },
                &CallOptions::default(),
            )
            .await,
        );
    } else {
        s.put("/repo/a.txt", "old\n");
    }
    let snap = snapshot(&s.head);
    Undone { s, p, r, snap }
}

impl Undone {
    async fn redo(&self, snap: &RepoSnapshot) -> gitaverse_kernel::Result<WrittenFile> {
        self.s.h.redo(self.s.ctx(), &self.p, snap, &self.r).await
    }
}

#[test]
fn redo_writes_the_content_again_and_keeps_the_original_description_of_the_save() {
    block(async {
        let u = undone(base()).await;
        let again = value_of(u.redo(&u.snap).await);
        assert_eq!(u.s.text("/repo/a.txt").as_deref(), Some("new\n"));
        assert!(!again.created && again.changed);
        assert_eq!(again.before, u.r.before);
        assert_eq!(again.after, u.r.after);
        u.s.c.dispose().await;
    });
}

#[test]
fn redo_recreates_a_file_the_save_created_with_its_directories() {
    block(async {
        let u = undone(with_path("k/l.txt")).await;
        value_of(
            u.s.fs
                .remove(
                    std::path::Path::new("/repo/k"),
                    &RemoveOptions { recursive: true },
                    &CallOptions::default(),
                )
                .await,
        );
        let again = value_of(u.redo(&u.snap).await);
        assert_eq!(u.s.text("/repo/k/l.txt").as_deref(), Some("new\n"));
        assert!(again.created);
        assert_eq!(again.created_dirs, vec!["k"]);
        u.s.c.dispose().await;
    });
}

#[test]
fn redo_does_not_apply_the_stale_check_of_the_original_save() {
    block(async {
        let u = undone(expecting(Some(FileVersion {
            mtime_ms: -1.0,
            size: 0,
        })))
        .await;
        value_of(u.redo(&u.snap).await);
        u.s.c.dispose().await;
    });
}

#[test]
fn redo_refuses_when_the_file_was_edited_between_undo_and_redo_and_when_head_moved() {
    block(async {
        let u = undone(base()).await;
        u.s.put("/repo/a.txt", "someone else");
        let e = error_of(u.redo(&u.snap).await);
        assert_eq!(e.code(), ErrorCode::UndoConflict);
        assert_eq!(detail(&e, "what"), Some("file"));
        assert_eq!(u.s.text("/repo/a.txt").as_deref(), Some("someone else"));
        u.s.put("/repo/a.txt", "old\n");
        let moved = snapshot(&HeadState {
            oid: Some(o("9")),
            ..u.s.head.clone()
        });
        assert_eq!(
            detail(&error_of(u.redo(&moved).await), "what"),
            Some("head")
        );
        u.s.c.dispose().await;
    });
}

#[test]
fn redo_stages_again_and_refuses_when_the_index_changed() {
    block(async {
        let u = undone(staged()).await;
        let before = o("3");
        let snap = RepoSnapshot {
            index_captured: true,
            index_tree: Some(before.clone()),
            ..u.snap.clone()
        };
        let w = &u.s.c.write;
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&o("7")));
        assert_eq!(
            detail(&error_of(u.redo(&snap).await), "what"),
            Some("index")
        );
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&before));
        w.working_tree.expect_call("stage").returns(DONE);
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&o("2")));
        value_of(u.redo(&snap).await);
        assert_eq!(w.working_tree.calls_to("stage").len(), 2);
        u.s.c.dispose().await;
    });
}

#[test]
fn redo_rolls_back_when_staging_fails_during_redo() {
    block(async {
        let u = undone(staged()).await;
        let w = &u.s.c.write;
        w.ref_update
            .expect_call("write_tree")
            .returns(ok_tree(&o("2")));
        w.working_tree
            .expect_call("stage")
            .returns(failure::<()>(ErrorCode::IndexLocked));
        assert_eq!(
            error_of(u.redo(&u.snap).await).code(),
            ErrorCode::IndexLocked
        );
        assert_eq!(u.s.text("/repo/a.txt").as_deref(), Some("old\n"));
        u.s.c.dispose().await;
    });
}

/// §13.4: a handler's result survives the JSON round trip the journal makes.
#[test]
fn the_result_survives_a_json_round_trip() {
    block(async {
        let a = after_write(staged()).await;
        let json = serde_json::to_value(&a.r).unwrap();
        assert_eq!(json["indexAfter"], json!(o("2").as_str()));
        assert_eq!(json["createdDirs"], json!([]));
        let back: WrittenFile = serde_json::from_value(json).unwrap();
        assert_eq!(back, a.r);
        let created = after_write(with_path("q/new.txt")).await;
        let json = serde_json::to_value(&created.r).unwrap();
        assert_eq!(json["before"], Value::Null);
        assert_eq!(
            serde_json::from_value::<WrittenFile>(json).unwrap(),
            created.r
        );
        let p = serde_json::to_value(expecting(None)).unwrap();
        assert_eq!(
            serde_json::from_value::<FileWriteParams>(p).unwrap(),
            expecting(None)
        );
        a.s.c.dispose().await;
        created.s.c.dispose().await;
    });
}

#[test]
fn file_kind_of_a_seeded_directory_is_directory() {
    // Guards the `notAFile` paths above: the fake reports directories as such.
    block(async {
        let s = setup().await;
        s.fs.seed_dir("/repo/dir");
        let st = value_of(
            s.fs.stat(std::path::Path::new("/repo/dir"), &CallOptions::default())
                .await,
        )
        .unwrap();
        assert_eq!(st.kind, FileKind::Directory);
        s.c.dispose().await;
    });
}
