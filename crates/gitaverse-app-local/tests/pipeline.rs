//! Port of `local/pipeline.test.ts`: the local handlers inside the real command pipeline over the
//! in-memory `FakeGit`: operation state blocking, published warnings in the result, stale
//! `index.lock`, queued cancellation, and undo/redo of reset and stage restoring the observable
//! state.
//!
//! TS reuses `makeHarness` and patches the fake's engine object (a scripted commit port,
//! `log.isAncestor`, `log.containingRefs`). The Rust harness opens its session on the plain
//! fake engine, so this file wires the same pipeline (registry, snapshots with backups, journal,
//! executor) on a session whose engine is the fake's with those three members replaced.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_app_commands::{
    CommandExecutor, CommandExecutorDeps, CommandRegistry, CommandResult, CommandSpec,
    JournalEntry, RunOptions, SnapshotStore, SnapshotStoreOptions, UndoBackupStrategy, UndoJournal,
};
use gitaverse_app_local::{LocalHandlerDeps, local_handlers};
use gitaverse_app_session::{
    EngineFactory, OpenOptions, RefreshSchedulerOptions, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_application_testing::commands::{FAKE_GIT_DIR, FAKE_ROOT, FakeGit};
use gitaverse_application_testing::local::{ScriptedCommit, visible_state};
use gitaverse_domain::{
    Commit, CommitSummary, Oid, RefName, RepositoryInfo, RepositoryOperationState, Revspec,
};
use gitaverse_git_fixtures::ObservableState;
use gitaverse_kernel::{
    BoxFuture, CallOptions, CancellationToken, ErrorCode, Metrics, Result, ResultStream,
};
use gitaverse_ports::{
    ClockPort, CommitLogPort, CommitPort, CommitQuery, ContainingRefKind, FileSystemPort,
    FileWatcherPort, GitEngine,
};
use gitaverse_testing::{FakeClock, FakeFileWatcher, FakeMetrics, InMemoryDocumentStore};
use serde_json::{Value, json};
use support::{block, code};

type Published = Arc<Mutex<Vec<String>>>;

/// The fake's log with `is_ancestor` (`c1` is an ancestor of `c2`, nothing else) and
/// `containing_refs` (the test's published refs) replaced.
struct Log {
    inner: Arc<dyn CommitLogPort>,
    c1: Oid,
    c2: Oid,
    published: Published,
}

impl CommitLogPort for Log {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        self.inner.commit(repo, oid, opts)
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        self.inner.commits(repo, oids, opts)
    }

    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        self.inner.search(repo, query, opts)
    }

    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.inner.rev_parse(repo, rev, opts)
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.inner.merge_base(repo, a, b, opts)
    }

    fn is_ancestor<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        let r = a.as_str() == self.c1.as_str() && b.as_str() == self.c2.as_str();
        Box::pin(std::future::ready(Ok(r)))
    }

    fn containing_refs<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _oid: &'a Oid,
        _kind: ContainingRefKind,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        let refs = self
            .published
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|r| RefName::parse(r).unwrap())
            .collect();
        Box::pin(std::future::ready(Ok(refs)))
    }
}

struct Factory {
    info: RepositoryInfo,
    engine: GitEngine,
}

impl EngineFactory for Factory {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(std::future::ready(Ok(self.info.clone())))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        Box::pin(std::future::ready(Ok(self.engine.clone())))
    }
}

struct Setup {
    fake: FakeGit,
    sessions: Arc<RepositoryRegistry>,
    session: Arc<RepositorySession>,
    executor: Arc<CommandExecutor>,
    journal: Arc<UndoJournal>,
    commit: Arc<ScriptedCommit>,
    c1: Oid,
    c2: Oid,
    published: Published,
}

impl Setup {
    async fn run(&self, command_type: &str, params: Value) -> Result<CommandResult> {
        self.run_with(command_type, params, &RunOptions::default())
            .await
    }

    async fn run_with(
        &self,
        command_type: &str,
        params: Value,
        o: &RunOptions,
    ) -> Result<CommandResult> {
        self.executor
            .run(&self.session, &CommandSpec::new(command_type, params), o)
            .await
    }

