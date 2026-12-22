//! What removing a worktree would lose, and the removal itself, on real repositories (F-066):
//! nothing goes that was not named, and nothing is half done.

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

use std::path::{Path, PathBuf};

use gitaverse_app_local::{WorktreeAddRequest, WorktreeLoss, WorktreeRemoveRequest};
use gitaverse_application_testing::local::{expect_err, expect_ok};
use gitaverse_domain::RepositoryOperationState;
use gitaverse_git_fixtures::{BranchOptions, CommitOptions, GitCallOptions};
use gitaverse_kernel::{CallOptions, ErrorCode};
use support::block;
use support::real::{Stack, open_with, ro};

/// `main` with a commit, an ignore file and `feature` one commit behind it.
async fn open() -> (Stack, PathBuf) {
    let s = open_with(|b| {
        b.commit(
            "a",
            CommitOptions::with_files([
                ("README.md", "hello\n"),
                (".gitignore", "target/\n.env\nclones/\n*.log\n"),
            ]),
        )
        .branch("feature", BranchOptions::default())
    })
    .await;
    let dir = std::fs::canonicalize(s.env.root())
        .unwrap()
        .join("linked trees");
    std::fs::create_dir_all(&dir).unwrap();
    (s, dir)
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn git(s: &Stack, at: &Path, args: &[&str]) -> String {
    let at = text(at);
    let mut all = vec!["-C", at.as_str()];
    all.extend(args);
    s.git(&all).trim().to_owned()
}

fn commit(s: &Stack, at: &Path, file: &str) {
    std::fs::write(at.join(file), "x\n").unwrap();
    git(s, at, &["add", file]);
    git(s, at, &["commit", "-qm", file]);
}

async fn add(s: &Stack, req: WorktreeAddRequest) {
    expect_ok(s.services.worktree.add(&s.session, &req, &ro()).await);
}

async fn add_branch(s: &Stack, path: &Path, name: &str) {
    add(
        s,
        WorktreeAddRequest {
            path: text(path),
            new_branch: Some(name.to_owned()),
            ..WorktreeAddRequest::default()
        },
    )
    .await;
}

async fn add_detached(s: &Stack, path: &Path) {
    add(
        s,
        WorktreeAddRequest {
            path: text(path),
            detach: true,
            ..WorktreeAddRequest::default()
        },
    )
    .await;
}

async fn loss(s: &Stack, path: &Path) -> WorktreeLoss {
    let o = CallOptions::default();
    s.services
        .worktree
        .loss(&s.session, &text(path), &o)
        .await
        .unwrap()
}

fn removal(path: &Path) -> WorktreeRemoveRequest {
    WorktreeRemoveRequest {
        path: text(path),
        ..WorktreeRemoveRequest::default()
    }
}

async fn undo(s: &Stack) -> gitaverse_kernel::Result<()> {
    s.journal
        .undo(&s.session, &*s.executor, &CallOptions::default())
        .await
        .map(|_| ())
}

async fn redo(s: &Stack) -> gitaverse_kernel::Result<()> {
    s.journal
        .redo(&s.session, &*s.executor, &CallOptions::default())
        .await
        .map(|_| ())
}

#[test]
fn a_clean_worktree_loses_nothing() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("clean");
        add_branch(&s, &wt, "clean").await;
        let l = loss(&s, &wt).await;
        assert_eq!(l.branch.as_deref(), Some("refs/heads/clean"));
        assert!(!l.missing);
        assert!(l.staged.is_empty() && l.unstaged.is_empty() && l.untracked.is_empty());
        assert!(l.ignored.is_empty() && l.settings.is_empty() && l.nested.is_empty());
        assert_eq!((l.commits, l.branch_commits), (0, 0));
        assert_eq!(l.operation, RepositoryOperationState::None);
        expect_ok(
            s.services
                .worktree
                .remove(&s.session, &removal(&wt), &ro())
                .await,
        );
        assert!(!wt.exists());
        s.dispose().await;
    });
}

