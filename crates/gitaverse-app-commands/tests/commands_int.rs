//! Port of `commands/commands.int.test.ts`: the command pipeline on real temporary repositories
//! (isolated git environment from `gitaverse-git-fixtures`), through the real git CLI engine.
//!
//! The session comes, as in TS, from `create_test_session` with the engine factory of
//! `real_git_engine_factory` (`gitaverse-application-testing`). TS shares one isolated
//! environment across the file; each Rust test makes its own (tests run in parallel).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests read and write the fixture repositories \
              with std::fs (the crate under test still does no I/O)"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_app_commands::{
    CommandContext, CommandExecutor, CommandExecutorDeps, CommandRegistry, CommandResult,
    CommandSpec, JournalEntry, JournalKeep, RunOptions, SnapshotKeep, SnapshotStore,
    SnapshotStoreOptions, UNDO_REF_NAME, UndoBackupStrategy, UndoJournal, command_engine,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_application_testing::commands::{file_document_store, sample_handlers};
use gitaverse_application_testing::{
    RealGitEngineFactory, RealGitEngineOptions, TestSession, TestSessionOptions,
    create_test_session, real_git_engine_factory,
};
use gitaverse_git_fixtures::real_os::{RealClock, RealFileSystem};
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, GitCallOptions, IsolatedGitEnv, ObservableState, Repo,
    RepoFixture, RepoFixtureBuilder, with_external_git,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Metrics, Result};
use gitaverse_ports::{ClockPort, FileSystemPort, RefListOptions};
use gitaverse_testing::FakeMetrics;
use serde_json::{Value, json};

/// The pipeline of one test: registry, executor, journal and snapshots over a real session.
struct Wired {
    executor: Arc<CommandExecutor>,
    journal: Arc<UndoJournal>,
    snapshots: Arc<SnapshotStore>,
}

/// TS `wire`: the sample handlers, a snapshot store with backups and a journal over a
/// file-backed store in `store_dir`, all on the real clock and file system.
fn wire(store_dir: &Path) -> Wired {
    let fs: Arc<dyn FileSystemPort> = Arc::new(RealFileSystem);
    let clock: Arc<dyn ClockPort> = Arc::new(RealClock::new());
    let registry = Arc::new(CommandRegistry::new());
    for h in sample_handlers(&fs) {
        registry.register(h).expect("register a handler").detach();
    }
    let snapshots = Arc::new(SnapshotStore::new(
        Arc::clone(&clock),
        SnapshotStoreOptions {
            backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)))),
            max_backup_bytes: None,
            max_walk: None,
        },
    ));
    let journal = Arc::new(UndoJournal::new(
        file_document_store(store_dir),
        Arc::clone(&clock),
        Arc::clone(&fs),
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry,
        journal: Arc::clone(&journal),
        snapshots: Arc::clone(&snapshots),
        clock,
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs,
    }));
    Wired {
        executor,
        journal,
        snapshots,
    }
}

struct Pipeline {
    opened: TestSession,
    engines: Arc<RealGitEngineFactory>,
    wired: Wired,
    store_dir: PathBuf,
    repo: Arc<Repo>,
    _env: IsolatedGitEnv,
}

fn o() -> CallOptions {
    CallOptions::default()
}

impl Pipeline {
    fn session(&self) -> &Arc<RepositorySession> {
        &self.opened.session
    }

    async fn run(&self, command_type: &str, params: Value) -> Result<CommandResult> {
        self.wired
            .executor
            .run(
                self.session(),
                &CommandSpec::new(command_type, params),
                &RunOptions::default(),
            )
            .await
    }

    async fn undo(&self) -> Result<CommandResult<JournalEntry>> {
        self.wired
            .journal
            .undo(self.session(), &*self.wired.executor, &o())
            .await
    }

    async fn redo(&self) -> Result<CommandResult<JournalEntry>> {
        self.wired
            .journal
            .redo(self.session(), &*self.wired.executor, &o())
            .await
    }

    fn context(&self) -> CommandContext {
        CommandContext::new(
            Arc::clone(self.session()),
            command_engine(&self.session().engine),
            CancellationToken::new(),
            |_| {},
            |_| {},
        )
    }

    fn file(&self, rel: &str) -> PathBuf {
        self.repo.path().join(rel)
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.file(rel)).unwrap()
    }

    async fn dispose(self) {
        self.opened.dispose().await;
        self.engines.dispose().await;
        drop(self.repo);
    }
}

