//! Port of `files/service.test.ts`: `WorkingFileService` against an in-memory file system and a
//! recording executor: reads (encodings, EOL, binary, size cap, symlinks, consistency), the
//! command specs `write` builds, option and path validation, `version` and `changed_since`.
//!
//! TS casts a recording object to `CommandExecutor`; here the executor is the real one with a
//! recording `file.write` handler registered (not undoable), so the recorded parameters are the
//! JSON the service hands to the pipeline.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandContext, CommandExecutor, CommandExecutorDeps,
    CommandHandler, CommandRegistry, RefsTouched, RunOptions, SnapshotStore, SnapshotStoreOptions,
    UndoJournal, Warning,
};
use gitaverse_app_files::{
    ExpectedVersion, ExternalChange, FileVersion, ReadFileOptions, WorkingFile, WorkingFileService,
    WorkingFileServiceDeps, WritableEncoding, WriteEol, WriteFileOptions,
};
use gitaverse_application_testing::local::{
    ModelSession, commit_files, model_session, repo_builder,
};
use gitaverse_domain::{ChangeArea, EolStyle, TextEncodingName};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Metrics, Result,
};
use gitaverse_ports::{ClockPort, FileSystemPort, Pathspec, RemoveOptions};
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions};
use gitaverse_testing::{
    FakeClock, FakeMetrics, FileSystemOp, InMemoryDocumentStore, InMemoryFileSystem,
};
use serde_json::{Value, json};
use support::{HookedFs, block};

type Answers = Arc<Mutex<VecDeque<Result<Value>>>>;

/// Records the parameters of every `file.write` and answers from a queue (default: a written
/// file at `x`).
struct Recorder {
    specs: Arc<Mutex<Vec<Value>>>,
    answers: Answers,
}

fn default_answer() -> Value {
    json!({
        "path": "x", "created": false, "changed": true, "bytes": 1, "staged": false,
        "createdDirs": [], "before": null, "after": "1:0000000000000000", "indexAfter": null,
        "version": { "mtimeMs": 0, "size": 1 }
    })
}

impl CommandHandler for Recorder {
    type Params = Value;
    type Output = Value;

    fn command_type(&self) -> &'static str {
        "file.write"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn describe(&self, _p: &Value) -> Message {
        Message::new("test.describe", "record")
    }

    fn touches(&self, _p: &Value) -> Vec<ChangeArea> {
        Vec::new()
    }

    fn refs_touched(&self, _p: &Value) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &Value) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _p: &'a Value,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        p: &'a Value,
    ) -> BoxFuture<'a, Result<Value>> {
        self.specs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(p.clone());
        let next = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        Box::pin(std::future::ready(
            next.unwrap_or_else(|| Ok(default_answer())),
        ))
    }
}

struct Setup {
    session: ModelSession,
    fs: Arc<InMemoryFileSystem>,
    hooked: Arc<HookedFs>,
    service: WorkingFileService,
    specs: Arc<Mutex<Vec<Value>>>,
    answers: Answers,
}

impl Setup {
    fn specs(&self) -> Vec<Value> {
        self.specs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn read(&self, path: &str) -> Result<WorkingFile> {
        self.service
            .read(&self.session.session, path, &ReadFileOptions::default())
            .await
    }

    async fn version(&self, path: &str) -> Result<Option<FileVersion>> {
        self.service
            .version(&self.session.session, path, &ReadFileOptions::default())
            .await
    }

    async fn changed_since(
        &self,
        path: &str,
        seen: Option<&FileVersion>,
    ) -> Result<ExternalChange> {
        self.service
            .changed_since(
                &self.session.session,
                path,
                seen,
                &ReadFileOptions::default(),
            )
            .await
    }

    async fn write(&self, path: &str, content: &str, o: &WriteFileOptions) -> Result<Value> {
        self.service
            .write(
                &self.session.session,
                path,
                content,
                o,
                &RunOptions::default(),
            )
            .await
            .map(|r| serde_json::to_value(r.value).unwrap())
    }

    async fn dispose(&self) {
        self.session.dispose().await;
    }
}

fn executor_over(recorder: Recorder) -> Arc<CommandExecutor> {
    let registry = Arc::new(CommandRegistry::new());
    registry.register(Arc::new(recorder)).unwrap().detach();
    let clock: Arc<dyn ClockPort> = Arc::new(FakeClock::new());
    let fs: Arc<dyn FileSystemPort> = Arc::new(InMemoryFileSystem::new());
    Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry,
        journal: Arc::new(UndoJournal::new(
            Arc::new(InMemoryDocumentStore::new()),
            Arc::clone(&clock),
            Arc::clone(&fs),
        )),
        snapshots: Arc::new(SnapshotStore::new(
            Arc::clone(&clock),
            SnapshotStoreOptions::default(),
        )),
        clock,
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs,
    }))
}