#[test]
fn staged_changed_new_and_ignored_files_are_named_apart() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("dirty ñ 🚀");
        add_branch(&s, &wt, "dirty").await;
        std::fs::write(wt.join("staged.txt"), "1\n").unwrap();
        git(&s, &wt, &["add", "staged.txt"]);
        std::fs::write(wt.join("README.md"), "changed\n").unwrap();
        std::fs::create_dir_all(wt.join("notes")).unwrap();
        std::fs::write(wt.join("notes/one.md"), "1\n").unwrap();
        std::fs::write(wt.join("notes/two.md"), "2\n").unwrap();
        // Ignored below a new folder: git's short listing would hide it.
        std::fs::write(wt.join("notes/.env"), "KEY=1\n").unwrap();
        std::fs::write(wt.join(".env"), "KEY=1\n").unwrap();
        std::fs::write(wt.join("run.log"), "x\n").unwrap();
        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        std::fs::write(wt.join("target/debug/app"), "x\n").unwrap();
        let l = loss(&s, &wt).await;
        assert_eq!(l.staged, ["staged.txt"]);
        assert_eq!(l.unstaged, ["README.md"]);
        assert_eq!(l.untracked, ["notes/one.md", "notes/two.md"]);
        let mut settings = l.settings.clone();
        settings.sort();
        assert_eq!(settings, [".env", "notes/.env"]);
        let mut ignored = l.ignored.clone();
        ignored.sort();
        assert_eq!(ignored, ["run.log", "target/"]);
        let changes = s
            .services
            .worktree
            .changes(&s.session, &text(&wt), &CallOptions::default())
            .await
            .unwrap();
        assert_eq!(changes.changed, 4);
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &removal(&wt), &ro())
                .await,
            ErrorCode::UnstagedChanges,
        );
        assert!(wt.join("notes/one.md").exists());
        s.dispose().await;
    });
}

#[test]
fn a_rebase_that_stopped_is_an_operation_in_progress() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("rebase");
        add_branch(&s, &wt, "topic").await;
        std::fs::write(wt.join("README.md"), "topic\n").unwrap();
        git(&s, &wt, &["commit", "-qam", "topic"]);
        std::fs::write(s.repo.path().join("README.md"), "main\n").unwrap();
        s.git(&["commit", "-qam", "main"]);
        let at = text(&wt);
        let stopped = s
            .repo
            .git_with(
                &["-C", &at, "rebase", "main"],
                &GitCallOptions::expect_fail(),
            )
            .unwrap();
        assert_ne!(stopped.code, 0);
        let l = loss(&s, &wt).await;
        assert!(matches!(
            &l.operation,
            RepositoryOperationState::Rebase { head_name: Some(b), .. }
                if b.as_str() == "refs/heads/topic"
        ));
        assert_eq!(l.conflicted, ["README.md"]);
        s.dispose().await;
    });
}

#[test]
fn commits_of_a_detached_worktree_that_nothing_holds_are_counted() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("loose");
        add_detached(&s, &wt).await;
        assert_eq!(loss(&s, &wt).await.commits, 0);
        commit(&s, &wt, "one.txt");
        commit(&s, &wt, "two.txt");
        assert_eq!(loss(&s, &wt).await.commits, 2);
        // The folder can go missing; its commits are still told.
        std::fs::remove_dir_all(&wt).unwrap();
        let l = loss(&s, &wt).await;
        assert!(l.missing);
        assert_eq!(l.commits, 2);
        s.dispose().await;
    });
}

#[test]
fn a_branch_with_commits_of_its_own_is_deleted_only_when_that_was_agreed() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("topic");
        add_branch(&s, &wt, "topic").await;
        commit(&s, &wt, "one.txt");
        let l = loss(&s, &wt).await;
        assert_eq!((l.commits, l.branch_commits), (0, 1));
        // Giving up changed files is not giving up commits, and the refusal comes before the
        // folder is gone.
        for force in [false, true] {
            expect_err(
                s.services
                    .worktree
                    .remove(
                        &s.session,
                        &WorktreeRemoveRequest {
                            force,
                            delete_branch: true,
                            ..removal(&wt)
                        },
                        &ro(),
                    )
                    .await,
                ErrorCode::PreconditionFailed,
            );
            assert!(wt.join("one.txt").exists());
        }
        let tip = s.git(&["rev-parse", "topic"]);
        let done = expect_ok(
            s.services
                .worktree
                .remove(
                    &s.session,
                    &WorktreeRemoveRequest {
                        delete_branch: true,
                        force_delete_branch: true,
                        ..removal(&wt)
                    },
                    &ro(),
                )
                .await,
        );
        assert!(done.value.deleted_branch.is_some() && done.value.kept_branch.is_none());
        assert!(!wt.exists());
        undo(&s).await.unwrap();
        assert_eq!(s.git(&["rev-parse", "topic"]), tip);
        assert!(wt.join("one.txt").exists());
        s.dispose().await;
    });
}

#[test]
fn a_pushed_branch_goes_without_a_question_and_undo_brings_its_upstream_back() {
    block(async {
        let (s, dir) = open().await;
        let remote = dir.join("remote.git");
        s.git(&["init", "-q", "--bare", &text(&remote)]);
        s.git(&["remote", "add", "origin", &text(&remote)]);
        let wt = dir.join("topic");
        add_branch(&s, &wt, "topic").await;
        commit(&s, &wt, "one.txt");
        git(&s, &wt, &["push", "-qu", "origin", "topic"]);
        assert_eq!(loss(&s, &wt).await.branch_commits, 0);
        expect_ok(
            s.services
                .worktree
                .remove(
                    &s.session,
                    &WorktreeRemoveRequest {
                        delete_branch: true,
                        ..removal(&wt)
                    },
                    &ro(),
                )
                .await,
        );
        undo(&s).await.unwrap();
        assert_eq!(
            s.git(&["rev-parse", "--abbrev-ref", "topic@{upstream}"])
                .trim(),
            "origin/topic"
        );
        s.dispose().await;
    });
}

