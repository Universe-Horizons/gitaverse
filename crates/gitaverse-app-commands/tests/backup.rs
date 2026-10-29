//! Port of `commands/backup.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_app_commands::{BackupOptions, BackupOutcome, CommandContext, UndoBackupStrategy};
use gitaverse_application_testing::commands::{
    FAKE_ROOT, FakeGit, FakeGitOptions, GitObject, Harness, HarnessOptions, make_harness,
};
use gitaverse_domain::{RepoRelativePath, StatusCode, StatusEntry, StatusModes};
use gitaverse_kernel::{CancellationToken, ErrorCode};
use gitaverse_ports::{FileSystemPort, Pathspec, RemoveOptions};
use gitaverse_testing::FileSystemOp;
use support::{HookedFs, MappedStatus, code, run};

const BIG: BackupOptions = BackupOptions {
    include_ignored: false,
    max_bytes: 1 << 20,
};

fn all() -> Vec<Pathspec> {
    vec![Pathspec::new(".")]
}

async fn setup() -> Harness {
    let h = make_harness(HarnessOptions {
        samples: false,
        ..HarnessOptions::default()
    })
    .await;
    h.fake.commit_files(
        &[
            ("a.txt", "a\n"),
            ("src/deep/b.txt", "b\n"),
            ("keep.txt", "k\n"),
        ],
        "c",
    );
    h
}

/// Files of a backup commit, path → text.
fn files_of(h: &Harness, commit: &str) -> BTreeMap<String, String> {
    let Some(GitObject::Commit { tree, .. }) = h.fake.object(commit) else {
        panic!("not a commit");
    };
    h.fake
        .flatten(&tree)
        .into_iter()
        .map(|(p, x)| match h.fake.object(x.oid.as_str()) {
            Some(GitObject::Blob(data)) => (p, String::from_utf8_lossy(&data).into_owned()),
            _ => (p, String::new()),
        })
        .collect()
}

fn seed(h: &Harness, files: &[(&str, &str)]) {
    for (p, c) in files {
        h.fake.fs().seed_file(&format!("{FAKE_ROOT}/{p}"), c);
    }
}

fn entry(path: &str, x: StatusCode, y: StatusCode) -> StatusEntry {
    StatusEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        orig_path: None,
        index: x,
        worktree: y,
        submodule: None,
        modes: StatusModes {
            head: "000000".to_owned(),
            index: "000000".to_owned(),
            worktree: "000000".to_owned(),
        },
        conflict: None,
        path_lossy: false,
    }
}

/// `ctx` whose status port appends `extra` entries (TS contexts with a replaced status port).
fn with_entries(ctx: &CommandContext, extra: Vec<StatusEntry>) -> CommandContext {
    let mut c = ctx.clone();
    c.engine.status = MappedStatus::wrap(Arc::clone(&ctx.engine.status), move |mut e| {
        e.extend(extra.iter().cloned());
        e
    });
    c
}

fn captured(r: BackupOutcome) -> (Vec<String>, Vec<String>, String) {
    match r {
        BackupOutcome::Captured {
            commit,
            paths,
            skipped,
            ..
        } => (paths, skipped, commit.into_string()),
        other => panic!("expected a backup, got {other:?}"),
    }
}

#[test]
fn returns_null_when_nothing_under_the_paths_is_dirty() {
    run(async {
        let h = setup().await;
        assert_eq!(
            h.backup.capture(&h.context(), &all(), &BIG).await.unwrap(),
            None
        );
        assert_eq!(
            h.backup.capture(&h.context(), &[], &BIG).await.unwrap(),
            None
        );
        h.dispose().await;
    });
}

