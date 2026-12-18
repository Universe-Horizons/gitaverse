//! Integration stack of the workspaces module (port of `workspaces/__fixtures__/stack.ts`):
//! several real fixture repositories (each with a local bare `origin`), the production
//! `RepositoryRegistry` over the real git engine, the real remote services and the workspace
//! services on the real file system.
//!
//! The engines come from `gitaverse-application-testing`'s root: `real_git_engine_factory` (one
//! engine per session, TS `realGitEngineFactory`), `real_remote_engine` on that factory and
//! `real_clock`. Differences from TypeScript: the registry runs on a fake clock (no
//! timer-driven refreshes), as the local stack of `gitaverse-application-testing` does; the
//! journal's document store counts `append_line` calls (TS spied on `store.appendLine`).

#![allow(
    dead_code,
    clippy::unused_self,
    unreachable_pub,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test fixtures: a broken fixture is a failed test; the helpers write fixture files \
              with std::fs"
)]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_app_commands::{
    CommandExecutor, CommandExecutorDeps, CommandRegistry, SnapshotStore, SnapshotStoreOptions,
    UndoBackupStrategy, UndoJournal,
};
use gitaverse_app_integrations::{IssueListQuery, PullRequestListQuery};
use gitaverse_app_local::{LocalHandlerDeps, local_handlers};
use gitaverse_app_remote::{
    RemoteFetcher, RemoteServices, RemoteServicesDeps, create_remote_services,
};
use gitaverse_app_session::{
    EngineFactory, RefreshSchedulerOptions, RepositoryRegistry, RepositoryRegistryDeps,
    RepositorySession, ResourceGovernor, ResourceGovernorOptions,
};
use gitaverse_app_workspaces::{
    BulkPuller, IssueLister, PullRequestLister, SessionProvider, WorkspaceServices,
    WorkspaceServicesDeps, WorkspaceSessions, create_workspace_services,
};
use gitaverse_application_testing::{
    RealGitEngineFactory, RealGitEngineOptions, RealRemoteEngineOptions, real_clock,
    real_git_engine_factory, real_remote_engine,
};
use gitaverse_git_fixtures::real_os::RealFileSystem;
use gitaverse_git_fixtures::{
    CommitOptions, FixtureEnv, GitCallOptions, IsolatedGitEnv, RemoteOptions, Repo, RepoFixture,
};
use gitaverse_kernel::{BoxFuture, CallOptions, Metrics, Release, Result};
use gitaverse_ports::{
    ClockPort, DocumentStorePort, FileSystemPort, FileWatcherPort, HostedIssue, HostedPage,
    HostedPullRequest, StallTimeout, VersionedDocument,
};
use gitaverse_testing::{FakeClock, FakeFileWatcher, FakeMetrics, InMemoryDocumentStore};
use serde_json::Value;

/// Runs `fut` to completion on the current thread.
pub fn block<T>(fut: impl Future<Output = T>) -> T {
    smol::block_on(fut)
}

/// Unwraps an `Ok` (fails with the error otherwise).
pub fn ok<T>(r: Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("expected Ok, got {:?}: {}", e.code(), e.message().fallback),
    }
}

/// A document store that counts `append_line` calls (the undo journal's writes).
pub struct CountingStore {
    pub inner: InMemoryDocumentStore,
    pub lines: AtomicUsize,
}

impl DocumentStorePort for CountingStore {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>> {
        self.inner.read(name, opts)
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        self.inner.write(name, doc, expected_version, opts)
    }

    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        self.inner.watch(name, callback)
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.lines.fetch_add(1, Ordering::SeqCst);
        self.inner.append_line(name, line, opts)
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        self.inner.read_lines(name, opts)
    }
}

/// Inbox listings with nothing hosted (no accounts in these tests).
struct NoHosting;

impl PullRequestLister for NoHosting {
    fn list<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _query: &'a PullRequestListQuery,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(std::future::ready(Ok(HostedPage {
            items: Vec::new(),
            next_cursor: None,
        })))
    }
}

