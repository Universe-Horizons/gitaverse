//! Methods of working files (over a scripted service) and the terminal (over a fake pty);
//! port of `files-terminal.test.ts`.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, Payload};
use gitaverse_api_productivity::methods::{
    FilesChangedSince, FilesRead, FilesVersion, FilesWrite, TerminalClose, TerminalList,
    TerminalOpen, TerminalReplay, TerminalResize, TerminalWrite,
};
use gitaverse_api_productivity::{
    FileVersionDto, FilesChangedSinceParams, FilesReadParams, FilesVersionParams, FilesWriteParams,
    TerminalCloseParams, TerminalInput, TerminalListParams, TerminalOpenParams, TerminalOpenResult,
    TerminalReplayParams, TerminalResizeParams, TerminalWriteParams, WorkingFileDto,
};
use gitaverse_application::{
    ExpectedVersion, ExternalChange, FileVersion, TerminalState, WritableEncoding, WriteEol,
    WriteFileOptions,
};
use gitaverse_domain::{EolStyle, TextEncodingName};
use gitaverse_kernel::{AppError, ErrorCode, Message};
use proptest::strategy::Strategy;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestRunner};
use serde_json::json;
use support::fakes::{FileCall, sample_file};
use support::unit_rig::{Omit, UnitRig, boot, boot_without};
use support::{code_of, lock, must, run, settle};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn read_params(repo_id: &str, path: &str) -> FilesReadParams {
    FilesReadParams {
        repo_id: repo_id.to_owned(),
        path: path.to_owned(),
        encoding: None,
        max_bytes: None,
    }
}

fn write_params(repo_id: &str) -> FilesWriteParams {
    FilesWriteParams {
        repo_id: repo_id.to_owned(),
        path: "a.txt".to_owned(),
        content: "hello\r\n".to_owned(),
        encoding: WritableEncoding::Utf8,
        eol: WriteEol::Crlf,
        bom: None,
        stage: None,
        expected: None,
    }
}

// --- files.read ---------------------------------------------------------------------------------

#[test]
fn maps_the_file_keeps_crlf_and_unicode_byte_exact_and_passes_options() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        {
            let mut f = lock(&rig.files.file);
            f.content = "zeile ü\r\n日本語 🎉\r\n".to_owned();
            f.eol = EolStyle::Crlf;
            f.bom = true;
            f.encoding = TextEncodingName::Utf16Le;
        }
        let mut p = read_params(&rig.repo_id, "dir/a.txt");
        p.encoding = Some(WritableEncoding::Utf16Le);
        p.max_bytes = Some(1000);
        let r = must(rig.client.call::<FilesRead>(p, &o()).await);
        assert_eq!(
            r,
            WorkingFileDto {
                path: "a.txt".into(),
                binary: false,
                content: "zeile ü\r\n日本語 🎉\r\n".into(),
                encoding: TextEncodingName::Utf16Le,
                bom: true,
                eol: EolStyle::Crlf,
                lossy: false,
                symlink: false,
                version: FileVersionDto {
                    mtime_ms: 1000.0,
                    size: 14
                },
            }
        );
        let FileCall::Read { path, o } = &rig.files.calls()[0] else {
            panic!("not a read");
        };
        assert_eq!(path, "dir/a.txt");
        assert_eq!(o.encoding.as_deref(), Some("utf-16le"));
        assert_eq!(o.max_bytes, Some(1000));
        rig.dispose().await;
    });
}

#[test]
fn a_binary_file_arrives_flagged_with_empty_content() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        {
            let mut f = lock(&rig.files.file);
            *f = sample_file();
            f.binary = true;
            f.content = String::new();
            f.encoding = TextEncodingName::Binary;
        }
        let r = must(
            rig.client
                .call::<FilesRead>(read_params(&rig.repo_id, "img.png"), &o())
                .await,
        );
        assert!(r.binary);
        assert_eq!(r.content, "");
        assert_eq!(r.encoding, TextEncodingName::Binary);
        rig.dispose().await;
    });
}