#[test]
fn captures_modified_staged_new_and_untracked_files_unicode_spaces_nested_not_clean_ones() {
    run(async {
        let h = setup().await;
        seed(
            &h,
            &[
                ("a.txt", "a changed\r\n"),
                ("src/deep/b.txt", "b changed\n"),
                ("neu ü 😀.txt", "untracked\n"),
                ("dir with space/x.md", "x\n"),
            ],
        );
        let r = h.backup.capture_detailed(&h.context(), &all(), &BIG).await;
        let (paths, skipped, commit) = captured(r.unwrap());
        assert_eq!(
            paths,
            [
                "a.txt",
                "dir with space/x.md",
                "neu ü 😀.txt",
                "src/deep/b.txt"
            ]
        );
        assert!(skipped.is_empty());
        assert_eq!(
            files_of(&h, &commit),
            BTreeMap::from([
                ("a.txt".to_owned(), "a changed\r\n".to_owned()),
                ("dir with space/x.md".to_owned(), "x\n".to_owned()),
                ("neu ü 😀.txt".to_owned(), "untracked\n".to_owned()),
                ("src/deep/b.txt".to_owned(), "b changed\n".to_owned()),
            ])
        );
        let plain = h
            .backup
            .capture(&h.context(), &[Pathspec::new("src")], &BIG)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            files_of(&h, plain.as_str()).keys().collect::<Vec<_>>(),
            ["src/deep/b.txt"]
        );
        h.dispose().await;
    });
}

#[test]
fn includes_ignored_files_only_when_asked() {
    run(async {
        let h = setup().await;
        h.fake.add_ignored("build");
        h.fake
            .fs()
            .seed_file(&format!("{FAKE_ROOT}/build/out.bin"), [0u8, 1, 2, 255]);
        assert_eq!(
            h.backup.capture(&h.context(), &all(), &BIG).await.unwrap(),
            None
        );
        let with_ignored = h
            .backup
            .capture(
                &h.context(),
                &all(),
                &BackupOptions {
                    include_ignored: true,
                    ..BIG
                },
            )
            .await
            .unwrap()
            .unwrap();
        let Some(GitObject::Commit { tree, .. }) = h.fake.object(with_ignored.as_str()) else {
            panic!("commit");
        };
        let entry = h.fake.flatten(&tree).remove("build/out.bin").unwrap();
        assert_eq!(
            h.fake.object(entry.oid.as_str()),
            Some(GitObject::Blob(vec![0, 1, 2, 255]))
        );
        h.dispose().await;
    });
}

#[test]
fn keeps_the_executable_bit() {
    run(async {
        let h = setup().await;
        seed(&h, &[("run.sh", "#!/bin/sh\n"), ("plain.txt", "p\n")]);
        h.fake.fs().chmod(&format!("{FAKE_ROOT}/run.sh"), 0o755);
        h.fake.fs().chmod(&format!("{FAKE_ROOT}/plain.txt"), 0o644);
        let r = h
            .backup
            .capture(
                &h.context(),
                &[Pathspec::new("run.sh"), Pathspec::new("plain.txt")],
                &BIG,
            )
            .await
            .unwrap()
            .unwrap();
        let Some(GitObject::Commit { tree, .. }) = h.fake.object(r.as_str()) else {
            panic!("commit");
        };
        let files = h.fake.flatten(&tree);
        assert_eq!(files["run.sh"].mode, "100755");
        // Any other mode is stored as a regular file.
        assert_eq!(files["plain.txt"].mode, "100644");
        // The strategy's `Debug` names it without its port.
        assert_eq!(format!("{:?}", h.backup), "UndoBackupStrategy { .. }");
        h.dispose().await;
    });
}

#[test]
fn skips_deleted_files_directories_lossy_names_and_files_that_vanish() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        h.fake
            .fs()
            .remove(
                std::path::Path::new(&format!("{FAKE_ROOT}/keep.txt")),
                &RemoveOptions { recursive: false },
                &ctx.call_options(),
            )
            .await
            .unwrap();
        seed(&h, &[("a.txt", "changed\n")]);
        let mut c = ctx.clone();
        c.engine.status = MappedStatus::wrap(Arc::clone(&ctx.engine.status), |entries| {
            let first = entries[0].clone();
            let lossy = StatusEntry {
                path: RepoRelativePath::parse("lossy\u{FFFD}.txt").unwrap(),
                path_lossy: true,
                ..first.clone()
            };
            let gone = StatusEntry {
                path: RepoRelativePath::parse("vanished.txt").unwrap(),
                index: StatusCode::Untracked,
                worktree: StatusCode::Untracked,
                ..first.clone()
            };
            let dir = StatusEntry {
                path: RepoRelativePath::parse("src").unwrap(),
                index: StatusCode::Untracked,
                worktree: StatusCode::Untracked,
                ..first.clone()
            };
            let sub = StatusEntry {
                path: RepoRelativePath::parse("sub").unwrap(),
                modes: StatusModes {
                    head: "160000".to_owned(),
                    index: "160000".to_owned(),
                    worktree: "160000".to_owned(),
                },
                ..first
            };
            let mut out = entries;
            out.extend([lossy, gone, dir, sub]);
            out
        });
        let r = h.backup.capture_detailed(&c, &all(), &BIG).await.unwrap();
        let (paths, skipped, _) = captured(r);
        // A directory entry (an untracked or ignored directory as a whole) is expanded.
        assert_eq!(paths, ["a.txt", "src/deep/b.txt"]);
        assert_eq!(skipped, ["lossy\u{FFFD}.txt", "vanished.txt"]);
        h.dispose().await;
    });
}