impl IssueLister for NoHosting {
    fn list<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _query: &'a IssueListQuery,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(std::future::ready(Ok(HostedPage {
            items: Vec::new(),
            next_cursor: None,
        })))
    }
}

/// The stack (TS `WorkspaceStack`).
pub struct WorkspaceStack {
    pub repos: Vec<Arc<Repo>>,
    /// The engine factory of the registry (and of the remote engine).
    pub factory: Arc<RealGitEngineFactory>,
    pub registry: Arc<RepositoryRegistry>,
    pub remote: RemoteServices,
    pub services: WorkspaceServices,
    /// The undo journal's store.
    pub journal_store: Arc<CountingStore>,
    /// A scratch directory outside the repositories.
    pub scratch: PathBuf,
    clones: AtomicUsize,
    // Dropped last: the repositories live in it.
    env: IsolatedGitEnv,
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

/// `count` repositories (`one`, `two`, ...) with one commit each, pushed to their own origin
/// (TS `openWorkspaceStack`).
pub fn open(count: usize) -> WorkspaceStack {
    let env = IsolatedGitEnv::new();
    let names = ["one", "two", "three", "four", "five", "six"];
    let repos: Vec<Arc<Repo>> = names[..count]
        .iter()
        .map(|n| {
            Arc::new(
                RepoFixture::in_env(&env)
                    .commit(
                        *n,
                        CommitOptions::with_files([(format!("{n}.txt"), format!("{n}\n"))]),
                    )
                    .remote("origin", RemoteOptions::default())
                    .build()
                    .unwrap(),
            )
        })
        .collect();
    let first = Arc::clone(&repos[0]);
    let fs: Arc<dyn FileSystemPort> = Arc::new(RealFileSystem);
    let clock: Arc<dyn ClockPort> = Arc::new(real_clock());
    let factory = Arc::new(ok(block(real_git_engine_factory(
        &*first,
        RealGitEngineOptions::default(),
    ))));
    let port = real_remote_engine(
        &factory,
        RealRemoteEngineOptions {
            stall_timeout: StallTimeout::default(),
            askpass: None,
        },
    )
    .remote;
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::clone(&factory) as Arc<dyn EngineFactory>,
        watcher: Arc::new(FakeFileWatcher::new()) as Arc<dyn FileWatcherPort>,
        fs: Arc::clone(&fs),
        clock: Arc::new(FakeClock::new()),
        metrics: Arc::new(FakeMetrics::new()),
        governor: Arc::new(ResourceGovernor::new(
            ResourceGovernorOptions {
                total_bytes: 64 * 1024 * 1024,
                max_cat_file_processes: 4,
                background_after: Duration::from_mins(1),
            },
            Arc::new(FakeClock::new()),
        )),
        refresh: RefreshSchedulerOptions {
            idle_refresh_index: Some(Duration::ZERO),
            prefetch_status: Some(false),
            ..RefreshSchedulerOptions::default()
        },
    }));
    let commands = Arc::new(CommandRegistry::new());
    for h in local_handlers(&LocalHandlerDeps::new(Arc::clone(&fs))) {
        commands.register(h).expect("register a handler").detach();
    }
    let journal_store = Arc::new(CountingStore {
        inner: InMemoryDocumentStore::new(),
        lines: AtomicUsize::new(0),
    });
    let executor = Arc::new(CommandExecutor::new(CommandExecutorDeps {
        registry: Arc::clone(&commands),
        journal: Arc::new(UndoJournal::new(
            Arc::clone(&journal_store) as Arc<dyn DocumentStorePort>,
            Arc::clone(&clock),
            Arc::clone(&fs),
        )),
        snapshots: Arc::new(SnapshotStore::new(
            Arc::clone(&clock),
            SnapshotStoreOptions {
                backup: Some(Arc::new(UndoBackupStrategy::new(Arc::clone(&fs)))),
                max_backup_bytes: None,
                max_walk: None,
            },
        )),
        clock: Arc::clone(&clock),
        metrics: Arc::new(FakeMetrics::new()) as Arc<dyn Metrics>,
        fs: Arc::clone(&fs),
    }));
    let remote = create_remote_services(&RemoteServicesDeps::new(
        executor,
        port,
        Arc::clone(&clock),
        Arc::clone(&fs),
    ));
    for h in &remote.handlers {
        commands
            .register(Arc::clone(h))
            .expect("register a remote handler")
            .detach();
    }
    let services = create_workspace_services(WorkspaceServicesDeps {
        store: Arc::new(InMemoryDocumentStore::new()),
        clock,
        fs,
        sessions: WorkspaceSessions::new(Arc::clone(&registry) as Arc<dyn SessionProvider>),
        fetch: Some(Arc::clone(&remote.fetch) as Arc<dyn RemoteFetcher>),
        pull: Some(Arc::new(remote.pull.clone()) as Arc<dyn BulkPuller>),
        concurrency: None,
        status: None,
        pull_requests: Arc::new(NoHosting),
        issues: Arc::new(NoHosting),
        home: None,
    });
    ok(block(services.load(&CallOptions::default())));
    let scratch = env.root().join(format!(
        "scratch-{}",
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&scratch).unwrap();
    WorkspaceStack {
        repos,
        factory,
        registry,
        remote,
        services,
        journal_store,
        scratch,
        clones: AtomicUsize::new(0),
        env,
    }
}