#[test]
fn passes_service_errors_through_not_found_too_large_outside_the_tree() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for code in [
            ErrorCode::NotFound,
            ErrorCode::PreconditionFailed,
            ErrorCode::InvalidArgument,
        ] {
            *lock(&rig.files.failure) = Some(AppError::new(code, Message::new("f", "f")));
            let r = rig
                .client
                .call::<FilesRead>(read_params(&rig.repo_id, "x"), &o())
                .await;
            assert_eq!(code_of(r), code);
        }
        rig.dispose().await;
    });
}

#[test]
fn refuses_an_unknown_repository_without_calling_the_service() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = rig
            .client
            .call::<FilesRead>(read_params("r-9", "x"), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::NotFound);
        assert!(rig.files.calls().is_empty());
        rig.dispose().await;
    });
}

// --- files.write --------------------------------------------------------------------------------

#[test]
fn hands_the_request_to_the_service_as_one_command_and_hides_undo_internals() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let mut p = write_params(&rig.repo_id);
        p.bom = Some(true);
        p.stage = Some(true);
        p.expected = Some(Some(FileVersionDto {
            mtime_ms: 1000.0,
            size: 14,
        }));
        let r = must(rig.client.call::<FilesWrite>(p, &o()).await);
        assert_eq!(r.op_id, "op-1");
        assert_eq!(r.journal_entry_id.as_deref(), Some("j1"));
        let v = &r.value;
        assert_eq!(v.path, "a.txt");
        assert!(!v.created && v.changed && v.staged);
        assert_eq!(v.bytes, 14);
        assert!(v.created_dirs.is_empty());
        assert_eq!(
            v.version,
            FileVersionDto {
                mtime_ms: 2000.0,
                size: 14
            }
        );
        let text = serde_json::to_string(&r).unwrap();
        assert!(
            !text.contains("indexAfter")
                && !text.contains("\"before\"")
                && !text.contains("\"after\"")
        );
        let FileCall::Write {
            path,
            content,
            options,
            run,
        } = &rig.files.calls()[0]
        else {
            panic!("not a write");
        };
        assert_eq!(path, "a.txt");
        assert_eq!(content, "hello\r\n");
        assert_eq!(
            *options,
            WriteFileOptions {
                encoding: WritableEncoding::Utf8,
                eol: WriteEol::Crlf,
                bom: Some(true),
                stage: Some(true),
                expected: ExpectedVersion::Version(FileVersion {
                    mtime_ms: 1000.0,
                    size: 14
                }),
            }
        );
        // The correlation id is the operation id, so `commands.cancel` reaches the command.
        assert!(run.op_id.is_some());
        assert_eq!(run.op_id, run.call.correlation_id);
        rig.dispose().await;
    });
}

#[test]
fn expected_null_means_the_file_must_not_exist_and_is_passed_as_null() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let mut p = write_params(&rig.repo_id);
        p.expected = Some(None);
        must(rig.client.call::<FilesWrite>(p, &o()).await);
        must(
            rig.client
                .call::<FilesWrite>(write_params(&rig.repo_id), &o())
                .await,
        );
        let calls = rig.files.calls();
        let expected: Vec<ExpectedVersion> = calls
            .iter()
            .map(|c| match c {
                FileCall::Write { options, .. } => options.expected,
                _ => panic!("not a write"),
            })
            .collect();
        assert_eq!(expected, [ExpectedVersion::Absent, ExpectedVersion::Any]);
        rig.dispose().await;
    });
}

#[test]
fn passes_stale_and_other_failures_through() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.files.failure) = Some(
            AppError::new(
                ErrorCode::Stale,
                Message::new("files.stale", "The file changed on disk."),
            )
            .with_detail("what", "modified"),
        );
        let r = rig
            .client
            .call::<FilesWrite>(write_params(&rig.repo_id), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::Stale);
        rig.dispose().await;
    });
}

#[test]
fn refuses_over_long_content_and_bad_encodings_before_the_service_sees_them() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let mut big = write_params(&rig.repo_id);
        big.content = "x".repeat(16 * 1024 * 1024 + 1);
        assert_eq!(
            code_of(rig.client.call::<FilesWrite>(big, &o()).await),
            ErrorCode::InvalidArgument
        );
        // `binary` is not a writable encoding; only an untyped caller can send it.
        let params = json!({
            "repoId": rig.repo_id, "path": "a.txt", "content": "hello\r\n",
            "encoding": "binary", "eol": "crlf"
        });
        let r = rig
            .client
            .call_payload("files.write", Payload::Json(params), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::InvalidArgument);
        assert!(rig.files.calls().is_empty());
        rig.dispose().await;
    });
}

