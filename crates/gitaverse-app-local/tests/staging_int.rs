//! Port of `local/staging.int.test.ts`: staging, discard and restore commands on real
//! repositories, each with undo/redo compared to the observable state (untracked and ignored
//! files, which the state does not cover, are checked on disk).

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

use gitaverse_app_local::{
    ApplyPatchRequest, CleanRequest, DiscardInput, DiscardRequest, LocalPathList, SelectionOptions,
};
use gitaverse_application_testing::local::{RoundTripHooks, expect_err, expect_ok, round_trip};
use gitaverse_domain::{DiffLineKind, DiffOptions, Oid, RepoRelativePath};
use gitaverse_git_fixtures::{CommitOptions, RepoFixtureBuilder};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_patch::{HunkSelection, SelectedHunk};
use gitaverse_ports::DiffSpec;
use support::block;
use support::real::{Stack, lines, open_with, ro};

async fn open(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Stack {
    open_with(|b| {
        build(b.commit(
            "a",
            CommitOptions::with_files([
                ("README.md", "hello\n".to_owned()),
                ("src/app.ts", lines(20, "line")),
                ("docs/with space.md", "spaced\n".to_owned()),
                ("ünïcødé/файл.txt", "unicode\n".to_owned()),
            ]),
        ))
    })
    .await
}

fn paths(p: &[&str]) -> LocalPathList {
    LocalPathList::Paths(p.iter().map(|x| (*x).to_owned()).collect())
}

fn sel(path: &str, hunks: Vec<SelectedHunk>) -> HunkSelection {
    HunkSelection {
        path: RepoRelativePath::parse(path).unwrap(),
        hunks,
    }
}

fn so() -> SelectionOptions {
    SelectionOptions::default()
}

fn untracked() -> DiscardRequest {
    DiscardRequest {
        untracked: true,
        ..DiscardRequest::default()
    }
}

// stage / unstage

#[test]
#[ignore = "real-git"]
fn stages_and_unstages_files_with_spaces_and_unicode_names_undo_and_redo_restore_the_index() {
    block(async {
        let s = open(|b| b).await;
        s.write("docs/with space.md", "changed\n");
        s.write("ünïcødé/файл.txt", "changed too\n");
        round_trip(
            &s,
            s.services.staging.stage(
                &s.session,
                &paths(&["docs/with space.md", "ünïcødé/файл.txt"]),
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        round_trip(
            &s,
            s.services
                .staging
                .unstage(&s.session, &LocalPathList::All, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn accepts_absolute_paths_inside_the_worktree_and_refuses_paths_outside() {
    block(async {
        let s = open(|b| b).await;
        s.write("README.md", "changed\n");
        expect_ok(
            s.services
                .staging
                .stage(&s.session, &paths(&[&s.abs_str("README.md")]), &ro())
                .await,
        );
        assert!(s.state().index.iter().any(|l| l.ends_with("\tREADME.md")));
        expect_err(
            s.services
                .staging
                .stage(&s.session, &paths(&["/etc/passwd"]), &ro())
                .await,
            ErrorCode::InvalidArgument,
        );
        expect_err(
            s.services
                .staging
                .stage(&s.session, &paths(&["../outside"]), &ro())
                .await,
            ErrorCode::InvalidArgument,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn stages_everything_with_a_new_file_then_unstages_before_the_first_commit() {
    block(async {
        let s = open_with(|b| b.files([("new.txt", "x\n"), ("b.txt", "y\n")])).await;
        round_trip(
            &s,
            s.services
                .staging
                .stage(&s.session, &LocalPathList::All, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        round_trip(
            &s,
            s.services
                .staging
                .unstage(&s.session, &paths(&["new.txt"]), &ro()),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

async fn file_diff(s: &Stack, spec: DiffSpec, path: &str) -> gitaverse_domain::FileDiff {
    s.engine
        .diff
        .file(
            &s.session.info,
            &spec,
            &RepoRelativePath::parse(path).unwrap(),
            &DiffOptions::default(),
            &CallOptions::default(),
        )
        .await
        .unwrap()
}

#[test]
#[ignore = "real-git"]
fn stages_and_unstages_selected_lines_of_a_hunk() {
    block(async {
        let s = open(|b| b).await;
        let mut original: Vec<String> = lines(20, "line").split('\n').map(str::to_owned).collect();
        original[2] = "changed 3".to_owned();
        original[3] = "changed 4".to_owned();
        s.write("src/app.ts", &original.join("\n"));
        let diff = file_diff(&s, DiffSpec::Worktree, "src/app.ts").await;
        let hunk = &diff.hunks[0];
        let first_add = hunk
            .lines
            .iter()
            .position(|l| l.kind == DiffLineKind::Add)
            .unwrap();
        let first_del = hunk
            .lines
            .iter()
            .position(|l| l.kind == DiffLineKind::Del)
            .unwrap();
        let rt = round_trip(
            &s,
            s.services.staging.stage_hunks(
                &s.session,
                &sel(
                    "src/app.ts",
                    vec![SelectedHunk::with_lines(0, vec![first_del, first_add])],
                ),
                &so(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert!(rt.after.index.iter().any(|l| l.ends_with("\tsrc/app.ts")));
        // One line staged, the other still unstaged.
        let cached = file_diff(&s, DiffSpec::Index, "src/app.ts").await;
        let added: Vec<&str> = cached
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter(|l| l.kind == DiffLineKind::Add)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(added, ["changed 3"]);
        round_trip(
            &s,
            s.services.staging.unstage_hunks(
                &s.session,
                &sel("src/app.ts", vec![SelectedHunk::whole(0)]),
                &so(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_a_selection_that_no_longer_matches_the_diff() {
    block(async {
        let s = open(|b| b).await;
        let r = s
            .services
            .staging
            .stage_hunks(
                &s.session,
                &sel("src/app.ts", vec![SelectedHunk::whole(0)]),
                &so(),
            )
            .await;
        expect_err(r, ErrorCode::PreconditionFailed);
        assert!(s.journal.entries(&s.session).is_empty());
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn applies_a_raw_patch_to_the_index_and_the_worktree_undo_reverses_it() {
    block(async {
        let s = open(|b| b).await;
        s.write("README.md", "patched\n");
        let patch = s.git(&["diff", "--", "README.md"]);
        s.write("README.md", "hello\n");
        round_trip(
            &s,
            s.services.staging.apply_patch(
                &s.session,
                &patch,
                ApplyPatchRequest {
                    index: Some(true),
                    worktree: Some(true),
                    reverse: None,
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(s.read("README.md"), "patched\n");
        round_trip(
            &s,
            s.services.staging.apply_patch(
                &s.session,
                &patch,
                ApplyPatchRequest {
                    index: Some(true),
                    worktree: Some(false),
                    reverse: Some(true),
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

// discard

#[test]
#[ignore = "real-git"]
fn discards_tracked_changes_undo_restores_them_from_the_backup() {
    block(async {
        let s = open(|b| b).await;
        s.write("README.md", "precious work\n");
        round_trip(
            &s,
            s.services.staging.discard(
                &s.session,
                &DiscardInput::Paths(paths(&["README.md"])),
                DiscardRequest::default(),
                &so(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|(): &()| {
                    assert_eq!(s.read("README.md"), "hello\n");
                })),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("README.md"), "precious work\n");
                })),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn discards_staged_and_unstaged_changes_with_staged() {
    block(async {
        let s = open(|b| b).await;
        s.write("README.md", "staged\n");
        s.git(&["add", "README.md"]);
        s.write("README.md", "staged and more\n");
        round_trip(
            &s,
            s.services.staging.discard(
                &s.session,
                &DiscardInput::Paths(paths(&["README.md"])),
                DiscardRequest {
                    staged: true,
                    ..DiscardRequest::default()
                },
                &so(),
            ),
            RoundTripHooks {
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("README.md"), "staged and more\n");
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn deletes_untracked_and_ignored_files_undo_brings_them_back() {
    block(async {
        let s = open(|b| {
            b.commit(
                "ignore",
                CommitOptions::with_files([(".gitignore", "*.log\n")]),
            )
            .files([("scratch/new file.txt", "draft\n"), ("debug.log", "log\n")])
        })
        .await;
        round_trip(
            &s,
            s.services.staging.discard(
                &s.session,
                &DiscardInput::Paths(paths(&["scratch", "debug.log"])),
                DiscardRequest {
                    untracked: true,
                    ignored: true,
                    staged: false,
                },
                &so(),
            ),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|(): &()| {
                    assert!(!s.exists("scratch/new file.txt"));
                    assert!(!s.exists("debug.log"));
                })),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("scratch/new file.txt"), "draft\n");
                    assert_eq!(s.read("debug.log"), "log\n");
                })),
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn keeps_ignored_files_unless_asked() {
    block(async {
        let s = open(|b| {
            b.commit(
                "ignore",
                CommitOptions::with_files([(".gitignore", "*.log\n")]),
            )
            .files([("debug.log", "log\n"), ("u.txt", "u\n")])
        })
        .await;
        expect_ok(
            s.services
                .staging
                .discard(
                    &s.session,
                    &DiscardInput::Paths(LocalPathList::All),
                    untracked(),
                    &so(),
                )
                .await,
        );
        assert!(s.exists("debug.log"));
        assert!(!s.exists("u.txt"));
        expect_ok(s.undo().await);
        assert_eq!(s.read("u.txt"), "u\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn discards_selected_lines_only_undo_restores_the_file() {
    block(async {
        let s = open(|b| b).await;
        let mut edited: Vec<String> = lines(20, "line").split('\n').map(str::to_owned).collect();
        edited[0] = "first changed".to_owned();
        edited[15] = "sixteenth changed".to_owned();
        s.write("src/app.ts", &edited.join("\n"));
        let before = s.read("src/app.ts");
        round_trip(
            &s,
            s.services.staging.discard_hunks(
                &s.session,
                &sel("src/app.ts", vec![SelectedHunk::whole(0)]),
                &SelectionOptions {
                    context: Some(3),
                    ..SelectionOptions::default()
                },
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|(): &()| {
                    let now = s.read("src/app.ts");
                    assert!(!now.contains("first changed"));
                    assert!(now.contains("sixteenth changed"));
                })),
                after_undo: Some(Box::new(|| assert_eq!(s.read("src/app.ts"), before))),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn discards_a_crlf_file_and_restores_its_bytes_exactly() {
    block(async {
        let s = open(|b| {
            b.commit(
                "crlf",
                CommitOptions::with_files([("win.txt", "one\r\ntwo\r\nthree\r\n")]),
            )
        })
        .await;
        let original = s.read("win.txt");
        assert!(original.contains("\r\n"));
        s.write("win.txt", "one\r\nTWO\r\nthree\r\n");
        round_trip(
            &s,
            s.services.staging.discard(
                &s.session,
                &DiscardInput::Paths(paths(&["win.txt"])),
                DiscardRequest::default(),
                &so(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|(): &()| assert_eq!(s.read("win.txt"), original))),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("win.txt"), "one\r\nTWO\r\nthree\r\n");
                })),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn cleans_untracked_files_undo_restores_them() {
    block(async {
        let s = open(|b| b.files([("tmp/a.txt", "a\n"), ("b.txt", "b\n")])).await;
        let r = round_trip(
            &s,
            s.services
                .staging
                .clean(&s.session, &CleanRequest::default(), &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_: &Vec<String>| assert!(!s.exists("b.txt")))),
                after_undo: Some(Box::new(|| assert_eq!(s.read("tmp/a.txt"), "a\n"))),
            },
        )
        .await;
        let mut cleaned = r.value;
        cleaned.sort();
        assert_eq!(cleaned, ["b.txt", "tmp"]);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_while_another_process_holds_index_lock() {
    block(async {
        let s = open(|b| b).await;
        s.write("README.md", "x\n");
        std::fs::write(s.repo.git_dir().join("index.lock"), "").unwrap();
        expect_err(
            s.services
                .staging
                .stage(&s.session, &paths(&["README.md"]), &ro())
                .await,
            ErrorCode::IndexLocked,
        );
        expect_err(
            s.services
                .staging
                .discard(
                    &s.session,
                    &DiscardInput::Paths(paths(&["README.md"])),
                    DiscardRequest::default(),
                    &so(),
                )
                .await,
            ErrorCode::IndexLocked,
        );
        assert_eq!(s.read("README.md"), "x\n");
        s.dispose().await;
    });
}

// restore and revert from a commit

#[test]
#[ignore = "real-git"]
fn restores_files_as_they_were_in_an_older_commit_undo_restores_index_and_worktree() {
    block(async {
        let s = open(|b| {
            b.commit(
                "b",
                CommitOptions::with_files([("README.md", "second\n"), ("added.txt", "new\n")]),
            )
        })
        .await;
        s.write("src/app.ts", "dirty before\n");
        let a = Oid::parse(s.repo.oid("a")).unwrap();
        round_trip(
            &s,
            s.services.staging.restore_from_commit(
                &s.session,
                &a,
                &paths(&["README.md", "src/app.ts"]),
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|(): &()| {
                    assert_eq!(s.read("README.md"), "hello\n");
                })),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("README.md"), "second\n");
                    assert_eq!(s.read("src/app.ts"), "dirty before\n");
                })),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reverts_selected_lines_of_a_commit_into_the_worktree_and_the_index() {
    block(async {
        let s = open(|b| {
            let mut edited: Vec<String> =
                lines(20, "line").split('\n').map(str::to_owned).collect();
            edited[1] = "two changed".to_owned();
            edited[17] = "eighteen changed".to_owned();
            b.commit(
                "b",
                CommitOptions::with_files([("src/app.ts", edited.join("\n"))]),
            )
        })
        .await;
        let oid = Oid::parse(s.repo.oid("b")).unwrap();
        round_trip(
            &s,
            s.services.staging.revert_hunk_from_commit(
                &s.session,
                &oid,
                &sel("src/app.ts", vec![SelectedHunk::whole(0)]),
                false,
                &so(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|(): &()| {
                    let now = s.read("src/app.ts");
                    assert!(now.contains("line 2\n"));
                    assert!(now.contains("eighteen changed"));
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        expect_ok(s.undo().await);
        round_trip(
            &s,
            s.services.staging.revert_hunk_from_commit(
                &s.session,
                &oid,
                &sel("src/app.ts", vec![SelectedHunk::whole(1)]),
                true,
                &so(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

// Windows paths (TS `describe.skipIf(!isOs('win32'))`)

#[cfg(windows)]
#[test]
#[ignore = "real-git"]
fn accepts_backslash_and_drive_letter_paths_and_restores_crlf_files_exactly() {
    block(async {
        let s = open(|b| b).await;
        s.write("docs/with space.md", "changed\r\n");
        let unicode = s.abs_str("ünïcødé\\файл.txt");
        round_trip(
            &s,
            s.services.staging.stage(
                &s.session,
                &paths(&["docs\\with space.md", &unicode]),
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        let doc = s.abs_str("docs\\with space.md");
        round_trip(
            &s,
            s.services.staging.discard(
                &s.session,
                &DiscardInput::Paths(paths(&[&doc])),
                DiscardRequest::default(),
                &so(),
            ),
            RoundTripHooks {
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("docs/with space.md"), "changed\r\n");
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}