async fn setup_with(max_file_bytes: Option<u64>) -> Setup {
    let session = model_session(
        &repo_builder()
            .commit("a", commit_files(&[("a.txt", "a\n")]))
            .build(),
        None,
    )
    .await;
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed_dir("/repo");
    fs.seed_dir("/outside");
    let hooked = Arc::new(HookedFs::new(Arc::clone(&fs)));
    let specs: Arc<Mutex<Vec<Value>>> = Arc::default();
    let answers: Answers = Arc::default();
    let executor = executor_over(Recorder {
        specs: Arc::clone(&specs),
        answers: Arc::clone(&answers),
    });
    let service = WorkingFileService::new(WorkingFileServiceDeps {
        executor,
        fs: Arc::clone(&hooked) as Arc<dyn FileSystemPort>,
        max_file_bytes,
    });
    Setup {
        session,
        fs,
        hooked,
        service,
        specs,
        answers,
    }
}

async fn setup() -> Setup {
    setup_with(None).await
}

fn value<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{:?} {}", e.code(), e.message().key),
    }
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> String {
    let e = r.expect_err("expected an error");
    format!("{:?}:{}", e.code(), e.message().key)
}

fn utf8_lf() -> WriteFileOptions {
    WriteFileOptions::new(WritableEncoding::Utf8, WriteEol::Lf)
}

// read

#[test]
fn read_reads_utf_8_text_with_its_version_and_eol_style() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/src/a.ts", "one\r\ntwo\r\n")]);
        let f = value(s.read("src/a.ts").await);
        assert_eq!(f.path, "src/a.ts");
        assert!(!f.binary && !f.bom && !f.lossy && !f.symlink);
        assert_eq!(f.content, "one\r\ntwo\r\n");
        assert_eq!(f.encoding, TextEncodingName::Utf8);
        assert_eq!(f.eol, EolStyle::Crlf);
        assert_eq!(f.version.size, 10);
        s.dispose().await;
    });
}

#[test]
fn read_accepts_native_absolute_paths_inside_the_worktree() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "x")]);
        assert_eq!(value(s.read("/repo/a.txt").await).path, "a.txt");
        s.dispose().await;
    });
}

#[test]
fn read_decodes_bom_marked_utf_16_and_latin1_content() {
    block(async {
        let s = setup().await;
        s.fs.seed_file("/repo/u16.txt", [0xff, 0xfe, 0x68, 0, 0xe9, 0]);
        s.fs.seed_file("/repo/l1.txt", [0x63, 0x61, 0x66, 0xe9]);
        let u = value(s.read("u16.txt").await);
        assert_eq!(
            (u.content.as_str(), u.encoding, u.bom),
            ("hé", TextEncodingName::Utf16Le, true)
        );
        let l = value(s.read("l1.txt").await);
        assert_eq!(
            (l.content.as_str(), l.encoding),
            ("café", TextEncodingName::Latin1)
        );
        s.dispose().await;
    });
}