// --- files.version and files.changedSince -------------------------------------------------------

#[test]
fn answer_versions_nulls_and_the_change_kind() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let version = || FilesVersionParams {
            repo_id: rig.repo_id.clone(),
            path: "a".into(),
        };
        let r = must(rig.client.call::<FilesVersion>(version(), &o()).await);
        assert_eq!(
            r.version,
            Some(FileVersionDto {
                mtime_ms: 1000.0,
                size: 14
            })
        );
        *lock(&rig.files.version) = None;
        assert!(
            must(rig.client.call::<FilesVersion>(version(), &o()).await)
                .version
                .is_none()
        );
        for change in [
            ExternalChange::Unchanged,
            ExternalChange::Modified,
            ExternalChange::Deleted,
            ExternalChange::Created,
        ] {
            *lock(&rig.files.change) = change;
            let r = must(
                rig.client
                    .call::<FilesChangedSince>(
                        FilesChangedSinceParams {
                            repo_id: rig.repo_id.clone(),
                            path: "a".into(),
                            seen: None,
                        },
                        &o(),
                    )
                    .await,
            );
            assert_eq!(r.change, change);
        }
        let Some(FileCall::ChangedSince { seen, .. }) = rig.files.calls().last().cloned() else {
            panic!("not changedSince");
        };
        assert!(seen.is_none());
        rig.dispose().await;
    });
}

#[test]
fn are_unsupported_without_the_service() {
    run(|spawn| async move {
        let rig = boot_without(&spawn, &[Omit::Files]).await;
        let version = rig
            .client
            .call::<FilesVersion>(
                FilesVersionParams {
                    repo_id: rig.repo_id.clone(),
                    path: "a".into(),
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(version), ErrorCode::Unsupported);
        let read = rig
            .client
            .call::<FilesRead>(read_params(&rig.repo_id, "a"), &o())
            .await;
        assert_eq!(code_of(read), ErrorCode::Unsupported);
        rig.dispose().await;
    });
}

// --- terminal -----------------------------------------------------------------------------------

fn open_params(repo_id: &str) -> TerminalOpenParams {
    TerminalOpenParams {
        repo_id: repo_id.to_owned(),
        worktree: None,
        cols: None,
        rows: None,
        env: None,
    }
}

async fn open(rig: &UnitRig) -> TerminalOpenResult {
    let mut p = open_params(&rig.repo_id);
    p.cols = Some(100);
    p.rows = Some(30);
    must(rig.client.call::<TerminalOpen>(p, &o()).await)
}

async fn write(c: &ApiClient, id: &str, data: TerminalInput) -> Result<(), ErrorDto> {
    c.call::<TerminalWrite>(
        TerminalWriteParams {
            id: id.to_owned(),
            data,
        },
        &o(),
    )
    .await
    .map(drop)
}

fn text(s: &str) -> TerminalInput {
    TerminalInput::Text(s.to_owned())
}

fn bytes(b: &[u8]) -> TerminalInput {
    TerminalInput::Bytes(b.to_vec())
}

async fn list(
    c: &ApiClient,
    p: TerminalListParams,
) -> Vec<gitaverse_api_productivity::TerminalInfoDto> {
    must(c.call::<TerminalList>(p, &o()).await).terminals
}

#[test]
fn opens_a_terminal_in_the_worktree_with_the_requested_size_and_lists_it() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = open(&rig).await;
        let i = &t.info;
        assert_eq!(i.id, t.id);
        assert_eq!(i.repo_id, rig.repo_id);
        assert_eq!(i.state, TerminalState::Running);
        assert_eq!((i.cols, i.rows), (100, 30));
        assert_eq!((i.worktree.as_str(), i.cwd.as_str()), ("/repo", "/repo"));
        let spawned = rig.pty.spawned();
        assert_eq!(spawned[0].cwd.to_string_lossy(), "/repo");
        assert_eq!(spawned[0].shell.executable.to_string_lossy(), "/bin/sh");
        let ids: Vec<String> = list(&rig.client, TerminalListParams::default())
            .await
            .into_iter()
            .map(|x| x.id)
            .collect();
        assert_eq!(ids, std::slice::from_ref(&t.id));
        let by_repo = TerminalListParams {
            repo_id: Some(rig.repo_id.clone()),
            worktree: None,
        };
        assert_eq!(list(&rig.client, by_repo).await.len(), 1);
        let elsewhere = TerminalListParams {
            repo_id: None,
            worktree: Some("/elsewhere".into()),
        };
        assert!(list(&rig.client, elsewhere).await.is_empty());
        rig.dispose().await;
    });
}