#[test]
fn expands_directories_but_skips_nested_repositories_links_and_invalid_names() {
    run(async {
        let h = setup().await;
        h.fake.add_ignored("out");
        seed(
            &h,
            &[
                ("out/a.log", "a\n"),
                ("out/sub/b.log", "b\n"),
                ("out/.git/HEAD", "nested\n"),
            ],
        );
        h.fake.fs().symlink(
            &format!("{FAKE_ROOT}/out/link"),
            &format!("{FAKE_ROOT}/a.txt"),
        );
        let ctx = h.context();
        let ignored = BackupOptions {
            include_ignored: true,
            max_bytes: 1 << 20,
        };
        // TS also injects `../escape`, which a `RepoRelativePath` cannot hold in Rust (waived:
        // the type rules out invalid names, so nothing is skipped for them).
        let out_dir = || entry("out/", StatusCode::Ignored, StatusCode::Ignored);
        let r = h
            .backup
            .capture_detailed(&with_entries(&ctx, vec![out_dir()]), &all(), &ignored)
            .await
            .unwrap();
        let (paths, skipped, _) = captured(r);
        assert_eq!(paths, ["out/a.log", "out/sub/b.log"]);
        assert!(skipped.is_empty());
        h.fake.fs().fail_next(FileSystemOp::ReadDir, ErrorCode::Io);
        let failed = h
            .backup
            .capture_detailed(&with_entries(&ctx, vec![out_dir()]), &all(), &ignored)
            .await;
        assert_eq!(code(&failed), Some(ErrorCode::Io));
        let ac = CancellationToken::new();
        let token = ac.clone();
        let fs = HookedFs::new(
            Arc::clone(h.fake.fs()),
            None,
            Some(Arc::new(move |_| token.cancel())),
        );
        let counting = UndoBackupStrategy::new(Arc::clone(&fs) as Arc<dyn FileSystemPort>);
        let aborted = counting
            .capture_detailed(
                &with_entries(&ctx, vec![out_dir()]).with_cancel(ac),
                &all(),
                &ignored,
            )
            .await;
        assert_eq!(code(&aborted), Some(ErrorCode::Cancelled));
        assert_eq!(fs.read_dirs(), 1);
        h.dispose().await;
    });
}

#[test]
fn reports_files_over_the_size_cap_without_storing_anything() {
    run(async {
        let h = setup().await;
        seed(&h, &[("a.txt", &"x".repeat(100))]);
        let objects = h.fake.count_calls("refUpdate.hashObject");
        let capped = BackupOptions {
            include_ignored: false,
            max_bytes: 99,
        };
        let r = h
            .backup
            .capture_detailed(&h.context(), &all(), &capped)
            .await
            .unwrap();
        assert_eq!(
            r,
            BackupOutcome::TooLarge {
                bytes: 100,
                max_bytes: 99
            }
        );
        assert_eq!(h.fake.count_calls("refUpdate.hashObject"), objects);
        assert_eq!(
            h.backup
                .capture(&h.context(), &all(), &capped)
                .await
                .unwrap(),
            None
        );
        h.dispose().await;
    });
}