#[test]
fn read_passes_an_encoding_hint_on() {
    block(async {
        let s = setup().await;
        s.fs.seed_file("/repo/h.txt", [0xc3, 0xa9]);
        let f = value(
            s.service
                .read(
                    &s.session.session,
                    "h.txt",
                    &ReadFileOptions {
                        encoding: Some("latin1".to_owned()),
                        ..ReadFileOptions::default()
                    },
                )
                .await,
        );
        assert_eq!(f.encoding, TextEncodingName::Latin1);
        s.dispose().await;
    });
}

#[test]
fn read_reports_binary_files_without_content() {
    block(async {
        let s = setup().await;
        s.fs.seed_file("/repo/b.bin", [0, 1, 2, 0, 0, 255]);
        let f = value(s.read("b.bin").await);
        assert!(f.binary);
        assert_eq!(f.content, "");
        assert_eq!(f.encoding, TextEncodingName::Binary);
        s.dispose().await;
    });
}

#[test]
fn read_reads_an_empty_file() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/e.txt", "")]);
        let f = value(s.read("e.txt").await);
        assert_eq!(f.content, "");
        assert_eq!(f.eol, EolStyle::None);
        assert_eq!(f.version.size, 0);
        s.dispose().await;
    });
}

#[test]
fn read_answers_not_found_for_a_missing_file() {
    block(async {
        let s = setup().await;
        assert_eq!(code(s.read("nope.txt").await), "NotFound:files.notFound");
        assert_eq!(
            code(s.read("no/such/dir/x.txt").await),
            "NotFound:files.notFound"
        );
        s.dispose().await;
    });
}

#[test]
fn read_refuses_directories() {
    block(async {
        let s = setup().await;
        s.fs.seed_dir("/repo/dir");
        assert_eq!(code(s.read("dir").await), "InvalidArgument:files.notAFile");
        s.dispose().await;
    });
}

#[test]
fn read_refuses_traversal_outside_paths_and_git() {
    block(async {
        let s = setup().await;
        assert!(code(s.read("../outside/x").await).starts_with("InvalidArgument"));
        assert_eq!(
            code(s.read("/etc/passwd").await),
            "InvalidArgument:files.path.outside"
        );
        assert_eq!(
            code(s.read(".git/config").await),
            "InvalidArgument:files.path.gitDir"
        );
        s.dispose().await;
    });
}

#[test]
fn read_refuses_a_symlink_that_escapes_and_flags_one_that_stays_inside() {
    block(async {
        let s = setup().await;
        s.fs.seed([
            ("/outside/secret.txt", "top secret"),
            ("/repo/real.txt", "real"),
        ]);
        s.fs.symlink("/repo/evil.txt", "/outside/secret.txt");
        s.fs.symlink("/repo/dir-link", "/outside");
        s.fs.symlink("/repo/ok.txt", "/repo/real.txt");
        assert_eq!(
            code(s.read("evil.txt").await),
            "InvalidArgument:files.path.escape"
        );
        assert_eq!(
            code(s.read("dir-link/secret.txt").await),
            "InvalidArgument:files.path.escape"
        );
        let inside = value(s.read("ok.txt").await);
        assert_eq!(inside.content, "real");
        assert!(inside.symlink);
        s.dispose().await;
    });
}

#[test]
fn read_refuses_files_above_the_size_cap_per_call_and_per_service() {
    block(async {
        let s = setup_with(Some(10)).await;
        s.fs.seed([
            ("/repo/big.txt", "x".repeat(11)),
            ("/repo/small.txt", "x".repeat(10)),
        ]);
        assert_eq!(
            code(s.read("big.txt").await),
            "PreconditionFailed:files.tooLarge"
        );
        assert_eq!(value(s.read("small.txt").await).content.len(), 10);
        let capped = s
            .service
            .read(
                &s.session.session,
                "small.txt",
                &ReadFileOptions {
                    max_bytes: Some(5),
                    ..ReadFileOptions::default()
                },
            )
            .await;
        assert_eq!(code(capped), "PreconditionFailed:files.tooLarge");
        s.dispose().await;
    });
}

