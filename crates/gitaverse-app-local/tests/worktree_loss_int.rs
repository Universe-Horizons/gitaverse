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
        let mut build = l.build.clone();
        build.sort();
        assert_eq!(build, ["run.log", "target/"]);
        assert!(l.ignored.is_empty());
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

// ---- what a review found: work that went without a word --------------------------------------

/// A removal that was agreed to after `seen` was read.
fn agreed(path: &Path, seen: &WorktreeLoss) -> WorktreeRemoveRequest {
    WorktreeRemoveRequest {
        force: true,
        agreed: Some(seen.fingerprint.clone()),
        ..removal(path)
    }
}

/// Writes a hook of the repository.
fn hook(s: &Stack, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let path = s.repo.path().join(".git/hooks").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn has_branch(s: &Stack, name: &str) -> bool {
    !s.git(&["branch", "--list", name]).trim().is_empty()
}

/// Leaves a rebase of the last commit of the worktree at `path` in progress.
fn stop_a_rebase(s: &Stack, path: &Path) {
    let at = text(path);
    let stopped = s
        .repo
        .git_with(
            &["-C", &at, "rebase", "-x", "false", "HEAD~1"],
            &GitCallOptions::expect_fail(),
        )
        .unwrap();
    assert_ne!(stopped.code, 0);
}

/// The words of a refused undo or redo.
fn why(r: gitaverse_kernel::Result<()>) -> String {
    let e = r.unwrap_err();
    assert_eq!(e.code(), ErrorCode::UndoConflict);
    e.message().fallback.to_string()
}

fn clone_into(s: &Stack, at: &Path) {
    std::fs::create_dir_all(at).unwrap();
    s.git(&["init", "-q", &text(at)]);
    commit(s, at, "own.txt");
}

#[test]
fn a_removal_that_waited_does_not_delete_what_came_meanwhile() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("agent");
        add_branch(&s, &wt, "agent").await;
        std::fs::write(wt.join("seen.txt"), "1\n").unwrap();
        let seen = loss(&s, &wt).await;
        // A checkout holds the write lock for a while.
        hook(&s, "post-checkout", "sleep 2");
        let slow = async {
            s.services
                .branch
                .checkout(
                    &s.session,
                    "feature",
                    &gitaverse_app_local::CheckoutRequest::default(),
                    &ro(),
                )
                .await
        };
        let late = wt.join("late.txt");
        let remove = async {
            smol::Timer::after(std::time::Duration::from_millis(300)).await;
            let request = agreed(&wt, &seen);
            let run = ro();
            let removal = s.services.worktree.remove(&s.session, &request, &run);
            let write = async {
                smol::Timer::after(std::time::Duration::from_millis(700)).await;
                std::fs::write(&late, "hours of work\n").unwrap();
            };
            smol::future::zip(removal, write).await.0
        };
        let (switched, removed) = smol::future::zip(slow, remove).await;
        expect_ok(switched);
        expect_err(removed, ErrorCode::Stale);
        assert!(late.exists());
        // What is there now can be agreed to.
        let now = loss(&s, &wt).await;
        assert_ne!(now.fingerprint, seen.fingerprint);
        expect_ok(
            s.services
                .worktree
                .remove(&s.session, &agreed(&wt, &now), &ro())
                .await,
        );
        assert!(!wt.exists());
        s.dispose().await;
    });
}

/// Its name was in the question; what was written since was not.
#[test]
fn an_agreed_removal_stops_for_a_file_that_somebody_went_on_writing() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("agent");
        add_branch(&s, &wt, "agent").await;
        for (file, more) in [
            ("README.md", "hello and more\n"),
            ("new.txt", "2\n"),
            (".env", "KEY=2\n"),
        ] {
            std::fs::write(wt.join(file), "1\n").unwrap();
            let seen = loss(&s, &wt).await;
            assert_eq!(loss(&s, &wt).await.fingerprint, seen.fingerprint);
            // The same size a moment later is told by the time.
            smol::Timer::after(std::time::Duration::from_millis(20)).await;
            std::fs::write(wt.join(file), more).unwrap();
            expect_err(
                s.services
                    .worktree
                    .remove(&s.session, &agreed(&wt, &seen), &ro())
                    .await,
                ErrorCode::Stale,
            );
            assert_eq!(std::fs::read_to_string(wt.join(file)).unwrap(), more);
        }
        s.dispose().await;
    });
}

#[test]
fn an_agreed_removal_never_opens_a_lock() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("agent");
        add_branch(&s, &wt, "agent").await;
        std::fs::write(wt.join("new.txt"), "1\n").unwrap();
        let seen = loss(&s, &wt).await;
        s.git(&["worktree", "lock", "--reason", "agent at work", &text(&wt)]);
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &agreed(&wt, &seen), &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        assert!(wt.join("new.txt").exists());
        assert!(loss(&s, &wt).await.locked.is_some());
        s.dispose().await;
    });
}