    async fn undo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .undo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    async fn redo(&self) -> Result<CommandResult<JournalEntry>> {
        self.journal
            .redo(&self.session, &*self.executor, &CallOptions::default())
            .await
    }

    /// The fake's observable state without our own refs (the undo chain).
    fn observable(&self) -> ObservableState {
        visible_state(self.fake.observable())
    }

    fn publish(&self, refs: &[&str]) {
        *self
            .published
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            refs.iter().map(|r| (*r).to_owned()).collect();
    }

    fn write(&self, rel: &str, text: &str) {
        self.fake
            .fs()
            .seed_file(&format!("{FAKE_ROOT}/{rel}"), text);
    }

    async fn dispose(&self) {
        self.sessions.dispose().await;
    }
}

async fn setup() -> Setup {
    let fake = FakeGit::new();
    let c1 = fake.commit_files(&[("a.txt", "a\n"), ("b.txt", "b\n")], "one");
    let c2 = fake.commit_files(&[("a.txt", "a2\n")], "two");
    let commit = Arc::new(ScriptedCommit::new("commit"));
    let published: Published = Arc::default();
    let mut engine = fake.engine();
    engine.commit = Some(Arc::clone(&commit) as Arc<dyn CommitPort>);
    engine.log = Arc::new(Log {
        inner: Arc::clone(&engine.log),
        c1: c1.clone(),
        c2: c2.clone(),
        published: Arc::clone(&published),
    });
    let clock = FakeClock::new();
    let fs: Arc<dyn FileSystemPort> = Arc::clone(fake.fs()) as Arc<dyn FileSystemPort>;
    let sessions = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(Factory {
            info: fake.info().clone(),
            engine,
        }),
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::clone(&fs),
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
        governor: Arc::new(ResourceGovernor::new(
            ResourceGovernorOptions {
                total_bytes: 64 * 1024 * 1024,
                max_cat_file_processes: 4,
                background_after: Duration::from_mins(10),
            },
            Arc::new(clock.clone()),
        )),
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(false),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let session = sessions
        .open(
            Path::new(FAKE_ROOT),
            OpenOptions::default(),
            &CallOptions::default(),
        )
        .await
        .unwrap();
    let registry = Arc::new(CommandRegistry::new());
    for h in local_handlers(&LocalHandlerDeps::new(Arc::clone(&fs))) {
        registry.register(h).unwrap().detach();
    }
    let clock: Arc<dyn ClockPort> = Arc::new(clock);
    let snapshots = Arc::new(SnapshotStore::new(
        Arc::clone(&clock),
        SnapshotStoreOptions {
            backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)))),
            max_backup_bytes: None,
            max_walk: None,
        },
    ));
    let journal = Arc::new(UndoJournal::new(
        Arc::new(InMemoryDocumentStore::new()),
        Arc::clone(&clock),
        Arc::clone(&fs),
    ));
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry,
        journal: Arc::clone(&journal),
        snapshots,
        clock,
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs,
    }));
    Setup {
        fake,
        sessions,
        session,
        executor,
        journal,
        commit,
        c1,
        c2,
        published,
    }
}

fn commit_params(message: &str) -> Value {
    json!({ "message": message, "amend": false, "noVerify": false, "coAuthors": [], "allowEmpty": false })
}

#[test]
fn refuses_history_rewrites_during_a_merge_but_lets_staging_and_the_concluding_commit_run() {
    block(async {
        let s = setup().await;
        s.fake
            .set_op_state(RepositoryOperationState::Merge { heads: Vec::new() });
        let reset = s
            .run("reset", json!({ "target": s.c1.as_str(), "mode": "hard" }))
            .await;
        assert_eq!(code(&reset), ErrorCode::OperationInProgress);
        let checkout = s
            .run(
                "branch.checkout",
                json!({ "target": s.c1.as_str(), "policy": "force", "detach": false }),
            )
            .await;
        assert_eq!(code(&checkout), ErrorCode::OperationInProgress);
        s.write("a.txt", "resolved\n");
        s.run("stage", json!({ "paths": ["a.txt"] })).await.unwrap();
        s.commit
            .expect_call("commit")
            .returns(Ok::<Oid, gitaverse_kernel::AppError>(s.c2.clone()));
        s.run("commit", commit_params("merge")).await.unwrap();
        s.fake.set_op_state(RepositoryOperationState::Rebase {
            interactive: false,
            onto: None,
            head_name: None,
            current: None,
            total: None,
        });
        let during = s.run("commit", commit_params("during rebase")).await;
        assert_eq!(code(&during), ErrorCode::OperationInProgress);
        s.dispose().await;
    });
}