#[test]
fn read_reads_a_large_file_within_the_default_cap() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/large.txt", "abcdefghij\n".repeat(500_000))]);
        assert_eq!(value(s.read("large.txt").await).content.len(), 5_500_000);
        s.dispose().await;
    });
}

#[test]
fn read_reports_lossy_decoding_of_invalid_utf_8_declared_by_a_hint() {
    block(async {
        let s = setup().await;
        s.fs.seed_file("/repo/odd.txt", [0xff, 0xfe, 0x68, 0, 0x69]);
        assert!(value(s.read("odd.txt").await).lossy);
        s.dispose().await;
    });
}

#[test]
fn read_passes_file_system_errors_and_cancellation_through() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "a")]);
        s.fs.fail_next(FileSystemOp::ReadFile, ErrorCode::Io);
        assert!(code(s.read("a.txt").await).starts_with("Io:"));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let r = s
            .service
            .read(
                &s.session.session,
                "a.txt",
                &ReadFileOptions::from(CallOptions::with_cancel(cancel)),
            )
            .await;
        assert!(code(r).starts_with("Cancelled:"));
        s.dispose().await;
    });
}

#[test]
fn read_refuses_a_bare_repository() {
    block(async {
        let s = setup().await;
        let bare = model_session(
            &ScenarioBuilder::with_options(ScenarioBuilderOptions {
                bare: true,
                path: Some("/bare.git".to_owned()),
                ..ScenarioBuilderOptions::default()
            })
            .build(),
            None,
        )
        .await;
        assert!(bare.session.info.worktree.is_none());
        let r = s
            .service
            .read(&bare.session, "a.txt", &ReadFileOptions::default())
            .await;
        assert_eq!(code(r), "PreconditionFailed:files.bareRepository");
        let w = s
            .service
            .write(
                &bare.session,
                "a.txt",
                "x",
                &utf8_lf(),
                &RunOptions::default(),
            )
            .await;
        assert_eq!(code(w), "PreconditionFailed:files.bareRepository");
        bare.dispose().await;
        s.dispose().await;
    });
}

#[test]
fn read_keeps_the_older_version_when_the_file_changes_while_it_is_read() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "old")]);
        // A writer rewrites the file before every second stat.
        s.hooked.on_stat(|inner, path, n| {
            if n % 2 == 0 && path == Path::new("/repo/a.txt") {
                inner.seed_file("/repo/a.txt", format!("new {n}"));
            }
            None
        });
        let r = value(s.read("a.txt").await);
        assert!(s.hooked.stat_calls() > 4);
        // The returned version is the one seen before reading, not the later one.
        let now = value(s.version("a.txt").await);
        assert_ne!(Some(r.version), now);
        s.dispose().await;
    });
}

#[test]
fn read_retries_a_read_that_raced_a_writer_and_returns_the_stable_result() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "old")]);
        // Only the first attempt is disturbed.
        s.hooked.on_stat(|inner, path, n| {
            if n == 2 && path == Path::new("/repo/a.txt") {
                inner.seed_file("/repo/a.txt", "newer!");
            }
            None
        });
        let f: WorkingFile = value(s.read("a.txt").await);
        assert_eq!(f.content, "newer!");
        assert_eq!(f.version.size, 6);
        s.dispose().await;
    });
}

// read edge cases

#[test]
fn read_edge_cases_reports_not_found_when_the_file_vanishes_between_the_checks() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "a")]);
        s.hooked
            .on_stat(|_, path, _| (path == Path::new("/repo/a.txt")).then_some(Ok(None)));
        assert_eq!(code(s.read("a.txt").await), "NotFound:files.notFound");
        s.dispose().await;
    });
}

#[test]
fn read_edge_cases_passes_signal_and_timeout_to_the_file_system() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "a")]);
        let call = CallOptions {
            timeout: Some(Duration::from_secs(1)),
            ..CallOptions::with_cancel(CancellationToken::new())
        };
        let f = value(
            s.service
                .read(
                    &s.session.session,
                    "a.txt",
                    &ReadFileOptions::from(call.clone()),
                )
                .await,
        );
        assert_eq!(f.content, "a");
        let v = s
            .service
            .version(&s.session.session, "a.txt", &ReadFileOptions::from(call))
            .await;
        assert!(value(v).is_some());
        s.dispose().await;
    });
}