#[test]
fn an_agreed_removal_stops_for_ignored_files_and_an_operation_too() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("quiet");
        add_branch(&s, &wt, "quiet").await;
        let seen = loss(&s, &wt).await;
        // Build output comes and goes.
        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        assert_eq!(loss(&s, &wt).await.fingerprint, seen.fingerprint);
        std::fs::write(wt.join(".env"), "KEY=1\n").unwrap();
        // Git itself would delete it: there is nothing it protects.
        let request = WorktreeRemoveRequest {
            force: false,
            ..agreed(&wt, &seen)
        };
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &request, &ro())
                .await,
            ErrorCode::Stale,
        );
        assert!(wt.join(".env").exists());
        s.dispose().await;
    });
}

#[test]
fn ignored_folders_are_looked_into() {
    block(async {
        let (s, dir) = open().await;
        std::fs::write(
            s.repo.path().join(".gitignore"),
            "vendor/\n.claude/\nzz/\ntarget/\n",
        )
        .unwrap();
        s.git(&["commit", "-qam", "ignore"]);
        let wt = dir.join("deep");
        add_branch(&s, &wt, "deep").await;
        for folder in [".claude", "zz", "target/debug"] {
            std::fs::create_dir_all(wt.join(folder)).unwrap();
        }
        std::fs::write(wt.join(".claude/settings.local.json"), "{}\n").unwrap();
        std::fs::write(wt.join("zz/.env"), "KEY=1\n").unwrap();
        clone_into(&s, &wt.join("vendor/org/lib"));
        let mut l = loss(&s, &wt).await;
        l.settings.sort();
        l.ignored.sort();
        assert_eq!(l.settings, [".claude/settings.local.json", "zz/.env"]);
        assert_eq!(l.nested, ["vendor/org/lib"]);
        assert_eq!(l.ignored, [".claude/", "vendor/", "zz/"]);
        assert_eq!(l.build, ["target/"]);
        assert!(l.unread.is_empty());
        s.dispose().await;
    });
}

#[test]
fn settings_deeper_in_build_output_are_named_and_those_of_packages_are_not() {
    block(async {
        let (s, dir) = open().await;
        std::fs::write(
            s.repo.path().join(".gitignore"),
            "build/\nnode_modules/\ntarget/\n",
        )
        .unwrap();
        s.git(&["commit", "-qam", "ignore"]);
        let wt = dir.join("deep");
        add_branch(&s, &wt, "deep").await;
        for file in [
            "build/local/.env",
            "build/a/b/c/server.pem",
            "build/a/b/c/d/too-deep.pem",
            "build/web/node_modules/tls/test/fixtures/server.key",
            "build/lib/site-packages/certifi/cacert.pem",
            "build/_deps/json-src/.env",
            "build/fetched/lib/.git/HEAD",
            "build/fetched/lib/dev.sqlite",
            "node_modules/tls/test/server.key",
            "target/debug/app",
        ] {
            let file = wt.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x\n").unwrap();
        }
        let l = loss(&s, &wt).await;
        assert_eq!(l.settings, ["build/local/.env", "build/a/b/c/server.pem"]);
        // A repository with commits of its own can't be built again.
        assert_eq!(l.nested, ["build/fetched/lib"]);
        assert!(l.unread.is_empty() && l.ignored.is_empty());
        std::fs::remove_dir_all(wt.join("build/fetched")).unwrap();

        let said = why(undo(&s).await);
        assert!(
            said.contains("holds build/local/.env, which Git ignores"),
            "{said}"
        );
        assert!(wt.join("build/local/.env").exists());
        s.dispose().await;
    });
}

#[test]
fn an_ignored_folder_that_is_too_large_to_read_says_so() {
    block(async {
        let (s, dir) = open().await;
        std::fs::write(s.repo.path().join(".gitignore"), "photos/\nzz/\n").unwrap();
        s.git(&["commit", "-qam", "ignore"]);
        let wt = dir.join("large");
        add_branch(&s, &wt, "large").await;
        std::fs::create_dir_all(wt.join("photos")).unwrap();
        std::fs::create_dir_all(wt.join("zz")).unwrap();
        for i in 0..20_001 {
            std::fs::File::create(wt.join(format!("photos/{i}"))).unwrap();
        }
        std::fs::write(wt.join("zz/.env"), "KEY=1\n").unwrap();
        let l = loss(&s, &wt).await;
        assert_eq!(l.unread, ["photos/"]);
        // One large folder hides nothing of the others.
        assert_eq!(l.settings, ["zz/.env"]);
        s.dispose().await;
    });
}