impl WorkspaceStack {
    /// The isolated git environment of the stack (for fixtures built beside its repositories).
    pub fn fixture_env(&self) -> FixtureEnv {
        FixtureEnv::from(&self.env)
    }

    /// Runs git for `repo` in `cwd` (default the repository); trimmed standard output.
    pub fn git(&self, repo: &Repo, args: &[&str], cwd: Option<&Path>) -> String {
        let o = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
        let r = repo
            .git_with(args, &o)
            .unwrap_or_else(|e| panic!("git {args:?}: {}", e.message().fallback));
        String::from_utf8_lossy(&r.stdout).trim().to_owned()
    }

    /// `git rev-parse --verify -q <rev>`, or an empty string.
    pub fn rev(&self, repo: &Repo, rev: &str) -> String {
        let r = repo
            .git_with(
                &["rev-parse", "--verify", "-q", rev],
                &GitCallOptions::expect_fail(),
            )
            .unwrap();
        if r.code == 0 {
            String::from_utf8_lossy(&r.stdout).trim().to_owned()
        } else {
            String::new()
        }
    }

    /// The path of `repo` as text.
    pub fn path_of(repo: &Repo) -> String {
        repo.path().to_string_lossy().into_owned()
    }

    /// The bare origin of `repo`.
    pub fn origin(repo: &Repo) -> PathBuf {
        repo.remotes()["origin"].clone()
    }

    /// Index of the repository at `path` (TS `at`).
    pub fn at(&self, path: &str) -> usize {
        self.repos
            .iter()
            .position(|r| Self::path_of(r) == path)
            .unwrap_or(usize::MAX)
    }

    /// Commits `files` in a fresh clone of the repository's origin and pushes `main`; the new
    /// commit (TS `pushFromElsewhere`).
    pub fn push_from_elsewhere(&self, repo: &Repo, files: &[(&str, &str)]) -> String {
        let n = self.clones.fetch_add(1, Ordering::SeqCst) + 1;
        let dir = self.scratch.join(format!("elsewhere-{n}"));
        let bare = Self::origin(repo);
        self.git(
            repo,
            &[
                "clone",
                "-q",
                &bare.to_string_lossy(),
                &dir.to_string_lossy(),
            ],
            None,
        );
        for (p, c) in files {
            let path = dir.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, c).unwrap();
            self.git(repo, &["add", "--", p], Some(&dir));
        }
        self.git(repo, &["commit", "-q", "-m", "elsewhere"], Some(&dir));
        self.git(repo, &["push", "-q", "origin", "HEAD:main"], Some(&dir));
        self.git(repo, &["rev-parse", "HEAD"], Some(&dir))
    }

    /// Stops the services and closes every session.
    pub fn dispose(self) {
        self.services.dispose();
        self.remote.dispose();
        block(async {
            self.registry.dispose().await;
            self.factory.dispose().await;
        });
    }
}