#[test]
fn read_edge_cases_reports_a_vanished_file_in_version_as_null() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "a")]);
        s.hooked
            .on_stat(|_, path, _| (path == Path::new("/repo/a.txt")).then_some(Ok(None)));
        assert_eq!(value(s.version("a.txt").await), None);
        s.dispose().await;
    });
}

// write

#[test]
fn write_runs_file_write_with_defaults_filled_in() {
    block(async {
        let s = setup().await;
        value(s.write("dir/a.txt", "hello\n", &utf8_lf()).await);
        assert_eq!(
            s.specs(),
            vec![json!({
                "path": "dir/a.txt", "content": "hello\n", "encoding": "utf-8", "eol": "lf",
                "bom": false, "stage": false
            })]
        );
        s.dispose().await;
    });
}

#[test]
fn write_converts_absolute_paths_and_passes_stage_bom_and_expected_on() {
    block(async {
        let s = setup().await;
        let expected = FileVersion {
            mtime_ms: 5.0,
            size: 3,
        };
        let options = WriteFileOptions {
            bom: Some(true),
            stage: Some(true),
            expected: ExpectedVersion::Version(expected),
            ..WriteFileOptions::new(WritableEncoding::Utf16Le, WriteEol::Crlf)
        };
        let r = s
            .service
            .write(
                &s.session.session,
                "/repo/a.txt",
                "x",
                &options,
                &RunOptions {
                    op_id: Some("op-9".to_owned()),
                    ..RunOptions::default()
                },
            )
            .await;
        assert_eq!(value(r).op_id, "op-9");
        assert_eq!(
            s.specs()[0],
            json!({
                "path": "a.txt", "content": "x", "encoding": "utf-16le", "eol": "crlf",
                "bom": true, "stage": true, "expected": { "mtimeMs": 5, "size": 3 }
            })
        );
        s.dispose().await;
    });
}

#[test]
fn write_passes_expected_null_must_not_exist_through() {
    block(async {
        let s = setup().await;
        let options = WriteFileOptions {
            expected: ExpectedVersion::Absent,
            ..utf8_lf()
        };
        value(s.write("n.txt", "x", &options).await);
        assert_eq!(s.specs()[0]["expected"], Value::Null);
        assert!(s.specs()[0].as_object().unwrap().contains_key("expected"));
        s.dispose().await;
    });
}

#[test]
fn write_refuses_bad_paths_without_running_anything() {
    block(async {
        let s = setup().await;
        for p in ["../x", "/etc/passwd", ".git/hooks/pre-commit", "", "dir/"] {
            assert!(
                code(s.write(p, "x", &utf8_lf()).await).starts_with("InvalidArgument"),
                "{p}"
            );
        }
        assert!(s.specs().is_empty());
        s.dispose().await;
    });
}

/// TS also passes unknown encodings and line endings (`'ebcdic'`, `'cr'`) through a cast and
/// expects `files.options`; in Rust they are enums, so those calls cannot be written. Lone
/// surrogates cannot be in a `&str` either (see `codec.rs`).
#[test]
fn write_refuses_unknown_options_and_unencodable_text_without_running_anything() {
    block(async {
        let s = setup().await;
        let latin = WriteFileOptions::new(WritableEncoding::Latin1, WriteEol::Lf);
        assert_eq!(
            code(s.write("a", "日本", &latin).await),
            "InvalidArgument:files.unencodable"
        );
        assert!(serde_json::from_value::<WritableEncoding>(json!("ebcdic")).is_err());
        assert!(serde_json::from_value::<WriteEol>(json!("cr")).is_err());
        assert!(s.specs().is_empty());
        s.dispose().await;
    });
}