#[test]
fn a_new_branch_follows_the_remote_branch_it_starts_at_only_when_asked() {
    block(async {
        let (s, dir) = open().await;
        let remote = dir.join("remote.git");
        s.git(&["init", "-q", "--bare", &text(&remote)]);
        s.git(&["remote", "add", "origin", &text(&remote)]);
        s.git(&["push", "-q", "origin", "main:shared"]);
        // Whatever the user's settings say.
        s.git(&["config", "branch.autoSetupMerge", "false"]);
        for (name, track) in [("shared", true), ("mine", false)] {
            add(
                &s,
                WorktreeAddRequest {
                    path: text(&dir.join(name)),
                    new_branch: Some(name.to_owned()),
                    commitish: Some("origin/shared".to_owned()),
                    track: Some(track),
                    ..WorktreeAddRequest::default()
                },
            )
            .await;
        }
        assert_eq!(
            s.git(&[
                "for-each-ref",
                "--format=%(upstream:short)",
                "refs/heads/shared"
            ])
            .trim(),
            "origin/shared"
        );
        assert_eq!(
            s.git(&[
                "for-each-ref",
                "--format=%(upstream:short)",
                "refs/heads/mine"
            ])
            .trim(),
            ""
        );
        s.dispose().await;
    });
}

#[test]
fn repositories_below_ignored_or_new_folders_are_named() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("holder");
        add_branch(&s, &wt, "holder").await;
        for inner in ["clones/tool", "target", "sub"] {
            std::fs::create_dir_all(wt.join(inner)).unwrap();
            s.git(&["init", "-q", &text(&wt.join(inner))]);
            commit(&s, &wt.join(inner), "file.txt");
        }
        let mut nested = loss(&s, &wt).await.nested;
        nested.sort();
        assert_eq!(nested, ["clones/tool", "sub", "target"]);
        s.dispose().await;
    });
}

#[test]
fn a_folder_that_is_no_longer_connected_cannot_be_read() {
    block(async {
        let (s, _) = open().await;
        // Inside the main folder: git would answer for the main folder instead.
        let wt = std::fs::canonicalize(s.repo.path()).unwrap().join("inner");
        add_branch(&s, &wt, "inner").await;
        std::fs::remove_file(wt.join(".git")).unwrap();
        let o = CallOptions::default();
        let r = s.services.worktree.loss(&s.session, &text(&wt), &o).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::PreconditionFailed);
        let r = s
            .services
            .worktree
            .changes(&s.session, &text(&wt), &o)
            .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::PreconditionFailed);
        s.dispose().await;
    });
}

#[test]
fn undo_of_an_add_keeps_commits_and_local_settings_made_since() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("loose");
        add_detached(&s, &wt).await;
        std::fs::write(wt.join(".env"), "KEY=1\n").unwrap();
        assert_eq!(undo(&s).await.unwrap_err().code(), ErrorCode::UndoConflict);
        std::fs::remove_file(wt.join(".env")).unwrap();
        commit(&s, &wt, "one.txt");
        assert_eq!(undo(&s).await.unwrap_err().code(), ErrorCode::UndoConflict);
        assert!(wt.join("one.txt").exists());
        git(&s, &wt, &["reset", "-q", "--hard", "HEAD~1"]);
        undo(&s).await.unwrap();
        assert!(!wt.exists());
        s.dispose().await;
    });
}

#[test]
fn redo_of_a_forced_removal_does_not_force_again() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("topic");
        add_branch(&s, &wt, "topic").await;
        std::fs::write(wt.join("new.txt"), "1\n").unwrap();
        expect_ok(
            s.services
                .worktree
                .remove(
                    &s.session,
                    &WorktreeRemoveRequest {
                        force: true,
                        ..removal(&wt)
                    },
                    &ro(),
                )
                .await,
        );
        undo(&s).await.unwrap();
        std::fs::write(wt.join("later.txt"), "new work\n").unwrap();
        assert_eq!(redo(&s).await.unwrap_err().code(), ErrorCode::UndoConflict);
        assert!(wt.join("later.txt").exists());
        std::fs::remove_file(wt.join("later.txt")).unwrap();
        redo(&s).await.unwrap();
        assert!(!wt.exists());
        s.dispose().await;
    });
}
