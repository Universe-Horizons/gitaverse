//! Port of `files/files.int.test.ts`: working files on real repositories: save-and-stage with
//! undo/redo compared to the observable state, dirty/clean/ignored/new files, encodings and line
//! endings, stale-write detection, path-escape and symlink protection, merge-conflict
//! resolution, lock handling and cancellation.
//!
//! Each test has its own isolated git environment (TS shares one per file; Rust tests run in
//! parallel). Files outside the worktree live in the environment's root.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests read and write the fixture repositories \
              with std::fs (the crate under test still does no I/O)"
)]

mod support;

use std::ops::Deref;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gitaverse_app_commands::{EntryStatus, RunOptions};
use gitaverse_app_files::{
    ExpectedVersion, ReadFileOptions, WorkingFile, WorkingFileHandlerDeps, WorkingFileService,
    WorkingFileServiceDeps, WritableEncoding, WriteEol, WriteFileOptions,
    register_working_file_handlers,
};
use gitaverse_application_testing::local::{
    LocalStack, RoundTripHooks, expect_err, expect_ok, open_local_stack, round_trip,
};
use gitaverse_domain::{ChangeArea, TextEncodingName, UntrackedMode};
use gitaverse_git_fixtures::{
    CommitOptions, ConflictSpec, IsolatedGitEnv, RepoFixture, RepoFixtureBuilder,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::StatusOptions;
use support::block;

struct Rig {
    stack: LocalStack,
    files: WorkingFileService,
    env: IsolatedGitEnv,
}

impl Deref for Rig {
    type Target = LocalStack;

    fn deref(&self) -> &LocalStack {
        &self.stack
    }
}

impl Rig {
    async fn dispose(self) {
        self.stack.dispose().await;
    }

    fn bytes(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.abs(rel)).unwrap()
    }

    fn put(&self, rel: &str, content: impl AsRef<[u8]>) {
        std::fs::write(self.abs(rel), content).unwrap();
    }

    /// `[path, index, worktree]` of every status entry (untracked files listed one by one).
    async fn status(&self) -> Vec<(String, String, String)> {
        let st = expect_ok(
            self.engine
                .status
                .status(
                    &self.session.info,
                    &StatusOptions {
                        untracked: UntrackedMode::All,
                        ignored: false,
                        paths: Vec::new(),
                    },
                    &CallOptions::default(),
                )
                .await,
        );
        let code = |c| {
            serde_json::to_value(c)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        };
        st.entries
            .iter()
            .map(|e| (e.path.as_str().to_owned(), code(e.index), code(e.worktree)))
            .collect()
    }

    async fn write(
        &self,
        rel: &str,
        content: &str,
        o: &WriteFileOptions,
    ) -> gitaverse_kernel::Result<
        gitaverse_app_commands::CommandResult<gitaverse_app_files::WrittenFile>,
    > {
        self.files
            .write(&self.session, rel, content, o, &RunOptions::default())
            .await
    }

    async fn read_file(&self, rel: &str) -> gitaverse_kernel::Result<WorkingFile> {
        self.files
            .read(&self.session, rel, &ReadFileOptions::default())
            .await
    }

    fn entries(&self) -> Vec<gitaverse_app_commands::JournalEntry> {
        self.journal.entries(&self.session)
    }
}

fn base(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([
            ("README.md", "hello\n"),
            ("src/app.ts", "one\ntwo\nthree\n"),
            ("win.txt", "a\r\nb\r\n"),
            (".gitignore", "ignored.log\nbuild/\n"),
            ("ünï/файл 😀.txt", "unicode\n"),
        ]),
    )
}