#[test]
fn write_refuses_content_over_the_size_cap() {
    block(async {
        let s = setup_with(Some(8)).await;
        assert_eq!(
            code(s.write("a", "123456789", &utf8_lf()).await),
            "InvalidArgument:files.tooLarge"
        );
        value(s.write("a", "12345678", &utf8_lf()).await);
        assert_eq!(s.specs().len(), 1);
        s.dispose().await;
    });
}

#[test]
fn write_counts_encoded_bytes_against_the_cap_utf_16_doubles() {
    block(async {
        let s = setup_with(Some(8)).await;
        let o = WriteFileOptions::new(WritableEncoding::Utf16Le, WriteEol::Keep);
        assert_eq!(
            code(s.write("a", "12345", &o).await),
            "InvalidArgument:files.tooLarge"
        );
        s.dispose().await;
    });
}

#[test]
fn write_returns_the_executor_error_unchanged() {
    block(async {
        let s = setup().await;
        let e = AppError::new(ErrorCode::Stale, Message::new("files.stale", "s"));
        s.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(Err(e.clone()));
        let r = s.write("a", "x", &utf8_lf()).await;
        assert_eq!(r.unwrap_err(), e);
        s.dispose().await;
    });
}

#[test]
fn write_returns_the_written_file_of_the_handler() {
    block(async {
        let s = setup().await;
        let r = s
            .service
            .write(
                &s.session.session,
                "a",
                "x",
                &utf8_lf(),
                &RunOptions::default(),
            )
            .await;
        let r = value(r);
        assert_eq!(r.value.path, "x");
        assert_eq!(r.journal_entry_id, None);
        s.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(Ok(json!({ "path": "x" })));
        assert_eq!(
            s.write("a", "x", &utf8_lf()).await.unwrap_err().code(),
            ErrorCode::Internal
        );
        s.dispose().await;
    });
}

// version and changedSince

#[test]
fn reports_the_version_or_null_for_a_missing_file() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "abc")]);
        assert_eq!(value(s.version("a.txt").await).unwrap().size, 3);
        assert_eq!(value(s.version("missing.txt").await), None);
        s.fs.seed_dir("/repo/d");
        assert_eq!(code(s.version("d").await), "InvalidArgument:files.notAFile");
        s.dispose().await;
    });
}

#[test]
fn classifies_unchanged_modified_deleted_and_created() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "abc")]);
        let seen = value(s.version("a.txt").await);
        let seen = seen.as_ref();
        assert_eq!(
            value(s.changed_since("a.txt", seen).await),
            ExternalChange::Unchanged
        );
        s.fs.seed([("/repo/a.txt", "abcd")]);
        assert_eq!(
            value(s.changed_since("a.txt", seen).await),
            ExternalChange::Modified
        );
        value(
            s.fs.remove(
                Path::new("/repo/a.txt"),
                &RemoveOptions { recursive: false },
                &CallOptions::default(),
            )
            .await,
        );
        assert_eq!(
            value(s.changed_since("a.txt", seen).await),
            ExternalChange::Deleted
        );
        assert_eq!(
            value(s.changed_since("a.txt", None).await),
            ExternalChange::Unchanged
        );
        s.fs.seed([("/repo/a.txt", "x")]);
        assert_eq!(
            value(s.changed_since("a.txt", None).await),
            ExternalChange::Created
        );
        s.dispose().await;
    });
}

#[test]
fn detects_a_same_size_rewrite_through_the_modification_time() {
    block(async {
        let s = setup().await;
        s.fs.seed([("/repo/a.txt", "abc")]);
        let seen = value(s.version("a.txt").await);
        s.fs.seed([("/repo/a.txt", "xyz")]);
        assert_eq!(
            value(s.changed_since("a.txt", seen.as_ref()).await),
            ExternalChange::Modified
        );
        s.dispose().await;
    });
}

#[test]
fn refuses_escaping_paths() {
    block(async {
        let s = setup().await;
        assert!(code(s.changed_since("../x", None).await).starts_with("InvalidArgument"));
        s.dispose().await;
    });
}