#[test]
fn a_worktree_inside_another_keeps_it() {
    block(async {
        let (s, dir) = open().await;
        std::fs::write(s.repo.path().join(".gitignore"), ".claude/\n").unwrap();
        s.git(&["commit", "-qam", "ignore"]);
        let wt = dir.join("shop-login");
        add_branch(&s, &wt, "login").await;
        let seen = loss(&s, &wt).await;
        // An agent makes it while the question is open.
        let inner = wt.join(".claude/worktrees/agent-1");
        s.git(&["worktree", "add", "-q", "-b", "agent-1", &text(&inner)]);
        std::fs::write(inner.join("work.txt"), "1\n").unwrap();
        assert_eq!(loss(&s, &wt).await.worktrees, [".claude/worktrees/agent-1"]);
        for request in [agreed(&wt, &seen), removal(&wt)] {
            expect_err(
                s.services
                    .worktree
                    .remove(&s.session, &request, &ro())
                    .await,
                ErrorCode::PreconditionFailed,
            );
        }
        assert!(why(undo(&s).await).contains("holds the worktree .claude/worktrees/agent-1"));
        assert!(inner.join("work.txt").exists());
        s.dispose().await;
    });
}

#[test]
fn new_files_are_protected_whatever_the_settings_say() {
    block(async {
        let (s, dir) = open().await;
        s.git(&["config", "status.showUntrackedFiles", "no"]);
        let wt = dir.join("topic");
        add_branch(&s, &wt, "topic").await;
        std::fs::write(wt.join("new.txt"), "1\n").unwrap();
        assert_eq!(loss(&s, &wt).await.untracked, ["new.txt"]);
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &removal(&wt), &ro())
                .await,
            ErrorCode::UnstagedChanges,
        );
        assert!(wt.join("new.txt").exists());
        s.dispose().await;
    });
}

#[test]
fn changes_that_git_was_told_not_to_look_at_are_named() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("topic");
        add_branch(&s, &wt, "topic").await;
        git(&s, &wt, &["update-index", "--skip-worktree", "README.md"]);
        assert!(loss(&s, &wt).await.unwatched.is_empty());
        std::fs::write(wt.join("README.md"), "my own settings\n").unwrap();
        assert_eq!(loss(&s, &wt).await.unwatched, ["README.md"]);
        assert!(why(undo(&s).await).contains("has changed files"));
        assert!(wt.join("README.md").exists());
        s.dispose().await;
    });
}

#[test]
fn undo_of_an_add_keeps_whatever_is_not_build_output() {
    block(async {
        let (s, dir) = open().await;
        std::fs::write(
            s.repo.path().join(".gitignore"),
            "vendor/\n.claude/\nnotes.txt\ntarget/\n",
        )
        .unwrap();
        s.git(&["commit", "-qam", "ignore"]);
        let wt = dir.join("shop-login");
        add_branch(&s, &wt, "login").await;

        clone_into(&s, &wt.join("vendor/lib"));
        let said = why(undo(&s).await);
        assert_eq!(
            said,
            "shop-login holds the repository vendor/lib, so Undo keeps it. Choose “Remove…” in \
             its menu to see what would be lost."
        );
        assert!(wt.join("vendor/lib/own.txt").exists());
        std::fs::remove_dir_all(wt.join("vendor")).unwrap();

        std::fs::create_dir_all(wt.join(".claude")).unwrap();
        let settings = wt.join(".claude/settings.local.json");
        std::fs::write(&settings, "{}\n").unwrap();
        assert!(why(undo(&s).await).contains(".claude/settings.local.json, which Git ignores"));
        std::fs::remove_dir_all(wt.join(".claude")).unwrap();

        std::fs::write(wt.join("notes.txt"), "ideas\n").unwrap();
        assert!(why(undo(&s).await).contains("notes.txt, which Git ignores"));
        std::fs::remove_file(wt.join("notes.txt")).unwrap();

        std::fs::write(wt.join("new.txt"), "1\n").unwrap();
        assert!(why(undo(&s).await).contains("has changed files"));
        std::fs::remove_file(wt.join("new.txt")).unwrap();

        commit(&s, &wt, "one.txt");
        assert!(why(undo(&s).await).contains("has new commits"));
        git(&s, &wt, &["reset", "-q", "--hard", "HEAD~1"]);

        git(&s, &wt, &["worktree", "lock", &text(&wt)]);
        assert!(why(undo(&s).await).contains("is locked"));
        git(&s, &wt, &["worktree", "unlock", &text(&wt)]);

        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        undo(&s).await.unwrap();
        assert!(!wt.exists() && !has_branch(&s, "login"));
        s.dispose().await;
    });
}

#[test]
fn undo_of_an_add_keeps_a_rebase_that_stopped() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("rebase");
        add(
            &s,
            WorktreeAddRequest {
                path: text(&wt),
                branch: Some("feature".to_owned()),
                ..WorktreeAddRequest::default()
            },
        )
        .await;
        commit(&s, &wt, "one.txt");
        stop_a_rebase(&s, &wt);
        assert!(why(undo(&s).await).contains("has a rebase in progress"));
        assert!(wt.join("one.txt").exists());
        s.dispose().await;
    });
}

