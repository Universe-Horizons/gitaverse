//! Port of `local/admin.int.test.ts`: worktrees, submodules, ignore files, hooks and init on real
//! repositories, with undo/redo where the command is undoable.
//!
//! TS makes temporary directories with `mkdtemp(tmpdir())`; here they are directories under the
//! test's isolated environment root (removed with it).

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
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_app_local::{
    CommitRequest, INIT_TEMPLATES, IgnoreAddResult, IgnoreFile, InitOptions, InitService,
    InitServiceDeps, LicenceChoice, LocalPathList, ReadmeChoice, SubmoduleAddRequest,
    SubmoduleUpdateRequest, WorktreeAddRequest, WorktreeRemoveRequest,
};
use gitaverse_application_testing::commands::real_git_engine;
use gitaverse_application_testing::local::{
    RoundTripHooks, expect_err, expect_ok, open_local_stack, round_trip,
};
use gitaverse_git_fixtures::real_os::{RealClock, RealFileSystem};
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, GitCallOptions, IsolatedGitEnv, RepoFixture, RepoFixtureBuilder,
    SubmoduleOptions,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use support::block;
use support::real::{Stack, open_with, ro};

async fn open(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Stack {
    open_with(|b| {
        build(
            b.commit(
                "a",
                CommitOptions::with_files([("README.md", "hello\n"), ("src/a.ts", "a\n")]),
            )
            .branch("feature", BranchOptions::default()),
        )
    })
    .await
}

static TEMP: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory under the environment root (outside the repository).
fn temp_dir(s: &Stack) -> PathBuf {
    let dir = s.env.root().join(format!(
        "gitaverse-local-{}",
        TEMP.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(s: &Stack, args: &[&str]) -> String {
    s.git(args).trim().to_owned()
}

fn worktree_paths(s: &Stack) -> usize {
    text(s, &["worktree", "list", "--porcelain"])
        .split('\n')
        .filter(|l| l.starts_with("worktree "))
        .count()
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn removal(path: &str) -> WorktreeRemoveRequest {
    WorktreeRemoveRequest {
        path: path.to_owned(),
        ..WorktreeRemoveRequest::default()
    }
}

fn forced(path: &str) -> WorktreeRemoveRequest {
    WorktreeRemoveRequest {
        force: true,
        ..removal(path)
    }
}

fn exit_code(s: &Stack, args: &[&str]) -> i32 {
    s.repo
        .git_with(args, &GitCallOptions::expect_fail())
        .unwrap()
        .code
}

// worktrees

#[test]
fn adds_a_worktree_with_a_new_branch_undo_removes_both_redo_adds_them_again() {
    block(async {
        let s = open(|b| b).await;
        let path = temp_dir(&s).join("wt one");
        let rt = round_trip(
            &s,
            s.services.worktree.add(
                &s.session,
                &WorktreeAddRequest {
                    path: path_str(&path),
                    new_branch: Some("wt-branch".to_owned()),
                    ..WorktreeAddRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert_eq!(worktree_paths(&s), 2))),
                after_undo: Some(Box::new(|| {
                    assert_eq!(worktree_paths(&s), 1);
                    assert!(!path.exists());
                })),
                changes: true,
            },
        )
        .await;
        assert_eq!(
            rt.value.created_branch.as_deref(),
            Some("refs/heads/wt-branch")
        );
        let listed = expect_ok(
            s.services
                .worktree
                .list(&s.session, &CallOptions::default())
                .await,
        );
        assert_eq!(
            listed.iter().map(|w| w.is_main).collect::<Vec<_>>(),
            [true, false]
        );
        s.dispose().await;
    });
}

#[test]
fn shares_the_pipeline_with_a_session_on_the_linked_worktree() {
    block(async {
        let s = open(|b| b).await;
        let path = temp_dir(&s).join("wt");
        expect_ok(
            s.services
                .worktree
                .add(
                    &s.session,
                    &WorktreeAddRequest {
                        path: path_str(&path),
                        branch: Some("feature".to_owned()),
                        ..WorktreeAddRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        let wt = s.open_at(&path).await;
        std::fs::write(path.join("wt.txt"), "from the worktree\n").unwrap();
        expect_ok(
            s.services
                .staging
                .stage(&wt, &LocalPathList::Paths(vec!["wt.txt".to_owned()]), &ro())
                .await,
        );
        let committed = expect_ok(
            s.services
                .commit
                .commit(
                    &wt,
                    &CommitRequest {
                        message: "in worktree".to_owned(),
                        ..CommitRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        assert_eq!(
            text(&s, &["rev-parse", "feature"]),
            committed.value.as_str()
        );
        // Each worktree has its own journal: undo in the main worktree undoes the add, not the
        // commit.
        let types: Vec<String> = s
            .journal
            .entries(&wt)
            .into_iter()
            .map(|e| e.entry_type)
            .collect();
        assert_eq!(types, ["stage", "commit"]);
        expect_ok(
            s.journal
                .undo(&wt, &*s.executor, &CallOptions::default())
                .await,
        );
        assert_eq!(text(&s, &["rev-parse", "feature"]), s.repo.oid("a"));
        expect_err(
            s.services
                .worktree
                .remove(&wt, &removal(&path_str(&path)), &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        s.dispose().await;
    });
}

#[test]
fn locks_and_unlocks_undo_restores_the_lock_and_its_reason() {
    block(async {
        let s = open(|b| b).await;
        let path = path_str(&temp_dir(&s).join("locked"));
        expect_ok(
            s.services
                .worktree
                .add(
                    &s.session,
                    &WorktreeAddRequest {
                        path: path.clone(),
                        detach: true,
                        ..WorktreeAddRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        round_trip(
            &s,
            s.services
                .worktree
                .lock(&s.session, &path, Some("on a USB disk"), &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| {
                    assert!(
                        text(&s, &["worktree", "list", "--porcelain"])
                            .contains("locked on a USB disk")
                    );
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        expect_err(
            s.services
                .worktree
                .lock(&s.session, &path, None, &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        round_trip(
            &s,
            s.services.worktree.unlock(&s.session, &path, &ro()),
            RoundTripHooks {
                changes: false,
                after_undo: Some(Box::new(|| {
                    assert!(
                        text(&s, &["worktree", "list", "--porcelain"])
                            .contains("locked on a USB disk")
                    );
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        expect_err(
            s.services.worktree.unlock(&s.session, &path, &ro()).await,
            ErrorCode::PreconditionFailed,
        );
        s.dispose().await;
    });
}

#[test]
fn removes_a_worktree_and_its_branch_undo_re_adds_a_fresh_checkout() {
    block(async {
        let s = open(|b| b).await;
        let dir = temp_dir(&s).join("gone");
        let path = path_str(&dir);
        expect_ok(
            s.services
                .worktree
                .add(
                    &s.session,
                    &WorktreeAddRequest {
                        path: path.clone(),
                        new_branch: Some("temp".to_owned()),
                        ..WorktreeAddRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        std::fs::write(dir.join("dirty.txt"), "x\n").unwrap();
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &removal(&path), &ro())
                .await,
            ErrorCode::UnstagedChanges,
        );
        round_trip(
            &s,
            s.services.worktree.remove(
                &s.session,
                &WorktreeRemoveRequest {
                    force: true,
                    delete_branch: true,
                    ..removal(&path)
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert!(!dir.exists()))),
                after_undo: Some(Box::new(|| {
                    assert!(dir.join("README.md").exists());
                    assert!(!dir.join("dirty.txt").exists());
                })),
                changes: true,
            },
        )
        .await;
        let main = path_str(s.repo.path());
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &forced(&main), &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        expect_err(
            s.services
                .worktree
                .remove(&s.session, &forced("/no/such/worktree"), &ro())
                .await,
            ErrorCode::NotFound,
        );
        s.dispose().await;
    });
}

#[test]
fn prunes_missing_worktrees_not_undoable() {
    block(async {
        let s = open(|b| b).await;
        let dir = temp_dir(&s).join("pruned");
        expect_ok(
            s.services
                .worktree
                .add(
                    &s.session,
                    &WorktreeAddRequest {
                        path: path_str(&dir),
                        detach: true,
                        ..WorktreeAddRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        gitaverse_git_fixtures::remove_with_retry(&dir).unwrap();
        let r = expect_ok(
            s.services
                .worktree
                .prune(&s.session, &[path_str(&dir)], &ro())
                .await,
        );
        assert_eq!(r.journal_entry_id, None);
        assert_eq!(worktree_paths(&s), 1);
        s.dispose().await;
    });
}

// submodules

#[test]
fn adds_updates_and_removes_a_submodule_undo_restores_gitmodules_and_the_index() {
    block(async {
        let s = open(|b| b).await;
        let lib = RepoFixture::in_env(&s.env)
            .commit("lib", CommitOptions::with_files([("lib.txt", "lib\n")]))
            .build()
            .unwrap();
        round_trip(
            &s,
            s.services.submodule.add(
                &s.session,
                &SubmoduleAddRequest {
                    url: path_str(lib.path()),
                    path: "vendor/lib".to_owned(),
                    ..SubmoduleAddRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(s.read("vendor/lib/lib.txt"), "lib\n");
                    assert!(s.read(".gitmodules").contains("vendor/lib"));
                })),
                after_undo: Some(Box::new(|| assert!(!s.exists(".gitmodules")))),
                changes: true,
            },
        )
        .await;
        let listed = expect_ok(
            s.services
                .submodule
                .list(&s.session, &CallOptions::default())
                .await,
        );
        assert_eq!(
            listed
                .iter()
                .map(|x| x.path.as_str().to_owned())
                .collect::<Vec<_>>(),
            ["vendor/lib"]
        );
        expect_ok(
            s.services
                .commit
                .commit(
                    &s.session,
                    &CommitRequest {
                        message: "add lib".to_owned(),
                        ..CommitRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        let update = expect_ok(
            s.services
                .submodule
                .update(
                    &s.session,
                    &SubmoduleUpdateRequest {
                        paths: Some(vec!["vendor/lib".to_owned()]),
                        ..SubmoduleUpdateRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        assert_eq!(update.journal_entry_id, None);
        round_trip(
            &s,
            s.services.submodule.remove(&s.session, "vendor/lib", &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert!(!s.exists("vendor/lib/lib.txt")))),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("vendor/lib/lib.txt"), "lib\n");
                })),
                changes: true,
            },
        )
        .await;
        expect_err(
            s.services
                .submodule
                .remove(&s.session, "not/a/submodule", &ro())
                .await,
            ErrorCode::NotFound,
        );
        drop(lib);
        s.dispose().await;
    });
}

#[test]
fn initialises_submodules_undo_unregisters_them() {
    block(async {
        let env = IsolatedGitEnv::new();
        let lib = RepoFixture::in_env(&env)
            .commit("lib", CommitOptions::with_files([("lib.txt", "lib\n")]));
        let stack = open_local_stack(
            RepoFixture::in_env(&env)
                .commit(
                    "a",
                    CommitOptions::with_files([("README.md", "hello\n"), ("src/a.ts", "a\n")]),
                )
                .branch("feature", BranchOptions::default())
                .submodule("lib", SubmoduleOptions::from_builder(lib)),
        )
        .await;
        let s = Stack { stack, env };
        s.git(&["submodule", "deinit", "-q", "-f", "lib"]);
        exit_code(&s, &["config", "--remove-section", "submodule.lib"]);
        let url = || exit_code(&s, &["config", "--get", "submodule.lib.url"]);
        round_trip(
            &s,
            s.services.submodule.init(&s.session, None, &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| assert_eq!(url(), 0))),
                after_undo: Some(Box::new(|| assert_ne!(url(), 0))),
            },
        )
        .await;
        s.dispose().await;
    });
}

// ignore

#[test]
fn adds_patterns_to_the_root_nested_and_exclude_files_preserving_lines_undo_restores() {
    block(async {
        let s = open(|b| {
            b.commit(
                "ig",
                CommitOptions::with_files([
                    (".gitignore", "# keep me\r\nnode_modules/\r\n"),
                    ("src/gen/x.js", "x\n"),
                ]),
            )
        })
        .await;
        s.write("build.log", "log\n");
        round_trip(
            &s,
            s.services
                .ignore
                .ignore(&s.session, "*.log", IgnoreFile::Root, &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(
                        s.read(".gitignore"),
                        "# keep me\r\nnode_modules/\r\n*.log\r\n"
                    );
                })),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read(".gitignore"), "# keep me\r\nnode_modules/\r\n");
                })),
                changes: false,
            },
        )
        .await;
        let nested = round_trip(
            &s,
            s.services
                .ignore
                .ignore(&s.session, "src/gen/*.map", IgnoreFile::Nested, &ro()),
            RoundTripHooks {
                changes: false,
                after_undo: Some(Box::new(|| assert!(!s.exists("src/gen/.gitignore")))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        let IgnoreAddResult {
            file,
            line,
            previous,
            ..
        } = nested.value;
        assert_eq!(
            (file.as_str(), line.as_deref(), previous),
            ("src/gen/.gitignore", Some("/*.map"), None)
        );
        let git_dir = s.repo.git_dir().to_path_buf();
        round_trip(
            &s,
            s.services
                .ignore
                .ignore(&s.session, "secret.txt", IgnoreFile::Exclude, &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| {
                    let exclude =
                        std::fs::read_to_string(git_dir.join("info").join("exclude")).unwrap();
                    assert!(exclude.ends_with("secret.txt\n"));
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        let again = expect_ok(
            s.services
                .ignore
                .ignore(&s.session, "node_modules/", IgnoreFile::Root, &ro())
                .await,
        );
        assert_eq!(again.value.line, None);
        expect_err(
            s.services
                .ignore
                .ignore(&s.session, "**/x/y", IgnoreFile::Nested, &ro())
                .await,
            ErrorCode::InvalidArgument,
        );
        s.dispose().await;
    });
}

#[cfg(unix)]
#[test]
fn refuses_a_nested_ignore_file_behind_a_symlink_that_leads_outside_the_worktree() {
    block(async {
        let s = open(|b| b).await;
        let outside = temp_dir(&s);
        std::os::unix::fs::symlink(&outside, s.abs("linked")).unwrap();
        expect_err(
            s.services
                .ignore
                .ignore(&s.session, "linked/sub/x.log", IgnoreFile::Nested, &ro())
                .await,
            ErrorCode::InvalidArgument,
        );
        assert!(!outside.join("sub").join(".gitignore").exists());
        assert!(!outside.join(".gitignore").exists());
        s.dispose().await;
    });
}

#[test]
fn refuses_to_undo_when_the_ignore_file_changed_since() {
    block(async {
        let s = open(|b| b).await;
        expect_ok(
            s.services
                .ignore
                .ignore(&s.session, "tmp/", IgnoreFile::Root, &ro())
                .await,
        );
        s.write(".gitignore", "edited by hand\n");
        expect_err(s.undo().await, ErrorCode::UndoConflict);
        assert_eq!(s.read(".gitignore"), "edited by hand\n");
        s.dispose().await;
    });
}

#[test]
fn stops_tracking_files_keeping_them_undo_tracks_them_again() {
    block(async {
        let s = open(|b| b).await;
        round_trip(
            &s,
            s.services.ignore.stop_tracking(
                &s.session,
                &LocalPathList::Paths(vec!["src/a.ts".to_owned()]),
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|(): &()| assert!(s.exists("src/a.ts")))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}

// hooks

#[test]
fn lists_disables_and_enables_hooks_undo_restores_the_state() {
    block(async {
        let s = open(|b| b.hook("pre-commit", "exit 0", 0)).await;
        let o = CallOptions::default();
        let view = expect_ok(s.services.hooks.list(&s.session, &o).await);
        assert!(
            view.hooks
                .iter()
                .find(|h| h.name == "pre-commit")
                .unwrap()
                .enabled
        );
        assert_eq!(view.configured, None);
        let file = Path::new(&view.path).join("pre-commit");
        round_trip(
            &s,
            s.services
                .hooks
                .set_enabled(&s.session, "pre-commit", false, &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| assert!(!file.exists()))),
                after_undo: Some(Box::new(|| assert!(file.exists()))),
            },
        )
        .await;
        expect_ok(s.undo().await);
        round_trip(
            &s,
            s.services
                .hooks
                .set_enabled(&s.session, "pre-commit", true, &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
                        assert_ne!(mode & 0o111, 0);
                    }
                    #[cfg(not(unix))]
                    assert!(file.exists());
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        expect_err(
            s.services
                .hooks
                .set_enabled(&s.session, "no-such-hook", true, &ro())
                .await,
            ErrorCode::NotFound,
        );
        expect_err(
            s.services
                .hooks
                .set_enabled(&s.session, "../escape", true, &ro())
                .await,
            ErrorCode::InvalidArgument,
        );
        s.dispose().await;
    });
}

#[test]
fn sets_core_hooks_path_undo_restores_the_default() {
    block(async {
        let s = open(|b| b).await;
        std::fs::create_dir(s.abs(".githooks")).unwrap();
        let configured = || {
            smol::block_on(s.services.hooks.list(&s.session, &CallOptions::default()))
                .unwrap()
                .configured
        };
        round_trip(
            &s,
            s.services
                .hooks
                .set_hooks_path(&s.session, Some(".githooks"), &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| {
                    assert_eq!(configured().as_deref(), Some(".githooks"));
                })),
                after_undo: Some(Box::new(|| assert_eq!(configured(), None))),
            },
        )
        .await;
        expect_ok(
            s.services
                .hooks
                .set_hooks_path(&s.session, None, &ro())
                .await,
        );
        s.dispose().await;
    });
}

// init

async fn init_service(s: &Stack) -> (InitService, gitaverse_git_fixtures::Repo) {
    let lib = RepoFixture::in_env(&s.env)
        .commit("x", CommitOptions::default().allow_empty())
        .build()
        .unwrap();
    let engine = real_git_engine(&lib).await;
    let service = InitService::new(InitServiceDeps {
        discovery: Arc::clone(&engine.discovery),
        fs: Arc::new(RealFileSystem),
        clock: Arc::new(RealClock::new()),
    });
    (service, lib)
}

#[test]
fn creates_a_repository_with_gitignore_licence_and_readme_from_the_catalogue() {
    block(async {
        let s = open(|b| b).await;
        let (service, lib) = init_service(&s).await;
        let dir = temp_dir(&s).join("new project");
        let r = expect_ok(
            service
                .init(
                    &path_str(&dir),
                    &InitOptions {
                        initial_branch: Some("trunk".to_owned()),
                        gitignore_templates: vec!["Node".to_owned(), "macOS".to_owned()],
                        licence: Some(LicenceChoice {
                            id: "MIT".to_owned(),
                            holder: Some("Ada Lovelace".to_owned()),
                            year: Some(2026),
                        }),
                        readme: ReadmeChoice::DirectoryName,
                        bare: None,
                    },
                    &CallOptions::default(),
                )
                .await,
        );
        assert_eq!(r.created, [".gitignore", "LICENSE", "README.md"]);
        assert_eq!(
            std::fs::read_to_string(dir.join("README.md")).unwrap(),
            "# new project\n"
        );
        assert!(
            std::fs::read_to_string(dir.join("LICENSE"))
                .unwrap()
                .contains("Copyright (c) 2026 Ada Lovelace")
        );
        let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(ignore.contains("node_modules/"));
        assert!(ignore.contains(".DS_Store"));
        let head = lib
            .git_with(&["symbolic-ref", "HEAD"], &GitCallOptions::cwd(&dir))
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&head.stdout).trim(),
            "refs/heads/trunk"
        );
        let catalogue: Vec<String> = INIT_TEMPLATES
            .licences()
            .iter()
            .map(|(id, _)| (*id).to_owned())
            .collect();
        assert_eq!(service.templates().licences, catalogue);
        s.dispose().await;
    });
}

#[test]
fn keeps_existing_files_and_creates_bare_repositories_without_files() {
    block(async {
        let s = open(|b| b).await;
        let (service, _lib) = init_service(&s).await;
        let o = CallOptions::default();
        let dir = temp_dir(&s);
        std::fs::write(dir.join("README.md"), "mine\n").unwrap();
        let r = expect_ok(
            service
                .init(
                    &path_str(&dir),
                    &InitOptions {
                        readme: ReadmeChoice::Titled("Title".to_owned()),
                        licence: Some("ISC".into()),
                        ..InitOptions::default()
                    },
                    &o,
                )
                .await,
        );
        assert_eq!(r.skipped, ["README.md"]);
        assert_eq!(
            std::fs::read_to_string(dir.join("README.md")).unwrap(),
            "mine\n"
        );
        let bare = expect_ok(
            service
                .init(
                    &path_str(&temp_dir(&s).join("bare.git")),
                    &InitOptions {
                        bare: Some(true),
                        readme: ReadmeChoice::DirectoryName,
                        ..InitOptions::default()
                    },
                    &o,
                )
                .await,
        );
        assert!(bare.info.is_bare);
        assert!(bare.created.is_empty());
        expect_err(
            service
                .init(
                    &path_str(&dir.join("x")),
                    &InitOptions {
                        licence: Some("GPL-9".into()),
                        ..InitOptions::default()
                    },
                    &o,
                )
                .await,
            ErrorCode::InvalidArgument,
        );
        assert!(!dir.join("x").exists());
        s.dispose().await;
    });
}