async fn open_with(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Rig {
    let env = IsolatedGitEnv::new();
    let stack = open_local_stack(build(base(RepoFixture::in_env(&env)))).await;
    register_working_file_handlers(
        &stack.registry,
        &WorkingFileHandlerDeps::new(Arc::clone(&stack.fs)),
    )
    .unwrap()
    .detach();
    let files = WorkingFileService::new(WorkingFileServiceDeps {
        executor: Arc::clone(&stack.executor),
        fs: Arc::clone(&stack.fs),
        max_file_bytes: None,
    });
    Rig { stack, files, env }
}

async fn open() -> Rig {
    open_with(|b| b).await
}

fn utf8() -> WriteFileOptions {
    WriteFileOptions::new(WritableEncoding::Utf8, WriteEol::Keep)
}

fn staged() -> WriteFileOptions {
    WriteFileOptions {
        stage: Some(true),
        ..utf8()
    }
}

fn row(path: &str, index: &str, worktree: &str) -> (String, String, String) {
    (path.to_owned(), index.to_owned(), worktree.to_owned())
}

// save and stage

#[test]
#[ignore = "real-git"]
fn stages_the_file_status_shows_it_staged_undo_and_redo_restore_index_and_content() {
    block(async {
        let s = open().await;
        let r = round_trip(
            &s,
            s.write("src/app.ts", "one\nTWO\nthree\n", &staged()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(s.read("src/app.ts"), "one\nTWO\nthree\n");
                })),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("src/app.ts"), "one\ntwo\nthree\n");
                })),
                changes: true,
            },
        )
        .await;
        assert!(r.value.staged && r.value.changed && !r.value.created);
        assert_eq!(s.status().await, vec![row("src/app.ts", "M", ".")]);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn shows_the_file_as_staged_in_status_right_after_the_save() {
    block(async {
        let s = open().await;
        expect_ok(s.write("README.md", "changed\n", &staged()).await);
        assert_eq!(s.status().await, vec![row("README.md", "M", ".")]);
        s.dispose().await;
    });
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn stages_only_the_named_file_when_its_name_looks_like_a_pathspec_pattern_or_an_option() {
    block(async {
        let s = open().await;
        s.put("src/app.ts", "dirty\n");
        expect_ok(s.write("src/*.ts", "star\n", &staged()).await);
        expect_ok(s.write("-n", "dash\n", &staged()).await);
        assert_eq!(
            s.status().await,
            vec![
                row("-n", "A", "."),
                row("src/*.ts", "A", "."),
                row("src/app.ts", ".", "M"),
            ]
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn saves_without_staging_the_change_stays_in_the_worktree_and_undo_restores_it() {
    block(async {
        let s = open().await;
        round_trip(
            &s,
            s.write("README.md", "edited\n", &utf8()),
            RoundTripHooks {
                after_undo: Some(Box::new(|| assert_eq!(s.read("README.md"), "hello\n"))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        assert_eq!(s.status().await, vec![row("README.md", ".", "M")]);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn restores_uncommitted_edits_made_before_the_save_byte_for_byte_dirty_backup() {
    block(async {
        let s = open().await;
        s.put("src/app.ts", "one\nlocal edit\nthree\n");
        let before = s.state();
        expect_ok(s.write("src/app.ts", "completely new\n", &staged()).await);
        expect_ok(s.undo().await);
        assert_eq!(s.read("src/app.ts"), "one\nlocal edit\nthree\n");
        assert_eq!(s.state(), before);
        assert_eq!(s.status().await, vec![row("src/app.ts", ".", "M")]);
        expect_ok(s.redo().await);
        assert_eq!(s.read("src/app.ts"), "completely new\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn keeps_a_file_that_was_staged_before_the_save_in_its_earlier_state_on_undo() {
    block(async {
        let s = open().await;
        s.put("README.md", "staged version\n");
        s.git(&["add", "--", "README.md"]);
        s.put("README.md", "staged version\nplus unstaged\n");
        let before = s.state();
        expect_ok(s.write("README.md", "final\n", &staged()).await);
        expect_ok(s.undo().await);
        assert_eq!(s.state(), before);
        assert_eq!(s.read("README.md"), "staged version\nplus unstaged\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn creates_a_new_file_in_new_directories_undo_removes_the_file_and_the_directories() {
    block(async {
        let s = open().await;
        round_trip(
            &s,
            s.write("new/deep/dir/note.md", "# hi\n", &staged()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert!(s.exists("new/deep/dir/note.md")))),
                after_undo: Some(Box::new(|| assert!(!s.exists("new")))),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn creates_a_file_without_staging_it_it_shows_as_untracked_and_undo_removes_it() {
    block(async {
        let s = open().await;
        round_trip(
            &s,
            s.write("scratch.txt", "x\n", &utf8()),
            RoundTripHooks {
                // The observable state does not cover untracked files, so the disk is checked
                // instead.
                changes: false,
                after_run: Some(Box::new(|_| assert!(s.exists("scratch.txt")))),
                after_undo: Some(Box::new(|| assert!(!s.exists("scratch.txt")))),
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn writes_a_file_that_is_ignored_and_restores_its_previous_content_on_undo() {
    block(async {
        let s = open().await;
        s.put("ignored.log", "old log\n");
        expect_ok(s.write("ignored.log", "new log\n", &utf8()).await);
        assert_eq!(s.read("ignored.log"), "new log\n");
        expect_ok(s.undo().await);
        assert_eq!(s.read("ignored.log"), "old log\n");
        expect_ok(s.redo().await);
        assert_eq!(s.read("ignored.log"), "new log\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn works_for_names_with_spaces_and_unicode() {
    block(async {
        let s = open().await;
        round_trip(
            &s,
            s.write("ünï/файл 😀.txt", "ünï ✓\n", &staged()),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(s.read("ünï/файл 😀.txt"), "ünï ✓\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn accepts_an_absolute_path_inside_the_worktree() {
    block(async {
        let s = open().await;
        let r = expect_ok(s.write(&s.abs_str("README.md"), "abs\n", &utf8()).await);
        assert_eq!(r.value.path, "README.md");
        assert_eq!(s.read("README.md"), "abs\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn is_journaled_as_one_entry_with_the_command_type_and_the_content() {
    block(async {
        let s = open().await;
        let r = expect_ok(s.write("README.md", "journal me\n", &staged()).await);
        let id = r.journal_entry_id.expect("journaled");
        let entries = s.entries();
        let entry = entries.iter().find(|e| e.id == id).expect("the entry");
        assert_eq!(entry.entry_type, "file.write");
        assert_eq!(entry.status, EntryStatus::Done);
        assert_eq!(entry.params["path"], "README.md");
        assert_eq!(entry.params["content"], "journal me\n");
        assert_eq!(entry.params["stage"], true);
        assert_eq!(entry.touches, vec![ChangeArea::Worktree, ChangeArea::Index]);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_save_of_identical_bytes_is_a_no_op_that_still_undoes_cleanly() {
    block(async {
        let s = open().await;
        let before = s.state();
        let r = expect_ok(s.write("README.md", "hello\n", &staged()).await);
        assert!(!r.value.changed);
        assert_eq!(s.state(), before);
        expect_ok(s.undo().await);
        assert_eq!(s.state(), before);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn keeps_the_undo_chain_consistent_over_several_saves() {
    block(async {
        let s = open().await;
        let s0 = s.state();
        expect_ok(s.write("README.md", "one\n", &staged()).await);
        let s1 = s.state();
        expect_ok(s.write("README.md", "two\n", &staged()).await);
        let s2 = s.state();
        expect_ok(s.write("src/app.ts", "three\n", &utf8()).await);
        expect_ok(s.undo().await);
        assert_eq!(s.state(), s2);
        expect_ok(s.undo().await);
        assert_eq!(s.state(), s1);
        expect_ok(s.undo().await);
        assert_eq!(s.state(), s0);
        for _ in 0..3 {
            expect_ok(s.redo().await);
        }
        assert_eq!(s.read("README.md"), "two\n");
        assert_eq!(s.read("src/app.ts"), "three\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn saves_and_undoes_a_3_mb_file() {
    block(async {
        let s = open().await;
        let big = "abcdefghijklmnopqrstuvwxyz0123456789\n".repeat(80_000);
        let len = big.len();
        round_trip(
            &s,
            s.write("src/app.ts", &big, &staged()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert_eq!(s.read("src/app.ts").len(), len))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}

// encodings and line endings

#[test]
#[ignore = "real-git"]
fn round_trips_crlf_content_read_edit_one_line_save_with_the_same_endings() {
    block(async {
        let s = open().await;
        let f = expect_ok(s.read_file("win.txt").await);
        assert_eq!(f.content, "a\r\nb\r\n");
        assert_eq!(f.eol, gitaverse_domain::EolStyle::Crlf);
        assert_eq!(f.encoding, TextEncodingName::Utf8);
        let edited = f.content.replacen('b', "B", 1);
        expect_ok(s.write("win.txt", &edited, &staged()).await);
        assert_eq!(s.bytes("win.txt"), b"a\r\nB\r\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn converts_endings_on_save() {
    block(async {
        let s = open().await;
        let crlf = WriteFileOptions::new(WritableEncoding::Utf8, WriteEol::Crlf);
        expect_ok(s.write("win.txt", "a\nb\n", &crlf).await);
        assert_eq!(s.bytes("win.txt"), b"a\r\nb\r\n");
        let lf = WriteFileOptions::new(WritableEncoding::Utf8, WriteEol::Lf);
        expect_ok(s.write("win.txt", "a\r\nb\r\n", &lf).await);
        assert_eq!(s.bytes("win.txt"), b"a\nb\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn preserves_a_utf_16le_file_with_bom_through_read_and_save() {
    block(async {
        let s = open().await;
        let mut bytes = vec![0xff, 0xfe];
        for unit in "héllo wörld\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        s.put("u16.txt", &bytes);
        let f = expect_ok(s.read_file("u16.txt").await);
        assert_eq!(f.encoding, TextEncodingName::Utf16Le);
        assert!(f.bom);
        assert_eq!(f.content, "héllo wörld\n");
        let o = WriteFileOptions {
            bom: Some(f.bom),
            ..WriteFileOptions::new(WritableEncoding::Utf16Le, WriteEol::Keep)
        };
        expect_ok(s.write("u16.txt", &f.content, &o).await);
        assert_eq!(s.bytes("u16.txt"), bytes);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn preserves_a_utf_8_bom_and_a_latin1_file() {
    block(async {
        let s = open().await;
        let with_bom = [&[0xef, 0xbb, 0xbf][..], b"bom\n"].concat();
        let latin = vec![0x63, 0x61, 0x66, 0xe9, 0x0a];
        s.put("bom.txt", &with_bom);
        s.put("latin.txt", &latin);
        for (rel, original) in [("bom.txt", &with_bom), ("latin.txt", &latin)] {
            let f = expect_ok(s.read_file(rel).await);
            let encoding = WritableEncoding::of(f.encoding).unwrap();
            let o = WriteFileOptions {
                bom: Some(f.bom),
                ..WriteFileOptions::new(encoding, WriteEol::Keep)
            };
            expect_ok(s.write(rel, &f.content, &o).await);
            assert_eq!(&s.bytes(rel), original, "{rel}");
        }
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_to_save_characters_the_file_encoding_cannot_hold_leaving_the_file_alone() {
    block(async {
        let s = open().await;
        s.put("latin.txt", [0x63, 0x61, 0x66, 0xe9, 0x0a]);
        let before = s.state();
        let o = WriteFileOptions::new(WritableEncoding::Latin1, WriteEol::Keep);
        expect_err(
            s.write("latin.txt", "café 日本\n", &o).await,
            ErrorCode::InvalidArgument,
        );
        assert_eq!(s.bytes("latin.txt").len(), 5);
        assert_eq!(s.state(), before);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reads_binary_files_as_binary() {
    block(async {
        let s = open().await;
        s.put("blob.bin", [0x89, 0x50, 0x4e, 0x47, 0, 0, 0, 1, 2, 3]);
        let f = expect_ok(s.read_file("blob.bin").await);
        assert!(f.binary);
        assert_eq!(f.content, "");
        s.dispose().await;
    });
}

// stale-write detection

fn touch_later(path: &std::path::Path) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();
}

#[test]
#[ignore = "real-git"]
fn refuses_to_overwrite_a_file_changed_on_disk_since_it_was_read() {
    block(async {
        let s = open().await;
        let f = expect_ok(s.read_file("README.md").await);
        s.put("README.md", "someone else was here\n");
        touch_later(&s.abs("README.md"));
        let o = WriteFileOptions {
            expected: ExpectedVersion::Version(f.version),
            ..staged()
        };
        let e = expect_err(s.write("README.md", "mine\n", &o).await, ErrorCode::Stale);
        assert_eq!(
            e.details().get("what").and_then(|v| v.as_str()),
            Some("modified")
        );
        assert_eq!(s.read("README.md"), "someone else was here\n");
        assert!(s.entries().is_empty());
        let changed = s
            .files
            .changed_since(
                &s.session,
                "README.md",
                Some(&f.version),
                &ReadFileOptions::default(),
            )
            .await;
        assert_eq!(
            expect_ok(changed),
            gitaverse_app_files::ExternalChange::Modified
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn accepts_the_save_when_the_version_still_matches_and_chains_versions() {
    block(async {
        let s = open().await;
        let f = expect_ok(s.read_file("README.md").await);
        let w1 = expect_ok(
            s.write(
                "README.md",
                "v1\n",
                &WriteFileOptions {
                    expected: ExpectedVersion::Version(f.version),
                    ..utf8()
                },
            )
            .await,
        );
        let changed = s
            .files
            .changed_since(
                &s.session,
                "README.md",
                Some(&w1.value.version),
                &ReadFileOptions::default(),
            )
            .await;
        assert_eq!(
            expect_ok(changed),
            gitaverse_app_files::ExternalChange::Unchanged
        );
        let chained = WriteFileOptions {
            expected: ExpectedVersion::Version(w1.value.version),
            ..utf8()
        };
        expect_ok(s.write("README.md", "v2\n", &chained).await);
        expect_err(
            s.write("README.md", "v3\n", &chained).await,
            ErrorCode::Stale,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reports_deletion_and_creation() {
    block(async {
        let s = open().await;
        let f = expect_ok(s.read_file("README.md").await);
        std::fs::remove_file(s.abs("README.md")).unwrap();
        let since = |rel: &'static str, seen: Option<gitaverse_app_files::FileVersion>| {
            let s = &s;
            async move {
                expect_ok(
                    s.files
                        .changed_since(&s.session, rel, seen.as_ref(), &ReadFileOptions::default())
                        .await,
                )
            }
        };
        assert_eq!(
            since("README.md", Some(f.version)).await,
            gitaverse_app_files::ExternalChange::Deleted
        );
        let e = expect_err(
            s.write(
                "README.md",
                "x",
                &WriteFileOptions {
                    expected: ExpectedVersion::Version(f.version),
                    ..utf8()
                },
            )
            .await,
            ErrorCode::Stale,
        );
        assert_eq!(
            e.details().get("what").and_then(|v| v.as_str()),
            Some("deleted")
        );
        assert_eq!(
            since("fresh.txt", None).await,
            gitaverse_app_files::ExternalChange::Unchanged
        );
        s.put("fresh.txt", "x");
        assert_eq!(
            since("fresh.txt", None).await,
            gitaverse_app_files::ExternalChange::Created
        );
        let must_not_exist = WriteFileOptions {
            expected: ExpectedVersion::Absent,
            ..utf8()
        };
        expect_err(
            s.write("fresh.txt", "y", &must_not_exist).await,
            ErrorCode::Stale,
        );
        s.dispose().await;
    });
}

// undo and redo refusals

#[test]
#[ignore = "real-git"]
fn refuses_to_undo_over_an_edit_made_after_the_save_and_changes_nothing() {
    block(async {
        let s = open().await;
        expect_ok(s.write("README.md", "saved\n", &staged()).await);
        s.put("README.md", "edited after\n");
        let e = expect_err(s.undo().await, ErrorCode::UndoConflict);
        assert_eq!(
            e.details().get("what").and_then(|v| v.as_str()),
            Some("file")
        );
        assert_eq!(s.read("README.md"), "edited after\n");
        assert!(s.state().index.join("\n").contains("README.md"));
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_to_undo_when_the_index_changed_after_the_save() {
    block(async {
        let s = open().await;
        expect_ok(s.write("README.md", "saved\n", &staged()).await);
        s.put("src/app.ts", "other\n");
        s.git(&["add", "--", "src/app.ts"]);
        expect_err(s.undo().await, ErrorCode::UndoConflict);
        assert_eq!(s.read("README.md"), "saved\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_to_undo_when_head_moved_after_the_save() {
    block(async {
        let s = open().await;
        expect_ok(s.write("README.md", "saved\n", &utf8()).await);
        s.git(&["commit", "-q", "-am", "external commit"]);
        expect_err(s.undo().await, ErrorCode::UndoConflict);
        assert_eq!(s.read("README.md"), "saved\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_to_redo_over_an_edit_made_between_undo_and_redo() {
    block(async {
        let s = open().await;
        expect_ok(s.write("README.md", "saved\n", &utf8()).await);
        expect_ok(s.undo().await);
        s.put("README.md", "mine meanwhile\n");
        expect_err(s.redo().await, ErrorCode::UndoConflict);
        assert_eq!(s.read("README.md"), "mine meanwhile\n");
        s.dispose().await;
    });
}

// path protection

#[test]
#[ignore = "real-git"]
fn refuses_traversal_and_outside_paths_on_read_and_write() {
    block(async {
        let s = open().await;
        for p in ["../outside.txt", "src/../../x", "/etc/hosts", "src/../.."] {
            expect_err(s.read_file(p).await, ErrorCode::InvalidArgument);
            expect_err(s.write(p, "x", &utf8()).await, ErrorCode::InvalidArgument);
        }
        assert!(s.entries().is_empty());
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_anything_inside_git_hooks_config_and_directories() {
    block(async {
        let s = open().await;
        for p in [
            ".git/hooks/pre-commit",
            ".git/config",
            ".GIT/config",
            "src/",
        ] {
            expect_err(
                s.write(p, "#!/bin/sh\necho pwned\n", &utf8()).await,
                ErrorCode::InvalidArgument,
            );
        }
        expect_err(s.read_file(".git/config").await, ErrorCode::InvalidArgument);
        assert!(!s.repo.git_dir().join("hooks").join("pre-commit").exists());
        expect_err(
            s.write("src", "x", &utf8()).await,
            ErrorCode::InvalidArgument,
        );
        s.dispose().await;
    });
}

#[cfg(unix)]
mod symbolic_links {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    #[ignore = "real-git"]
    fn does_not_write_through_a_file_symlink_that_points_outside_the_worktree() {
        block(async {
            let s = open().await;
            let outside = s.env.root().join("outside.txt");
            std::fs::write(&outside, "precious\n").unwrap();
            symlink(&outside, s.abs("evil.txt")).unwrap();
            expect_err(
                s.write("evil.txt", "pwn\n", &utf8()).await,
                ErrorCode::InvalidArgument,
            );
            expect_err(s.read_file("evil.txt").await, ErrorCode::InvalidArgument);
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "precious\n");
            s.dispose().await;
        });
    }

    #[test]
    #[ignore = "real-git"]
    fn does_not_create_files_through_a_directory_symlink_that_points_outside() {
        block(async {
            let s = open().await;
            let outside_dir = s.env.root().join("outdir");
            std::fs::create_dir(&outside_dir).unwrap();
            symlink(&outside_dir, s.abs("linked-dir")).unwrap();
            expect_err(
                s.write("linked-dir/new.txt", "pwn\n", &utf8()).await,
                ErrorCode::InvalidArgument,
            );
            expect_err(
                s.write("linked-dir/sub/new.txt", "pwn\n", &utf8()).await,
                ErrorCode::InvalidArgument,
            );
            assert!(!outside_dir.join("new.txt").exists());
            assert!(!outside_dir.join("sub").exists());
            s.dispose().await;
        });
    }

    #[test]
    #[ignore = "real-git"]
    fn refuses_to_write_a_link_inside_the_worktree_but_reads_it_as_a_link() {
        block(async {
            let s = open().await;
            symlink("README.md", s.abs("link.md")).unwrap();
            expect_err(
                s.write("link.md", "x\n", &utf8()).await,
                ErrorCode::InvalidArgument,
            );
            let f = expect_ok(s.read_file("link.md").await);
            assert_eq!(f.content, "hello\n");
            assert!(f.symlink);
            assert_eq!(s.read("README.md"), "hello\n");
            s.dispose().await;
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "real-git"]
    fn treats_a_link_whose_name_differs_from_its_target_only_in_case_as_a_link() {
        block(async {
            let s = open().await;
            symlink("README.md", s.abs("readme.md")).unwrap();
            expect_err(
                s.write("readme.md", "x\n", &utf8()).await,
                ErrorCode::InvalidArgument,
            );
            assert!(expect_ok(s.read_file("readme.md").await).symlink);
            assert_eq!(s.read("README.md"), "hello\n");
            s.dispose().await;
        });
    }

    #[test]
    #[ignore = "real-git"]
    fn refuses_a_dangling_link() {
        block(async {
            let s = open().await;
            symlink(s.env.root().join("does-not-exist"), s.abs("dangling.txt")).unwrap();
            expect_err(
                s.write("dangling.txt", "x\n", &utf8()).await,
                ErrorCode::InvalidArgument,
            );
            s.dispose().await;
        });
    }
}

// merge conflicts

#[test]
#[ignore = "real-git"]
fn resolves_a_conflicted_file_and_stages_it_during_the_merge() {
    block(async {
        let s = open_with(|b| b.conflict(ConflictSpec::default())).await;
        let f = expect_ok(s.read_file("conflict.txt").await);
        assert!(f.content.contains("<<<<<<<"));
        let resolved = "line 1\nresolved\nline 3\n";
        let r = expect_ok(s.write("conflict.txt", resolved, &staged()).await);
        assert!(r.value.staged);
        let idx: Vec<String> = s
            .state()
            .index
            .into_iter()
            .filter(|l| l.ends_with("\tconflict.txt"))
            .collect();
        assert_eq!(idx.len(), 1);
        assert!(idx[0].ends_with(" 0\tconflict.txt"), "{}", idx[0]);
        assert_eq!(s.read("conflict.txt"), resolved);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn does_not_offer_undo_while_the_merge_is_still_in_progress_and_keeps_the_saved_content() {
    block(async {
        let s = open_with(|b| b.conflict(ConflictSpec::default())).await;
        expect_ok(s.write("conflict.txt", "resolved\n", &staged()).await);
        expect_err(s.undo().await, ErrorCode::OperationInProgress);
        assert_eq!(s.read("conflict.txt"), "resolved\n");
        s.dispose().await;
    });
}

// locks and cancellation

#[test]
#[ignore = "real-git"]
fn reports_a_stale_index_lock_when_staging_and_leaves_the_file_alone() {
    block(async {
        let s = open().await;
        let lock = s.repo.git_dir().join("index.lock");
        std::fs::write(&lock, "").unwrap();
        expect_err(
            s.write("README.md", "x\n", &staged()).await,
            ErrorCode::IndexLocked,
        );
        assert_eq!(s.read("README.md"), "hello\n");
        std::fs::remove_file(&lock).unwrap();
        expect_ok(s.write("README.md", "x\n", &staged()).await);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn does_not_run_when_cancelled_before_the_lock_is_taken() {
    block(async {
        let s = open().await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = s
            .files
            .write(
                &s.session,
                "README.md",
                "x\n",
                &utf8(),
                &RunOptions::from(CallOptions::with_cancel(cancel)),
            )
            .await;
        expect_err(r, ErrorCode::Cancelled);
        assert_eq!(s.read("README.md"), "hello\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn serialises_concurrent_saves_each_is_its_own_undo_step_and_no_content_is_lost() {
    block(async {
        let s = open().await;
        let results = {
            let ex = smol::LocalExecutor::new();
            ex.run(async {
                let tasks: Vec<_> = (0..8)
                    .map(|i| {
                        let s = &s;
                        ex.spawn(async move {
                            s.write(
                                &format!("parallel/f{i}.txt"),
                                &format!("content {i}\n"),
                                &staged(),
                            )
                            .await
                        })
                    })
                    .collect();
                let mut out = Vec::new();
                for t in tasks {
                    out.push(t.await);
                }
                out
            })
            .await
        };
        for r in results {
            expect_ok(r);
        }
        for i in 0..8 {
            assert_eq!(
                s.read(&format!("parallel/f{i}.txt")),
                format!("content {i}\n")
            );
        }
        assert_eq!(s.entries().len(), 8);
        for _ in 0..8 {
            expect_ok(s.undo().await);
        }
        assert!(!s.exists("parallel"));
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reads_while_a_save_is_in_flight_without_ever_seeing_partial_content() {
    block(async {
        let s = open().await;
        let big = "x".repeat(2_000_000);
        let o = utf8();
        let write = s.write("src/app.ts", &big, &o);
        let reads = async {
            let mut seen = Vec::new();
            for _ in 0..20 {
                if let Ok(f) = s.read_file("src/app.ts").await {
                    seen.push(f.content.len());
                }
                futures_lite::future::yield_now().await;
            }
            seen
        };
        let (written, seen) = futures_lite::future::zip(write, reads).await;
        expect_ok(written);
        for n in seen {
            assert!(n == 14 || n == big.len(), "{n}");
        }
        s.dispose().await;
    });
}

// special files

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn never_opens_a_fifo_reading_and_saving_are_refused_instead_of_hanging() {
    block(async {
        let s = open().await;
        let status = std::process::Command::new("mkfifo")
            .arg(s.abs("pipe"))
            .status()
            .unwrap();
        assert!(status.success());
        expect_err(s.read_file("pipe").await, ErrorCode::InvalidArgument);
        expect_err(
            s.write("pipe", "x\n", &utf8()).await,
            ErrorCode::InvalidArgument,
        );
        expect_err(
            s.files
                .version(&s.session, "pipe", &ReadFileOptions::default())
                .await,
            ErrorCode::InvalidArgument,
        );
        s.dispose().await;
    });
}