#[test]
fn redo_of_a_removal_keeps_what_was_put_there_since() {
    block(async {
        let (s, dir) = open().await;
        std::fs::write(s.repo.path().join(".gitignore"), "vendor/\n").unwrap();
        s.git(&["commit", "-qam", "ignore"]);
        let wt = dir.join("topic");
        add_branch(&s, &wt, "topic").await;
        expect_ok(
            s.services
                .worktree
                .remove(&s.session, &removal(&wt), &ro())
                .await,
        );
        undo(&s).await.unwrap();
        clone_into(&s, &wt.join("vendor/lib"));
        assert!(why(redo(&s).await).contains("so Redo keeps it"));
        assert!(wt.join("vendor/lib/own.txt").exists());
        std::fs::remove_dir_all(wt.join("vendor")).unwrap();
        redo(&s).await.unwrap();
        assert!(!wt.exists());
        s.dispose().await;
    });
}

#[test]
fn an_add_that_fails_leaves_no_branch_and_can_be_tried_again() {
    use std::os::unix::fs::PermissionsExt as _;
    block(async {
        let (s, dir) = open().await;
        let closed = dir.join("closed");
        std::fs::create_dir_all(&closed).unwrap();
        let mode = |m| std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(m));
        mode(0o500).unwrap();
        let request = WorktreeAddRequest {
            path: text(&closed.join("wt")),
            new_branch: Some("topic".to_owned()),
            commitish: Some("feature".to_owned()),
            ..WorktreeAddRequest::default()
        };
        let e = s
            .services
            .worktree
            .add(&s.session, &request, &ro())
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Io);
        assert!(e.message().fallback.contains("no permission to write"));
        assert!(!has_branch(&s, "topic"));
        // A folder below a file.
        let below = WorktreeAddRequest {
            path: text(&s.repo.path().join("README.md/x")),
            ..request.clone()
        };
        let e = s
            .services
            .worktree
            .add(&s.session, &below, &ro())
            .await
            .unwrap_err();
        assert!(e.message().fallback.contains("is a file, not a folder"));
        assert!(!has_branch(&s, "topic"));
        mode(0o700).unwrap();
        add(&s, request.clone()).await;
        assert!(has_branch(&s, "topic"));
        // A branch that was there before stays.
        let taken = WorktreeAddRequest {
            path: text(&dir.join("other")),
            ..request
        };
        s.services
            .worktree
            .add(&s.session, &taken, &ro())
            .await
            .unwrap_err();
        assert!(has_branch(&s, "topic"));
        s.dispose().await;
    });
}

#[test]
fn a_failing_hook_leaves_a_worktree_that_counts_as_made() {
    block(async {
        let (s, dir) = open().await;
        hook(&s, "post-checkout", "echo 'npm: not found' >&2\nexit 1");
        let wt = dir.join("topic");
        let made = expect_ok(
            s.services
                .worktree
                .add(
                    &s.session,
                    &WorktreeAddRequest {
                        path: text(&wt),
                        new_branch: Some("topic".to_owned()),
                        ..WorktreeAddRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        assert_eq!(made.value.problem.as_deref(), Some("npm: not found"));
        assert_eq!(made.value.branch.as_deref(), Some("refs/heads/topic"));
        assert!(wt.join("README.md").exists());
        // It is in the history of changes like any other.
        undo(&s).await.unwrap();
        assert!(!wt.exists() && !has_branch(&s, "topic"));
        s.dispose().await;
    });
}

#[test]
fn worktrees_come_and_go_while_the_main_folder_merges() {
    block(async {
        let (s, dir) = open().await;
        s.git(&["checkout", "-q", "feature"]);
        commit(&s, s.repo.path(), "both.txt");
        s.git(&["checkout", "-q", "main"]);
        std::fs::write(s.repo.path().join("both.txt"), "other\n").unwrap();
        s.git(&["add", "both.txt"]);
        s.git(&["commit", "-qm", "other"]);
        for start in [&["merge", "feature"], &["rebase", "feature"]] {
            let stopped = s
                .repo
                .git_with(start, &GitCallOptions::expect_fail())
                .unwrap();
            assert_ne!(stopped.code, 0);
            let wt = dir.join("urgent");
            add_branch(&s, &wt, "urgent").await;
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
            s.git(&[start[0], "--abort"]);
        }
        s.dispose().await;
    });
}

#[test]
fn an_undo_that_could_not_put_a_worktree_back_can_be_tried_again() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("topic");
        add_branch(&s, &wt, "topic").await;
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
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join("in the way.txt"), "1\n").unwrap();
        undo(&s).await.unwrap_err();
        assert!(!has_branch(&s, "topic"));
        std::fs::remove_dir_all(&wt).unwrap();
        undo(&s).await.unwrap();
        assert!(has_branch(&s, "topic") && wt.join("README.md").exists());
        s.dispose().await;
    });
}