#[test]
fn stops_walking_a_directory_once_the_size_cap_is_passed() {
    run(async {
        let h = setup().await;
        h.fake.add_ignored("out");
        for i in 0..20 {
            h.fake
                .fs()
                .seed_file(&format!("{FAKE_ROOT}/out/f{i:02}.log"), "x".repeat(10));
        }
        let fs = HookedFs::new(Arc::clone(h.fake.fs()), None, None);
        let counting = UndoBackupStrategy::new(Arc::clone(&fs) as Arc<dyn FileSystemPort>);
        let ctx = h.context();
        // One entry for the whole directory, as `status --ignored` reports it.
        let mut as_directory = ctx.clone();
        as_directory.engine.status = MappedStatus::wrap(Arc::clone(&ctx.engine.status), |_| {
            vec![entry("out", StatusCode::Ignored, StatusCode::Ignored)]
        });
        let r = counting
            .capture_detailed(
                &as_directory,
                &all(),
                &BackupOptions {
                    include_ignored: true,
                    max_bytes: 25,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            r,
            BackupOutcome::TooLarge {
                bytes: 30,
                max_bytes: 25
            }
        );
        // The directory and three files were examined, not all twenty.
        assert_eq!(fs.stats(), 4);
        let fits = counting
            .capture_detailed(
                &as_directory,
                &all(),
                &BackupOptions {
                    include_ignored: true,
                    max_bytes: 200,
                },
            )
            .await
            .unwrap();
        assert_eq!(captured(fits).0.len(), 20);
        h.dispose().await;
    });
}

#[test]
fn returns_null_for_a_bare_repository() {
    run(async {
        // TS copies the session with a bare `RepositoryInfo`; Rust opens a bare fake.
        let h = make_harness(HarnessOptions {
            samples: false,
            fake: Some(FakeGit::with_options(&FakeGitOptions {
                bare: true,
                ..FakeGitOptions::default()
            })),
            ..HarnessOptions::default()
        })
        .await;
        assert!(h.session.info.worktree.is_none());
        let r = h.backup.capture(&h.context(), &all(), &BIG).await;
        assert_eq!(r.unwrap(), None);
        h.dispose().await;
    });
}

#[test]
fn propagates_file_system_and_object_failures_and_cancellation() {
    run(async {
        let h = setup().await;
        seed(&h, &[("a.txt", "changed\n"), ("b.txt", "new\n")]);
        let ctx = h.context();
        h.fake.fs().fail_next(FileSystemOp::Stat, ErrorCode::Io);
        assert!(h.backup.capture(&ctx, &all(), &BIG).await.is_err());
        h.fake.fs().fail_next(FileSystemOp::ReadFile, ErrorCode::Io);
        assert!(h.backup.capture(&ctx, &all(), &BIG).await.is_err());
        h.fake
            .fs()
            .fail_next(FileSystemOp::ReadFile, ErrorCode::NotFound);
        let vanished = h.backup.capture_detailed(&ctx, &all(), &BIG).await.unwrap();
        assert_eq!(captured(vanished).1, ["a.txt"]);
        for m in [
            "refUpdate.hashObject",
            "refUpdate.mktree",
            "refUpdate.commitTree",
            "status.status",
        ] {
            h.fake.fail_next(m, ErrorCode::Io);
            let r = h.backup.capture(&ctx, &all(), &BIG).await;
            assert_eq!(code(&r), Some(ErrorCode::Io), "{m}");
        }
        seed(&h, &[("src/n.txt", "n\n")]);
        h.fake.fail_next("refUpdate.mktree", ErrorCode::Io);
        assert!(h.backup.capture(&ctx, &all(), &BIG).await.is_err());
        let ac = CancellationToken::new();
        ac.cancel();
        let aborted = h.backup.capture(&ctx.with_cancel(ac), &all(), &BIG).await;
        assert_eq!(code(&aborted), Some(ErrorCode::Cancelled));
        // Aborting between the size pass and the read pass.
        let ac2 = CancellationToken::new();
        let token = ac2.clone();
        let fs = HookedFs::new(
            Arc::clone(h.fake.fs()),
            Some(Arc::new(move |n| {
                if n == 2 {
                    token.cancel();
                }
            })),
            None,
        );
        let strategy = UndoBackupStrategy::new(Arc::clone(&fs) as Arc<dyn FileSystemPort>);
        let late = strategy.capture(&ctx.with_cancel(ac2), &all(), &BIG).await;
        assert_eq!(code(&late), Some(ErrorCode::Cancelled));
        h.dispose().await;
    });
}