#[test]
fn passes_an_environment_and_refuses_another_directory_than_a_worktree_of_the_repository() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let mut p = open_params(&rig.repo_id);
        p.env = Some([("FOO".to_owned(), "bar".to_owned())].into_iter().collect());
        must(rig.client.call::<TerminalOpen>(p, &o()).await);
        assert_eq!(
            rig.pty.spawned()[0].env.get("FOO").map(String::as_str),
            Some("bar")
        );
        assert_eq!(rig.pty.spawned()[0].env.len(), 1);
        let mut p = open_params(&rig.repo_id);
        p.worktree = Some("/etc".into());
        assert_eq!(
            code_of(rig.client.call::<TerminalOpen>(p, &o()).await),
            ErrorCode::InvalidArgument
        );
        assert_eq!(rig.pty.spawned().len(), 1);
        rig.dispose().await;
    });
}

#[test]
fn a_pty_that_cannot_start_is_an_error() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.pty.fail_with) = Some(AppError::new(
            ErrorCode::NotFound,
            Message::new("pty", "no shell"),
        ));
        let r = rig
            .client
            .call::<TerminalOpen>(open_params(&rig.repo_id), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn writes_text_and_bytes_a_character_split_across_two_byte_writes_arrives_whole() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = open(&rig).await;
        must(write(&rig.client, &t.id, text("ls\r")).await);
        let euro = "€".as_bytes();
        must(write(&rig.client, &t.id, bytes(&euro[..1])).await);
        must(write(&rig.client, &t.id, bytes(&euro[1..])).await);
        must(write(&rig.client, &t.id, bytes("日本🎉\n".as_bytes())).await);
        assert_eq!(rig.pty.last().written().concat(), "ls\r€日本🎉\n");
        rig.dispose().await;
    });
}

#[test]
fn text_after_an_incomplete_byte_sequence_keeps_the_order_and_does_not_corrupt_later_bytes() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = open(&rig).await;
        let euro = "€".as_bytes();
        must(write(&rig.client, &t.id, bytes(&euro[..2])).await);
        must(write(&rig.client, &t.id, text("a")).await);
        must(write(&rig.client, &t.id, bytes("b€".as_bytes())).await);
        assert_eq!(rig.pty.last().written().concat(), "\u{FFFD}ab€");
        rig.dispose().await;
    });
}

#[test]
fn any_split_of_a_byte_string_decodes_to_the_same_text_property() {
    // fast-check drove the async calls itself; here the cases are drawn up front and each one
    // runs through the API (40 cases, as in TS).
    let mut runner = TestRunner::new(Config::with_cases(40));
    let strategy = (
        proptest::string::string_regex("(?s).{1,40}").unwrap(),
        proptest::collection::vec(0usize..=100, 0..=6),
    );
    let cases: Vec<(String, Vec<usize>)> = (0..40)
        .map(|_| strategy.new_tree(&mut runner).unwrap().current())
        .collect();
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = open(&rig).await;
        for (text, cuts) in cases {
            let bytes_of = text.as_bytes();
            let mut points: Vec<usize> = cuts.iter().map(|c| c % (bytes_of.len() + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let before = rig.pty.last().written().len();
            let mut from = 0;
            for p in points.into_iter().chain([bytes_of.len()]) {
                if p > from {
                    must(write(&rig.client, &t.id, bytes(&bytes_of[from..p])).await);
                }
                from = from.max(p);
            }
            assert_eq!(rig.pty.last().written()[before..].concat(), text);
        }
        rig.dispose().await;
    });
}