#[test]
fn a_folder_replaced_by_a_link_is_never_taken_for_the_other_worktree() {
    block(async {
        let (s, dir) = open().await;
        let (a, b) = (dir.join("a"), dir.join("b"));
        add_branch(&s, &a, "login").await;
        add_branch(&s, &b, "other").await;
        std::fs::write(b.join("work.txt"), "1\n").unwrap();
        std::fs::remove_dir_all(&a).unwrap();
        std::os::unix::fs::symlink(&b, &a).unwrap();
        let o = CallOptions::default();
        let listed = s.services.worktree.list(&s.session, &o).await.unwrap();
        let row = |p: &Path| {
            let path = text(p);
            let mut found = listed.iter().filter(|w| w.path.as_str() == path);
            let branch = found.next().unwrap().branch.clone().unwrap();
            assert!(found.next().is_none());
            branch.as_str().to_owned()
        };
        assert_eq!(
            (row(&a), row(&b)),
            ("refs/heads/login".into(), "refs/heads/other".into())
        );
        let read = s.services.worktree.loss(&s.session, &text(&a), &o).await;
        assert_eq!(read.unwrap_err().code(), ErrorCode::PreconditionFailed);
        let forced = WorktreeRemoveRequest {
            force: true,
            ..removal(&a)
        };
        s.services
            .worktree
            .remove(&s.session, &forced, &ro())
            .await
            .unwrap_err();
        assert!(b.join("work.txt").exists());
        s.dispose().await;
    });
}

#[test]
fn a_folder_inside_the_repository_is_refused_unless_it_is_ignored() {
    block(async {
        let (s, _) = open().await;
        let request = |folder: &str| WorktreeAddRequest {
            path: text(&s.repo.path().join(folder)),
            detach: true,
            outside: true,
            ..WorktreeAddRequest::default()
        };
        let e = s
            .services
            .worktree
            .add(&s.session, &request("inner"), &ro())
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::PreconditionFailed);
        assert!(e.message().fallback.starts_with("This is inside "));
        assert!(!s.repo.path().join("inner").exists());
        // `clones/` is ignored, and only as a folder.
        add(&s, request("clones")).await;
        let deeper = request("clones/deeper");
        s.services
            .worktree
            .add(&s.session, &deeper, &ro())
            .await
            .unwrap_err();
        s.dispose().await;
    });
}

#[test]
fn a_rebase_or_bisect_still_holds_its_branch() {
    block(async {
        let (s, dir) = open().await;
        let o = CallOptions::default();
        let wt = dir.join("busy");
        add_branch(&s, &wt, "topic").await;
        commit(&s, &wt, "one.txt");
        commit(&s, &wt, "two.txt");
        let held = async || {
            let listed = s.services.worktree.list(&s.session, &o).await.unwrap();
            let row = listed
                .iter()
                .find(|w| w.path.as_str() == text(&wt))
                .unwrap()
                .clone();
            let facts = s.services.worktree.facts(&s.session, &row, &o).await;
            (
                row.branch.is_some(),
                facts.held_branch.map(|b| b.as_str().to_owned()),
            )
        };
        assert_eq!(held().await, (true, None));
        stop_a_rebase(&s, &wt);
        let topic = Some("refs/heads/topic".to_owned());
        assert_eq!(held().await, (false, topic.clone()));
        git(&s, &wt, &["rebase", "--abort"]);
        git(&s, &wt, &["bisect", "start", "HEAD", "HEAD~2"]);
        assert_eq!(held().await, (false, topic));
        git(&s, &wt, &["bisect", "reset"]);
        git(&s, &wt, &["checkout", "-q", "--detach"]);
        assert_eq!(held().await, (false, None));
        s.dispose().await;
    });
}

#[test]
fn commits_that_a_missing_worktree_alone_holds_are_counted() {
    block(async {
        let (s, dir) = open().await;
        let o = CallOptions::default();
        for name in ["gone", "unlinked"] {
            let wt = dir.join(name);
            add_detached(&s, &wt).await;
            commit(&s, &wt, &format!("{name}.txt"));
        }
        let counts = async || {
            let mut out = Vec::new();
            for w in s.services.worktree.list(&s.session, &o).await.unwrap() {
                let facts = s.services.worktree.facts(&s.session, &w, &o).await;
                out.push(facts.loose_commits);
            }
            out
        };
        // Removing one that is there reads all of its loss.
        assert_eq!(counts().await, [None, None, None]);
        std::fs::remove_dir_all(dir.join("gone")).unwrap();
        std::fs::remove_file(dir.join("unlinked/.git")).unwrap();
        assert_eq!(counts().await, [None, Some(1), Some(1)]);
        s.dispose().await;
    });
}