#[test]
fn reset_of_published_commits_succeeds_with_a_warning_undo_and_redo_restore_the_state() {
    block(async {
        let s = setup().await;
        s.publish(&["refs/remotes/origin/main"]);
        let before = s.observable();
        let r = s
            .run("reset", json!({ "target": s.c1.as_str(), "mode": "hard" }))
            .await
            .unwrap();
        assert!(r.warnings.iter().any(|w| w.code == "reset.dropsPublished"));
        assert!(r.journal_entry_id.is_some());
        let after = s.observable();
        assert_eq!(after.head.oid.as_deref(), Some(s.c1.as_str()));
        s.undo().await.unwrap();
        assert_eq!(s.observable(), before);
        s.redo().await.unwrap();
        assert_eq!(s.observable(), after);
        s.dispose().await;
    });
}

#[test]
fn a_forward_reset_needs_no_warning_soft_reset_undo_keeps_the_worktree() {
    block(async {
        let s = setup().await;
        s.publish(&["refs/remotes/origin/main"]);
        s.run("reset", json!({ "target": s.c1.as_str(), "mode": "soft" }))
            .await
            .unwrap();
        let forward = s
            .run("reset", json!({ "target": s.c2.as_str(), "mode": "mixed" }))
            .await
            .unwrap();
        assert!(forward.warnings.is_empty());
        s.undo().await.unwrap();
        s.undo().await.unwrap();
        assert_eq!(s.observable().head.oid.as_deref(), Some(s.c2.as_str()));
        s.dispose().await;
    });
}

#[test]
fn stage_undo_restores_the_index_redo_stages_again() {
    block(async {
        let s = setup().await;
        s.write("b.txt", "changed\n");
        let before = s.observable();
        s.run("stage", json!({ "paths": "all" })).await.unwrap();
        let after = s.observable();
        assert_ne!(after.index, before.index);
        s.undo().await.unwrap();
        assert_eq!(s.observable(), before);
        s.redo().await.unwrap();
        assert_eq!(s.observable(), after);
        s.dispose().await;
    });
}

#[test]
fn refuses_index_changing_commands_while_index_lock_exists() {
    block(async {
        let s = setup().await;
        s.fake
            .fs()
            .seed_file(&format!("{FAKE_GIT_DIR}/index.lock"), "");
        assert_eq!(
            code(&s.run("stage", json!({ "paths": "all" })).await),
            ErrorCode::IndexLocked
        );
        assert_eq!(
            code(&s.run("commit", commit_params("x")).await),
            ErrorCode::IndexLocked
        );
        // Ref-only commands do not need the index.
        assert!(
            s.run("tag.delete", json!({ "names": ["nope"] }))
                .await
                .is_err()
        );
        s.dispose().await;
    });
}

#[test]
fn a_command_cancelled_while_queued_never_runs() {
    block(async {
        let s = setup().await;
        let token = CancellationToken::new();
        token.cancel();
        let r = s
            .run_with(
                "commit",
                commit_params("x"),
                &RunOptions {
                    op_id: None,
                    call: CallOptions::with_cancel(token),
                },
            )
            .await;
        assert_eq!(code(&r), ErrorCode::Cancelled);
        assert!(s.commit.calls().is_empty());
        s.dispose().await;
    });
}

#[test]
fn invalid_parameters_are_rejected_before_anything_runs() {
    block(async {
        let s = setup().await;
        let e = s
            .run("stage", json!({ "paths": ["../escape"] }))
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert!(e.details().get("issues").is_some());
        assert!(s.journal.entries(&s.session).is_empty());
        s.dispose().await;
    });
}