/// TS `open`: a repository with commit `a` (README.md, src/index.ts) and branch `feature`.
async fn open_with(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Pipeline {
    let env = IsolatedGitEnv::new();
    let base = RepoFixture::in_env(&env)
        .commit(
            "a",
            CommitOptions::with_files([("README.md", "hello\n"), ("src/index.ts", "export {};\n")]),
        )
        .branch("feature", BranchOptions::at("a"));
    let repo = build(base).build().unwrap();
    let store_dir = env.root().join("gitaverse-journal");
    std::fs::create_dir_all(&store_dir).unwrap();
    let repo = Arc::new(repo);
    let engines = Arc::new(
        real_git_engine_factory(&*repo, RealGitEngineOptions::default())
            .await
            .unwrap(),
    );
    let opened = create_test_session(TestSessionOptions {
        repo: Some(Arc::clone(&repo) as _),
        engine_factory: Some(Arc::clone(&engines) as _),
        ..TestSessionOptions::default()
    })
    .await
    .unwrap();
    let wired = wire(&store_dir);
    Pipeline {
        opened,
        engines,
        wired,
        store_dir,
        repo,
        _env: env,
    }
}

async fn open() -> Pipeline {
    open_with(|b| b).await
}

/// `observable_state` without our own undo ref.
fn state(repo: &Repo) -> ObservableState {
    let mut s = repo.state().unwrap();
    s.refs.remove(UNDO_REF_NAME);
    s
}

fn ref_names(repo: &Repo) -> Vec<String> {
    let r = repo.git(&["for-each-ref", "--format=%(refname)"]).unwrap();
    String::from_utf8_lossy(&r.stdout)
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn object_exists(repo: &Repo, oid: &str) -> bool {
    repo.git_with(&["cat-file", "-e", oid], &GitCallOptions::expect_fail())
        .unwrap()
        .code
        == 0
}

fn must<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("{}: {}", e.code().as_str(), e.message().fallback))
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected an error").code()
}