/// The folders that git still has a worktree at, by name.
fn known(s: &Stack) -> Vec<String> {
    let mut out: Vec<String> = s
        .git(&["worktree", "list", "--porcelain"])
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .map(|p| p.rsplit('/').next().unwrap().to_owned())
        .skip(1)
        .collect();
    out.sort();
    out
}

#[test]
fn cleaning_up_forgets_only_the_named_worktrees() {
    block(async {
        let (s, dir) = open().await;
        let paths = ["agreed", "pulled out", "cut", "back"].map(|name| dir.join(name));
        for path in &paths {
            add_detached(&s, path).await;
        }
        let [agreed, pulled_out, cut, back] = &paths;
        let prune = |named: &[&PathBuf]| {
            let named: Vec<String> = named.iter().map(|p| text(p)).collect();
            let s = &s;
            async move { s.services.worktree.prune(&s.session, &named, &ro()).await }
        };
        std::fs::remove_dir_all(agreed).unwrap();
        // Went missing after the question.
        let away = dir.join("away");
        std::fs::rename(pulled_out, &away).unwrap();
        expect_ok(prune(&[agreed]).await);
        assert_eq!(known(&s), ["back", "cut", "pulled out"]);

        // Git can only forget a folder without its `.git` file together with all the others.
        std::fs::remove_file(cut.join(".git")).unwrap();
        expect_err(prune(&[cut]).await, ErrorCode::Stale);
        assert_eq!(known(&s), ["back", "cut", "pulled out"]);
        expect_err(prune(&[pulled_out, back]).await, ErrorCode::Stale);
        assert_eq!(known(&s), ["back", "cut", "pulled out"]);

        std::fs::rename(&away, pulled_out).unwrap();
        expect_ok(prune(&[cut]).await);
        assert_eq!(known(&s), ["back", "pulled out"]);
        for kept in [pulled_out, cut, back] {
            assert!(kept.join("README.md").exists());
        }
        s.dispose().await;
    });
}

// ---- changes set aside, repositories committed as submodules, folders that aren't ours -------

/// Leaves a rebase in the worktree at `path` in progress that set the uncommitted changes aside.
fn stop_a_rebase_with_changes(s: &Stack, path: &Path) {
    let at = text(path);
    let stopped = s
        .repo
        .git_with(
            &["-C", &at, "rebase", "--autostash", "-x", "false", "HEAD~1"],
            &GitCallOptions::expect_fail(),
        )
        .unwrap();
    assert_ne!(stopped.code, 0);
}

#[test]
fn changes_that_a_rebase_or_a_merge_set_aside_are_named() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("rebase");
        add_branch(&s, &wt, "topic").await;
        commit(&s, &wt, "one.txt");
        std::fs::write(wt.join("README.md"), "MY WORK\n").unwrap();
        let before = loss(&s, &wt).await;
        stop_a_rebase_with_changes(&s, &wt);
        assert!(git(&s, &wt, &["stash", "list"]).is_empty());
        let l = loss(&s, &wt).await;
        // No status names the file any more.
        assert!(l.staged.is_empty() && l.unstaged.is_empty());
        assert_eq!(l.set_aside.len(), 1);
        assert_eq!(l.set_aside[0].files, ["README.md"]);
        assert_ne!(l.fingerprint, before.fingerprint);
        git(&s, &wt, &["rebase", "--abort"]);
        assert!(loss(&s, &wt).await.set_aside.is_empty());
        std::fs::write(wt.join("README.md"), "hello\n").unwrap();

        git(&s, &wt, &["switch", "-qc", "other", "HEAD~1"]);
        std::fs::write(wt.join("one.txt"), "other\n").unwrap();
        git(&s, &wt, &["add", "."]);
        git(&s, &wt, &["commit", "-qm", "other"]);
        std::fs::write(wt.join("README.md"), "MORE WORK\n").unwrap();
        let merged = s
            .repo
            .git_with(
                &["-C", &text(&wt), "merge", "--autostash", "topic"],
                &GitCallOptions::expect_fail(),
            )
            .unwrap();
        assert_ne!(merged.code, 0);
        let l = loss(&s, &wt).await;
        assert_eq!(l.conflicted, ["one.txt"]);
        assert_eq!(l.set_aside[0].files, ["README.md"]);
        s.dispose().await;
    });
}

#[test]
fn changes_that_a_missing_worktree_set_aside_are_named() {
    block(async {
        let (s, dir) = open().await;
        // One path that git keeps relative to its own files, too.
        for (name, relative) in [("gone", "false"), ("gone ñ", "true")] {
            s.git(&["config", "worktree.useRelativePaths", relative]);
            let wt = dir.join(name);
            add_detached(&s, &wt).await;
            commit(&s, &wt, "one.txt");
            std::fs::write(wt.join("README.md"), "MY WORK\n").unwrap();
            stop_a_rebase_with_changes(&s, &wt);
            std::fs::remove_dir_all(&wt).unwrap();
            let l = loss(&s, &wt).await;
            assert!(l.missing);
            assert_eq!(l.set_aside.len(), 1, "{name}");
            assert_eq!(l.set_aside[0].files, ["README.md"]);
            let o = CallOptions::default();
            let listed = s.services.worktree.list(&s.session, &o).await.unwrap();
            let row = listed
                .iter()
                .find(|w| w.path.as_str() == text(&wt))
                .unwrap();
            let facts = s.services.worktree.facts(&s.session, row, &o).await;
            assert_eq!(facts.set_aside, Some(l.set_aside));
        }
        s.dispose().await;
    });
}