#[test]
fn unknown_terminals_are_not_found_for_every_method() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        let id = || "term-999".to_owned();
        assert_eq!(
            code_of(write(c, &id(), text("x")).await),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(write(c, &id(), bytes(&[1])).await),
            ErrorCode::NotFound
        );
        let resize = c
            .call::<TerminalResize>(
                TerminalResizeParams {
                    id: id(),
                    cols: 1,
                    rows: 1,
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(resize), ErrorCode::NotFound);
        let close = c
            .call::<TerminalClose>(TerminalCloseParams { id: id() }, &o())
            .await;
        assert_eq!(code_of(close), ErrorCode::NotFound);
        let replay = c
            .call::<TerminalReplay>(TerminalReplayParams { id: id() }, &o())
            .await;
        assert_eq!(code_of(replay), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn resizes_and_refuses_a_size_the_pty_rejects() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = open(&rig).await;
        let resize = |cols, rows| TerminalResizeParams {
            id: t.id.clone(),
            cols,
            rows,
        };
        must(
            rig.client
                .call::<TerminalResize>(resize(120, 40), &o())
                .await,
        );
        assert_eq!(rig.pty.last().size(), (120, 40));
        assert_eq!(
            code_of(
                rig.client
                    .call::<TerminalResize>(resize(5000, 5000), &o())
                    .await
            ),
            ErrorCode::InvalidArgument
        );
        rig.dispose().await;
    });
}

#[test]
fn writing_to_an_exited_terminal_fails_close_removes_it() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = open(&rig).await;
        rig.pty.last().end(3);
        settle().await;
        assert_eq!(
            code_of(write(&rig.client, &t.id, text("x")).await),
            ErrorCode::PreconditionFailed
        );
        let listed = list(&rig.client, TerminalListParams::default()).await;
        assert_eq!(listed[0].state, TerminalState::Exited);
        assert_eq!(listed[0].exit.unwrap().exit_code, 3);
        let close = || TerminalCloseParams { id: t.id.clone() };
        must(rig.client.call::<TerminalClose>(close(), &o()).await);
        assert!(
            list(&rig.client, TerminalListParams::default())
                .await
                .is_empty()
        );
        assert_eq!(
            code_of(rig.client.call::<TerminalClose>(close(), &o()).await),
            ErrorCode::NotFound
        );
        rig.dispose().await;
    });
}

#[test]
fn replay_returns_the_buffered_output_as_utf8_bytes_with_the_offset_to_continue_at() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = open(&rig).await;
        rig.pty.last().emit("héllo ");
        rig.pty.last().emit("日本語 🎉\r\n");
        let replay = || TerminalReplayParams { id: t.id.clone() };
        let r = must(rig.client.call::<TerminalReplay>(replay(), &o()).await);
        let all = "héllo 日本語 🎉\r\n";
        assert_eq!(String::from_utf8(r.data).unwrap(), all);
        assert!(!r.truncated);
        assert_eq!(r.offset, all.encode_utf16().count() as u64);
        assert_eq!(r.info.id, t.id);
        // Replaying does not leave a listener behind.
        rig.pty.last().emit("more");
        let again = must(rig.client.call::<TerminalReplay>(replay(), &o()).await);
        assert!(String::from_utf8(again.data).unwrap().contains("more"));
        rig.dispose().await;
    });
}

#[test]
fn is_unsupported_without_the_service() {
    run(|spawn| async move {
        let rig = boot_without(&spawn, &[Omit::Terminal]).await;
        let c = &rig.client;
        assert_eq!(
            code_of(
                c.call::<TerminalOpen>(open_params(&rig.repo_id), &o())
                    .await
            ),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code_of(
                c.call::<TerminalList>(TerminalListParams::default(), &o())
                    .await
            ),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code_of(write(c, "x", text("y")).await),
            ErrorCode::Unsupported
        );
        rig.dispose().await;
    });
}

#[test]
fn open_for_an_unknown_repository_is_not_found_and_starts_no_process() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = rig
            .client
            .call::<TerminalOpen>(open_params("r-404"), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::NotFound);
        assert!(rig.pty.spawned().is_empty());
        rig.dispose().await;
    });
}