#[test]
#[ignore = "real-git"]
fn undo_and_redo_of_ref_moving_commands_restore_observable_state() {
    smol::block_on(async {
        let p = open().await;
        let s0 = state(&p.repo);
        must(
            p.run(
                "commit",
                json!({ "message": "two", "files": { "docs/ü with space.md": "unicode\r\n" } }),
            )
            .await,
        );
        let s1 = state(&p.repo);
        must(p.run("branch.create", json!({ "name": "topic/x" })).await);
        let s2 = state(&p.repo);
        assert_eq!(s2.refs.get("refs/heads/topic/x"), s1.head.oid.as_ref());
        must(p.undo().await);
        assert_eq!(state(&p.repo), s1);
        must(p.undo().await);
        let back = state(&p.repo);
        assert_eq!(back.head, s0.head);
        assert_eq!(back.refs, s0.refs);
        assert_eq!(back.index, s0.index);
        must(p.redo().await);
        let re1 = state(&p.repo);
        assert_eq!(re1.refs, s1.refs);
        assert_eq!(re1.index, s1.index);
        must(p.redo().await);
        assert_eq!(state(&p.repo).refs, s2.refs);
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refs_gitaverse_undo_is_the_only_extra_ref_and_is_never_listed_by_the_refs_port() {
    smol::block_on(async {
        let p = open().await;
        let before = ref_names(&p.repo);
        must(p.run("tag.create", json!({ "name": "v1" })).await);
        must(p.run("tag.move", json!({ "name": "v1" })).await);
        let mut added: Vec<String> = ref_names(&p.repo)
            .into_iter()
            .filter(|n| !before.contains(n))
            .collect();
        added.sort();
        assert_eq!(added, ["refs/gitaverse/undo", "refs/tags/v1"]);
        let listed = must(
            p.session()
                .engine
                .refs
                .list(&p.session().info, &RefListOptions::default(), &o())
                .await,
        );
        assert!(listed.iter().all(|r| r.name.as_str() != UNDO_REF_NAME));
        must(p.undo().await);
        must(p.undo().await);
        let added: Vec<String> = ref_names(&p.repo)
            .into_iter()
            .filter(|n| !before.contains(n))
            .collect();
        assert_eq!(added, ["refs/gitaverse/undo"]);
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn the_snapshot_chain_survives_git_gc_prune_now_with_index_trees_and_backups() {
    smol::block_on(async {
        let p = open().await;
        p.repo.write_file("README.md", "dirty edit\n").unwrap();
        p.repo.write_file("scratch.txt", "untracked\n").unwrap();
        must(
            p.run("stage", json!({ "files": { "staged.txt": "staged\n" } }))
                .await,
        );
        must(p.run("reset", json!({ "mode": "hard", "steps": 0 })).await);
        must(p.run("branch.create", json!({ "name": "kept" })).await);
        let ctx = p.context();
        let snaps = must(p.wired.snapshots.list(&ctx, &o()).await);
        assert_eq!(snaps.len(), 3);
        // Make the objects loose-unreachable candidates, then collect garbage.
        p.repo
            .git(&["reflog", "expire", "--expire=now", "--all"])
            .unwrap();
        p.repo.git(&["gc", "--prune=now", "--quiet"]).unwrap();
        let after = must(p.wired.snapshots.list(&ctx, &o()).await);
        assert_eq!(
            after.iter().map(|s| &s.id).collect::<Vec<_>>(),
            snaps.iter().map(|s| &s.id).collect::<Vec<_>>()
        );
        for s in &after {
            assert!(object_exists(&p.repo, s.refs.as_str()));
            if let Some(tree) = &s.index_tree {
                assert!(object_exists(&p.repo, tree.as_str()));
            }
            if let Some(backup) = &s.backup {
                assert!(object_exists(&p.repo, backup.as_str()));
            }
            must(p.wired.snapshots.refs_of(&ctx, s, &o()).await);
        }
        assert!(after.iter().any(|s| s.backup.is_some()));
        // Undo still works after gc: the reset brings back the dirty files from the backup.
        must(p.undo().await);
        must(p.undo().await);
        assert_eq!(p.read("README.md"), "dirty edit\n");
        assert_eq!(p.read("scratch.txt"), "untracked\n");
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_with_undo_conflict_after_an_external_commit_and_changes_nothing() {
    smol::block_on(async {
        let p = open().await;
        must(
            p.run(
                "commit",
                json!({ "message": "ours", "files": { "ours.txt": "o\n" } }),
            )
            .await,
        );
        with_external_git(&p.repo, |git| {
            std::fs::write(p.file("theirs.txt"), "t\n").unwrap();
            git(&["add", "theirs.txt"])?;
            git(&["commit", "-m", "theirs"])
        })
        .unwrap();
        let before = state(&p.repo);
        assert_eq!(code(p.undo().await), ErrorCode::UndoConflict);
        assert_eq!(state(&p.repo), before);
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn backs_up_untracked_and_ignored_files_and_restores_them_on_undo() {
    smol::block_on(async {
        let p = open_with(|b| {
            b.commit(
                "ignore",
                CommitOptions::with_files([(".gitignore", "build/\n")]),
            )
        })
        .await;
        p.repo
            .write_file("README.md", "local\r\nchanges\r\n")
            .unwrap();
        p.repo
            .write_file("notes ü 😀.txt", "untracked notes\n")
            .unwrap();
        p.repo.git(&["config", "core.autocrlf", "false"]).unwrap();
        std::fs::create_dir_all(p.file("build")).unwrap();
        p.repo
            .write_file("build/out.log", "ignored output\n")
            .unwrap();
        let r = must(
            p.run(
                "discard",
                json!({ "paths": ["README.md", "notes ü 😀.txt", "build"], "ignored": true }),
            )
            .await,
        );
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(p.read("README.md"), "hello\n");
        assert!(!p.file("notes ü 😀.txt").exists());
        assert!(!p.file("build/out.log").exists());
        let entry = p.wired.journal.entries(p.session()).last().cloned();
        let id = entry
            .as_ref()
            .and_then(|e| e.snapshot.clone())
            .unwrap_or_default();
        let snap = must(p.wired.snapshots.read(&p.context(), &id, None, &o()).await);
        let mut paths = snap.backup_paths.clone();
        paths.sort();
        assert_eq!(paths, ["README.md", "build/out.log", "notes ü 😀.txt"]);
        must(p.undo().await);
        assert_eq!(p.read("README.md"), "local\r\nchanges\r\n");
        assert_eq!(p.read("notes ü 😀.txt"), "untracked notes\n");
        assert_eq!(p.read("build/out.log"), "ignored output\n");
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn the_journal_survives_a_restart_a_second_undo_journal_over_the_same_store() {
    smol::block_on(async {
        let p = open().await;
        let s0 = state(&p.repo);
        must(p.run("branch.create", json!({ "name": "restart" })).await);
        must(
            p.run(
                "commit",
                json!({ "message": "c", "files": { "c.txt": "c\n" } }),
            )
            .await,
        );
        let fresh = wire(&p.store_dir);
        let loaded = must(fresh.journal.load(p.session(), &o()).await);
        assert_eq!(
            loaded
                .iter()
                .map(|e| e.entry_type.as_str())
                .collect::<Vec<_>>(),
            ["branch.create", "commit"]
        );
        must(
            fresh
                .journal
                .undo(p.session(), &*fresh.executor, &o())
                .await,
        );
        must(
            fresh
                .journal
                .undo(p.session(), &*fresh.executor, &o())
                .await,
        );
        let s = state(&p.repo);
        assert_eq!(s.refs, s0.refs);
        assert_eq!(s.index, s0.index);
        // The id is pinned in the repository on the first write and shared by both instances.
        let pinned =
            std::fs::read_to_string(p.repo.common_dir().join("gitaverse").join("id")).unwrap();
        assert_eq!(
            must(fresh.journal.repo_identity(p.session(), &o()).await),
            pinned.trim()
        );
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn prune_keeps_the_newest_snapshots_the_old_ones_become_unreachable() {
    smol::block_on(async {
        let p = open().await;
        for name in ["p1", "p2", "p3", "p4"] {
            must(p.run("branch.create", json!({ "name": name })).await);
        }
        let ctx = p.context();
        let all = must(p.wired.snapshots.list(&ctx, &o()).await);
        assert_eq!(all.len(), 4);
        must(
            p.wired
                .snapshots
                .prune(
                    &ctx,
                    SnapshotKeep {
                        count: 2,
                        days: 365.0,
                    },
                    &o(),
                )
                .await,
        );
        must(
            p.wired
                .journal
                .prune(
                    p.session(),
                    JournalKeep {
                        count: 2,
                        days: None,
                    },
                    &o(),
                )
                .await,
        );
        let kept = must(p.wired.snapshots.list(&ctx, &o()).await);
        assert_eq!(
            kept.iter().map(|s| &s.id).collect::<Vec<_>>(),
            all[..2].iter().map(|s| &s.id).collect::<Vec<_>>()
        );
        p.repo
            .git(&["reflog", "expire", "--expire=now", "--all"])
            .unwrap();
        p.repo.git(&["gc", "--prune=now", "--quiet"]).unwrap();
        for old in &all[2..] {
            assert!(!object_exists(&p.repo, old.commit.as_str()));
        }
        for s in &kept {
            assert!(object_exists(&p.repo, s.commit.as_str()));
        }
        // The kept entries still undo (their snapshot hints are stale; the walk finds them).
        must(p.undo().await);
        must(p.undo().await);
        assert!(p.undo().await.is_err());
        let names = ref_names(&p.repo);
        assert!(names.iter().any(|n| n == "refs/heads/p1"));
        assert!(names.iter().any(|n| n == "refs/heads/p2"));
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_with_index_locked_while_another_process_holds_index_lock() {
    smol::block_on(async {
        let p = open().await;
        let lock = p.repo.git_dir().join("index.lock");
        std::fs::write(&lock, "").unwrap();
        let r = p.run("stage", json!({ "files": { "x.txt": "x\n" } })).await;
        assert_eq!(code(r), ErrorCode::IndexLocked);
        std::fs::remove_file(&lock).unwrap();
        must(p.run("stage", json!({ "files": { "x.txt": "x\n" } })).await);
        p.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn opening_and_reading_never_write_the_repository_identity() {
    smol::block_on(async {
        let p = open().await;
        let id = p.repo.common_dir().join("gitaverse").join("id");
        must(p.wired.journal.load(p.session(), &o()).await);
        must(p.wired.journal.repo_identity(p.session(), &o()).await);
        assert!(!id.exists());
        must(p.run("tag.create", json!({ "name": "first-write" })).await);
        assert!(id.exists());
        p.dispose().await;
    });
}