/// Commits the repository at `inner` in the worktree at `wt` as `git add` does it: as a submodule
/// whose history is in the folder itself.
fn commit_repository(s: &Stack, wt: &Path, inner: &str) {
    clone_into(s, &wt.join(inner));
    git(s, wt, &["add", inner]);
    git(s, wt, &["commit", "-qm", "inner"]);
}

#[test]
fn a_repository_that_is_committed_as_a_submodule_is_named() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("holder");
        add_branch(&s, &wt, "holder").await;
        commit_repository(&s, &wt, "inner");
        let l = loss(&s, &wt).await;
        // Nothing is changed, and git refuses without force all the same.
        assert!(l.unstaged.is_empty() && l.has_submodules && !l.submodule_data);
        assert_eq!(l.nested, ["inner"]);
        // The same with a `.gitmodules` file.
        std::fs::write(
            wt.join(".gitmodules"),
            "[submodule \"inner\"]\n\tpath = inner\n\turl = ../inner\n",
        )
        .unwrap();
        git(&s, &wt, &["add", ".gitmodules"]);
        git(&s, &wt, &["commit", "-qm", "modules"]);
        let l = loss(&s, &wt).await;
        assert_eq!(l.nested, ["inner"]);
        expect_ok(
            s.services
                .worktree
                .remove(&s.session, &agreed(&wt, &l), &ro())
                .await,
        );
        assert!(!wt.exists());
        s.dispose().await;
    });
}

#[test]
fn what_is_in_a_submodule_is_named_whatever_git_was_told_about_it() {
    block(async {
        let (s, dir) = open().await;
        let lib = dir.join("lib-origin");
        clone_into(&s, &lib);
        std::fs::write(lib.join(".gitignore"), ".env\n").unwrap();
        git(&s, &lib, &["add", "."]);
        git(&s, &lib, &["commit", "-qm", "ignore"]);
        let wt = dir.join("shop");
        add_branch(&s, &wt, "shop").await;
        git(
            &s,
            &wt,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "--quiet",
                "add",
                &text(&lib),
                "libs/lib",
            ],
        );
        git(
            &s,
            &wt,
            &[
                "config",
                "-f",
                ".gitmodules",
                "submodule.libs/lib.ignore",
                "all",
            ],
        );
        git(&s, &wt, &["add", "."]);
        git(&s, &wt, &["commit", "-qm", "lib"]);
        let clean = loss(&s, &wt).await;
        assert!(clean.has_submodules && clean.submodule_data);
        assert!(clean.unstaged.is_empty() && clean.settings.is_empty() && clean.nested.is_empty());

        std::fs::write(wt.join("libs/lib/own.txt"), "MY WORK\n").unwrap();
        std::fs::write(wt.join("libs/lib/new.txt"), "MY WORK\n").unwrap();
        std::fs::write(wt.join("libs/lib/.env"), "KEY=1\n").unwrap();
        let named = |l: &WorktreeLoss| {
            assert_eq!(l.unstaged, ["libs/lib/own.txt"]);
            assert_eq!(l.untracked, ["libs/lib/new.txt"]);
            assert_eq!(l.settings, ["libs/lib/.env"]);
        };
        let seen = loss(&s, &wt).await;
        named(&seen);
        // Without that setting git reports the folder itself too: it is not named twice.
        git(&s, &wt, &["config", "submodule.libs/lib.ignore", "none"]);
        named(&loss(&s, &wt).await);
        // Going on writing in the submodule asks again.
        std::fs::write(wt.join("libs/lib/own.txt"), "MORE OF MY WORK\n").unwrap();
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &agreed(&wt, &seen), &ro())
                .await,
            ErrorCode::Stale,
        );
        assert!(wt.join("libs/lib/own.txt").exists());
        s.dispose().await;
    });
}

#[test]
fn build_folders_below_other_ignored_ones_are_searched() {
    block(async {
        let (s, dir) = open().await;
        std::fs::write(s.repo.path().join(".gitignore"), "tools/\nout/\n").unwrap();
        s.git(&["commit", "-qam", "ignore"]);
        let wt = dir.join("deep");
        add_branch(&s, &wt, "deep").await;
        for file in ["tools/build/.env", "tools/node_modules/tls/server.key"] {
            let file = wt.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x\n").unwrap();
        }
        clone_into(&s, &wt.join("tools/dist/clone"));
        clone_into(&s, &wt.join("out/a/clone"));
        let mut l = loss(&s, &wt).await;
        l.nested.sort();
        assert_eq!(l.settings, ["tools/build/.env"]);
        assert_eq!(l.nested, ["out/a/clone", "tools/dist/clone"]);
        assert_eq!(l.ignored, ["tools/"]);
        assert_eq!(l.build, ["out/"]);
        s.dispose().await;
    });
}

#[test]
fn another_repository_in_the_place_of_a_worktree_is_not_taken_for_it() {
    block(async {
        let (s, dir) = open().await;
        let o = CallOptions::default();
        let wt = dir.join("wt");
        add_branch(&s, &wt, "login").await;
        let foreign = async || {
            let listed = s.services.worktree.list(&s.session, &o).await.unwrap();
            let row = listed.iter().find(|w| w.path.as_str() == text(&wt));
            let facts = s.services.worktree.facts(&s.session, row.unwrap(), &o);
            facts.await.foreign
        };
        assert!(!foreign().await);
        std::fs::remove_dir_all(&wt).unwrap();
        clone_into(&s, &wt);
        assert!(foreign().await);
        let read = s.services.worktree.loss(&s.session, &text(&wt), &o).await;
        let e = read.unwrap_err();
        assert_eq!(e.code(), ErrorCode::PreconditionFailed);
        assert!(e.message().fallback.contains("another repository"));
        // The same for a worktree of that other repository.
        std::fs::remove_dir_all(&wt).unwrap();
        let other = dir.join("other");
        clone_into(&s, &other);
        git(
            &s,
            &other,
            &["worktree", "add", "-q", "-b", "x", &text(&wt)],
        );
        assert!(foreign().await);
        s.dispose().await;
    });
}

#[test]
fn a_folder_that_cannot_be_read_is_not_forgotten() {
    use std::os::unix::fs::PermissionsExt as _;
    block(async {
        let (s, dir) = open().await;
        let (closed, cut) = (dir.join("closed"), dir.join("cut"));
        add_branch(&s, &closed, "closed").await;
        add_branch(&s, &cut, "cut").await;
        std::fs::write(closed.join("README.md"), "staged\n").unwrap();
        git(&s, &closed, &["add", "."]);
        std::fs::remove_file(cut.join(".git")).unwrap();
        let allow = |mode| {
            std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o000);
        // Git itself takes the closed one for missing: alone, and together with a missing one.
        let mut refused = Vec::new();
        for named in [&closed, &cut] {
            let named = [text(named)];
            refused.push(s.services.worktree.prune(&s.session, &named, &ro()).await);
        }
        allow(0o755);
        for r in refused {
            let e = expect_err(r, ErrorCode::PreconditionFailed);
            assert!(e.message().fallback.contains("closed can't be read"));
        }
        assert_eq!(git(&s, &closed, &["status", "--short"]), "M  README.md");
        s.dispose().await;
    });
}

#[test]
fn a_missing_worktree_is_forgotten_in_the_way_that_deletes_nothing() {
    block(async {
        let (s, dir) = open().await;
        let wt = dir.join("on a disk");
        add_branch(&s, &wt, "disk").await;
        std::fs::remove_dir_all(&wt).unwrap();
        let seen = loss(&s, &wt).await;
        assert!(seen.missing);
        // Git writes down what it is called with.
        let calls = dir.join("calls");
        s.git(&["config", "--global", "trace2.eventTarget", &text(&calls)]);
        expect_ok(
            s.services
                .worktree
                .remove(&s.session, &agreed(&wt, &seen), &ro())
                .await,
        );
        assert!(known(&s).is_empty());
        let calls = std::fs::read_to_string(&calls).unwrap();
        let removals: Vec<&str> = calls
            .lines()
            .filter(|l| l.contains("\"event\":\"start\"") && l.contains("\"remove\""))
            .collect();
        assert!(
            !removals.is_empty() && removals.iter().all(|l| l.contains("never-delete")),
            "{removals:?}"
        );
        s.dispose().await;
    });
}

#[test]
fn git_settings_of_one_worktree_are_named() {
    block(async {
        let (s, dir) = open().await;
        s.git(&["config", "extensions.worktreeConfig", "true"]);
        s.git(&["config", "--worktree", "user.email", "main@example.com"]);
        let wt = dir.join("work");
        add_branch(&s, &wt, "work").await;
        // Git copied the ones of the main folder.
        assert!(!loss(&s, &wt).await.own_config);
        git(
            &s,
            &wt,
            &["config", "--worktree", "user.email", "work@example.com"],
        );
        assert!(loss(&s, &wt).await.own_config);
        assert!(why(undo(&s).await).contains("has Git settings of its own"));
        std::fs::remove_dir_all(&wt).unwrap();
        assert!(loss(&s, &wt).await.own_config);
        s.dispose().await;
    });
}
