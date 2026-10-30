//! Port of `session/session.int.test.ts`: real repositories (git-fixtures) + the real file
//! watcher (`gitaverse-adapter-os`) + the in-memory read model: watcher events become
//! `repo.changed` with the right areas; worktrees share one git-dir watch; chaos from an external
//! git process; commit-graph maintenance on real git.
//!
//! The TS test monkeypatches `refresh.notify` to see the raw notifications; Rust records the
//! watcher batches instead (a recording `FileWatcherPort`) and classifies them with the session's
//! `PathClassifier`, which is what the hub delivers.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git integration tests: assertions, real files and an external git thread"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_adapter_os::{OsFileWatcher, OsFileWatcherOptions};
use gitaverse_app_session::{
    BackgroundTasks, CommitGraphMaintenance, CommitGraphState, EngineFactory, OpenOptions,
    PartialEngine, PathClassifier, RefreshCause, RepoEvent, RepoLockState, RepositoryRegistry,
    RepositoryRegistryDeps, RepositorySession, ResourceGovernor, ResourceGovernorOptions,
    create_composite_engine,
};
use gitaverse_domain::{
    ChangeArea, Generations, HeadState, ObjectFormat, RefName, RepoId, RepoPath, RepositoryInfo,
    RepositoryOperationState, WorkingTreeStatus,
};
use gitaverse_git_fixtures::real_os::{RealClock, RealFileSystem};
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, Repo, RepoFixture, WorktreeOptions, with_external_git,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, LogLevel, Message, NoopMetrics,
    Release, Result,
};
use gitaverse_ports::{
    CommitGraphInfo, CommitGraphWriteOptions, FileWatcherPort, GcOptions, GitEngine, InitOptions,
    MaintenancePort, RepositoryDiscoveryPort, StatusOptions, StatusPort, WatchBatch, WatchCallback,
    WatchWorktreeOptions, WatcherBackend,
};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::read_model::{
    FixtureSnapshot, FromSnapshotOptions, InMemoryReadModel, SnapshotLocation,
    default_capabilities, scenario_from_snapshot,
};
use gitaverse_testing::{EventuallyOptions, RecordingLogger, eventually};
use smol::LocalExecutor;

const ID: &str = "fixture-repo";

fn unsupported() -> AppError {
    AppError::new(ErrorCode::Unsupported, Message::new("t", "not in tests"))
}

/// Discovery through real git (`rev-parse`), as the CLI engine does it.
struct GitDiscovery {
    git: std::ffi::OsString,
    env: std::collections::BTreeMap<String, String>,
}

impl RepositoryDiscoveryPort for GitDiscovery {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let out = gitaverse_git_fixtures::run_git(
            &self.git,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
                "--show-toplevel",
                "--is-shallow-repository",
            ],
            &gitaverse_git_fixtures::GitRunOptions {
                cwd: Some(path),
                ..gitaverse_git_fixtures::GitRunOptions::new(&self.env)
            },
        );
        let r = match out {
            Ok(run) if run.code == 0 => {
                let text = String::from_utf8_lossy(&run.stdout).into_owned();
                let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
                Ok(RepositoryInfo {
                    id: RepoId::parse(ID).unwrap(),
                    worktree: Some(RepoPath::parse(lines[2]).unwrap()),
                    git_dir: RepoPath::parse(lines[0]).unwrap(),
                    common_dir: RepoPath::parse(lines[1]).unwrap(),
                    is_bare: false,
                    is_shallow: lines.get(3) == Some(&"true"),
                    object_format: ObjectFormat::Sha1,
                })
            }
            _ => Err(AppError::new(
                ErrorCode::NotARepository,
                Message::new("n", "not a repo"),
            )),
        };
        Box::pin(std::future::ready(r))
    }

    fn head<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        Box::pin(async { Err(unsupported()) })
    }

    fn operation_state<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        Box::pin(async { Err(unsupported()) })
    }

    fn init<'a>(
        &'a self,
        _path: &'a Path,
        _init: &'a InitOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        Box::pin(async { Err(unsupported()) })
    }
}

/// The read model's status, with the ignored directories listed by real git (as the CLI engine
/// does it), so the worktree watch skips what the fixture ignores.
struct GitIgnoredStatus {
    inner: Arc<dyn StatusPort>,
    git: std::ffi::OsString,
    env: std::collections::BTreeMap<String, String>,
}

impl StatusPort for GitIgnoredStatus {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        self.inner.status(repo, status, opts)
    }

    fn ignored_directories<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let root = repo.worktree.as_ref().map(|w| PathBuf::from(w.as_str()));
        let run = gitaverse_git_fixtures::run_git_ok(
            &self.git,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--ignored=matching",
                "--untracked-files=normal",
                "--no-renames",
                "--ignore-submodules=all",
            ],
            &gitaverse_git_fixtures::GitRunOptions {
                cwd: root.as_deref(),
                ..gitaverse_git_fixtures::GitRunOptions::new(&self.env)
            },
        );
        let r = run
            .map(|run| {
                run.stdout
                    .split(|b| *b == 0)
                    .filter_map(|e| e.strip_prefix(b"!! "))
                    .filter(|e| e.last() == Some(&b'/'))
                    .map(|e| String::from_utf8_lossy(e).into_owned())
                    .collect()
            })
            .map_err(|_| unsupported());
        Box::pin(std::future::ready(r))
    }
}

/// Engine: real-git discovery composed in front of the in-memory read model of the fixture.
struct Factory {
    discovery: Arc<GitDiscovery>,
    model: Arc<InMemoryReadModel>,
    extra: PartialEngine,
}

impl EngineFactory for Factory {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.discovery.discover(path, opts)
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        let base = PartialEngine::from(GitEngine::from(self.model.engine()));
        let status = base.status.clone().map(|inner| {
            Arc::new(GitIgnoredStatus {
                inner,
                git: self.discovery.git.clone(),
                env: self.discovery.env.clone(),
            }) as Arc<dyn StatusPort>
        });
        let discovery = PartialEngine {
            discovery: Some(Arc::clone(&self.discovery) as Arc<dyn RepositoryDiscoveryPort>),
            status,
            ..PartialEngine::default()
        };
        let r = create_composite_engine(
            &[self.extra.clone(), discovery, base],
            default_capabilities(),
        );
        Box::pin(std::future::ready(r))
    }
}

fn factory_for(repo: &Repo, extra: PartialEngine) -> Factory {
    // Read-only, as the CLI engine runs its reads: a `git status` that refreshes the index
    // would have the watcher report an index change nobody made.
    let mut env = repo.env().clone();
    env.insert("GIT_OPTIONAL_LOCKS".to_owned(), "0".to_owned());
    let snapshot: FixtureSnapshot =
        serde_json::from_value(serde_json::to_value(repo.snapshot().unwrap()).unwrap()).unwrap();
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let data = scenario_from_snapshot(
        &snapshot,
        &SnapshotLocation {
            path: text(repo.path()),
            git_dir: text(repo.git_dir()),
            common_dir: text(repo.common_dir()),
        },
        FromSnapshotOptions {
            id: Some(ID.to_owned()),
            ..FromSnapshotOptions::default()
        },
    );
    Factory {
        discovery: Arc::new(GitDiscovery {
            git: repo.git_executable().to_owned(),
            env,
        }),
        model: Arc::new(InMemoryReadModel::new(&data)),
        extra,
    }
}

/// The real watcher, recording every batch it delivers and counting git-dir watches.
struct RecordingWatcher {
    inner: OsFileWatcher,
    batches: Arc<Mutex<Vec<PathBuf>>>,
    git_dir_watches: AtomicUsize,
    /// Worktree watches that finished starting (they start after `open` returns).
    worktree_watches: Arc<AtomicUsize>,
    /// A batch reported lost events (or directories left unwatched past the limit).
    overflowed: Arc<AtomicBool>,
}

impl RecordingWatcher {
    fn new() -> Arc<Self> {
        Self::with_options(OsFileWatcherOptions::default())
    }

    fn with_options(options: OsFileWatcherOptions) -> Arc<Self> {
        Arc::new(Self {
            inner: OsFileWatcher::with_options(options),
            batches: Arc::default(),
            git_dir_watches: AtomicUsize::new(0),
            worktree_watches: Arc::default(),
            overflowed: Arc::default(),
        })
    }

    fn wrap(&self, callback: WatchCallback) -> WatchCallback {
        let batches = Arc::clone(&self.batches);
        let overflowed = Arc::clone(&self.overflowed);
        Box::new(move |batch: WatchBatch| {
            batches.lock().unwrap().extend(batch.paths.iter().cloned());
            if batch.overflow {
                overflowed.store(true, Ordering::SeqCst);
            }
            callback(batch);
        })
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.batches.lock().unwrap().clone()
    }

    fn reset(&self) {
        self.batches.lock().unwrap().clear();
    }

    /// The recorded paths as `session` classifies them: (area, ref).
    fn notified(&self, session: &RepositorySession) -> Vec<(ChangeArea, Option<String>)> {
        let classifier = PathClassifier::new(&session.info);
        self.batches
            .lock()
            .unwrap()
            .iter()
            .filter_map(|p| classifier.classify(&p.to_string_lossy()))
            .map(|c| (c.area, c.ref_name.map(RefName::into_string)))
            .collect()
    }
}

impl FileWatcherPort for RecordingWatcher {
    fn watch_git_dir<'a>(
        &'a self,
        git_dir: &'a Path,
        common_dir: &'a Path,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        self.git_dir_watches.fetch_add(1, Ordering::SeqCst);
        let callback = self.wrap(callback);
        self.inner
            .watch_git_dir(git_dir, common_dir, callback, opts)
    }

    fn watch_worktree<'a>(
        &'a self,
        root: &'a Path,
        watch: &'a WatchWorktreeOptions,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        let callback = self.wrap(callback);
        let started = Arc::clone(&self.worktree_watches);
        Box::pin(async move {
            let r = self.inner.watch_worktree(root, watch, callback, opts).await;
            if r.is_ok() {
                started.fetch_add(1, Ordering::SeqCst);
            }
            r
        })
    }

    fn backend(&self) -> WatcherBackend {
        self.inner.backend()
    }
}

struct Stack {
    registry: Arc<RepositoryRegistry>,
    watcher: Arc<RecordingWatcher>,
    logger: RecordingLogger,
    stop: CancellationToken,
}

fn make_registry(ex: &LocalExecutor<'_>, repo: &Repo, extra: PartialEngine) -> Stack {
    make_registry_with(ex, repo, extra, RecordingWatcher::new())
}

fn make_registry_with(
    ex: &LocalExecutor<'_>,
    repo: &Repo,
    extra: PartialEngine,
    watcher: Arc<RecordingWatcher>,
) -> Stack {
    let logger = RecordingLogger::with_level(LogLevel::Warn);
    let clock = Arc::new(RealClock::new());
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::new(factory_for(repo, extra)),
        watcher: Arc::clone(&watcher) as Arc<dyn FileWatcherPort>,
        fs: Arc::new(RealFileSystem),
        clock: Arc::clone(&clock) as Arc<_>,
        metrics: Arc::new(NoopMetrics),
        governor: Arc::new(ResourceGovernor::new(
            ResourceGovernorOptions {
                total_bytes: 16 * 1024 * 1024,
                max_cat_file_processes: 4,
                background_after: Duration::from_secs(60),
            },
            clock,
        )),
        refresh: gitaverse_app_session::RefreshSchedulerOptions {
            min_wait: Duration::from_millis(50),
            max_wait: Duration::from_millis(500),
            idle_refresh_index: Some(Duration::ZERO),
            ..gitaverse_app_session::RefreshSchedulerOptions::default()
        },
    }));
    let stop = CancellationToken::new();
    let runner = Arc::clone(&registry);
    let token = stop.clone();
    ex.spawn(async move { runner.run(token).await }).detach();
    Stack {
        registry,
        watcher,
        logger,
        stop,
    }
}

/// Recorded `repo.changed` payloads.
type Events = Arc<Mutex<Vec<(Vec<ChangeArea>, Generations, RefreshCause)>>>;

/// Records the `repo.changed` events of a session.
struct Rec {
    events: Events,
    _sub: Release,
}

impl Rec {
    fn of(session: &RepositorySession) -> Self {
        let events: Events = Arc::default();
        let e = Arc::clone(&events);
        let sub = session.events.on(move |ev| {
            if let RepoEvent::Changed(c) = ev {
                e.lock()
                    .unwrap()
                    .push((c.areas.clone(), c.generations, c.cause));
            }
        });
        Self { events, _sub: sub }
    }

    fn areas(&self) -> BTreeSet<ChangeArea> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(a, _, _)| a.iter().copied())
            .collect()
    }

    fn reset(&self) {
        self.events.lock().unwrap().clear();
    }
}

/// Opens `path` and waits until its worktree watch is up and the catch-up worktree refresh
/// that follows it was emitted, so tests see only the changes they make.
async fn open_ok(t: &Stack, path: &Path) -> Arc<RepositorySession> {
    let before = t.watcher.worktree_watches.load(Ordering::SeqCst);
    let session = t
        .registry
        .open(path, OpenOptions::default(), &CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("open failed: {:?} {}", e.code(), e.message().fallback));
    wait_for(
        || t.watcher.worktree_watches.load(Ordering::SeqCst) > before,
        "worktree watch",
    )
    .await;
    settle(&session).await;
    session
}

async fn wait_for(pred: impl FnMut() -> bool, message: &str) {
    eventually(
        pred,
        EventuallyOptions {
            timeout: Duration::from_secs(10),
            interval: Duration::from_millis(20),
            message: Some(message.to_owned()),
            clock: None,
        },
    )
    .await;
}

fn run(body: impl AsyncFnOnce(&LocalExecutor<'static>)) {
    let ex: &'static LocalExecutor<'static> = Box::leak(Box::new(LocalExecutor::new()));
    smol::block_on(ex.run(body(ex)));
}

fn quiet(session: &RepositorySession) -> bool {
    let stats = session.refresh.stats();
    stats.pending.is_empty() && !stats.writing
}

/// Waits until no change waits for the debounce, then until the refreshes already queued
/// emitted their `repo.changed`: the debounce timer empties `pending` when it queues the
/// refresh, before that refresh ran. An empty forced refresh runs after the queued ones.
async fn settle(session: &RepositorySession) {
    wait_for(|| quiet(session), "quiet").await;
    session
        .refresh
        .force_refresh(&[], RefreshCause::Manual)
        .await;
}

#[test]
fn a_file_edit_produces_repo_changed_with_worktree() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
        .build()
        .unwrap();
    run(async |ex| {
        let t = make_registry(ex, &repo, PartialEngine::default());
        let session = open_ok(&t, repo.path()).await;
        let rec = Rec::of(&session);
        repo.write_file("README.md", "hello world\n").unwrap();
        repo.write_file("dir with spaces/ünïcödé.txt", "x\n")
            .unwrap();
        wait_for(
            || rec.areas().contains(&ChangeArea::Worktree),
            "worktree change",
        )
        .await;
        assert_eq!(rec.areas(), BTreeSet::from([ChangeArea::Worktree]));
        assert!(
            rec.events
                .lock()
                .unwrap()
                .iter()
                .all(|(_, _, cause)| *cause == RefreshCause::Watcher)
        );
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}

#[test]
fn a_commit_by_an_external_git_produces_head_refs_and_index() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .build()
        .unwrap();
    run(async |ex| {
        let t = make_registry(ex, &repo, PartialEngine::default());
        let session = open_ok(&t, repo.path()).await;
        let rec = Rec::of(&session);
        repo.write_file("a.txt", "b\n").unwrap();
        repo.git(&["add", "a.txt"]).unwrap();
        wait_for(
            || {
                let areas = rec.areas();
                areas.contains(&ChangeArea::Worktree) && areas.contains(&ChangeArea::Index)
            },
            "edit and staged change",
        )
        .await;
        // Let the edit and the staging settle before the commit, then look at the commit alone.
        settle(&session).await;
        rec.reset();
        t.watcher.reset();
        with_external_git(&repo, |git| git(&["commit", "-q", "-m", "external"])).unwrap();
        let wanted = [ChangeArea::Head, ChangeArea::Refs, ChangeArea::Index];
        wait_for(
            || wanted.iter().all(|a| rec.areas().contains(a)),
            "commit areas",
        )
        .await;
        assert_eq!(rec.areas(), BTreeSet::from(wanted));
        assert!(
            t.watcher
                .notified(&session)
                .iter()
                .any(|(_, r)| r.as_deref() == Some("refs/heads/main"))
        );
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}

#[test]
fn creating_a_branch_produces_refs_with_the_ref_name() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .build()
        .unwrap();
    run(async |ex| {
        let t = make_registry(ex, &repo, PartialEngine::default());
        let session = open_ok(&t, repo.path()).await;
        let rec = Rec::of(&session);
        repo.git(&["branch", "new-thing"]).unwrap();
        wait_for(|| rec.areas().contains(&ChangeArea::Refs), "refs change").await;
        assert_eq!(rec.areas(), BTreeSet::from([ChangeArea::Refs]));
        assert!(
            t.watcher
                .notified(&session)
                .contains(&(ChangeArea::Refs, Some("refs/heads/new-thing".to_owned())))
        );
        // A nested name creates a directory first; the change is still seen as refs.
        settle(&session).await;
        rec.reset();
        repo.git(&["branch", "feature/nested-ünï"]).unwrap();
        wait_for(
            || rec.areas().contains(&ChangeArea::Refs),
            "nested refs change",
        )
        .await;
        assert_eq!(rec.areas(), BTreeSet::from([ChangeArea::Refs]));
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}

#[test]
fn a_stash_produces_stash_and_refs() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .build()
        .unwrap();
    run(async |ex| {
        let t = make_registry(ex, &repo, PartialEngine::default());
        let session = open_ok(&t, repo.path()).await;
        let rec = Rec::of(&session);
        repo.write_file("a.txt", "dirty\n").unwrap();
        wait_for(|| rec.areas().contains(&ChangeArea::Worktree), "dirty").await;
        settle(&session).await;
        rec.reset();
        t.watcher.reset();
        with_external_git(&repo, |git| git(&["stash", "push", "-q", "-m", "wip"])).unwrap();
        wait_for(
            || rec.areas().contains(&ChangeArea::Stash) && rec.areas().contains(&ChangeArea::Refs),
            "stash areas",
        )
        .await;
        assert!(
            t.watcher
                .notified(&session)
                .contains(&(ChangeArea::Stash, Some("refs/stash".to_owned())))
        );
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}

#[test]
fn two_worktrees_share_one_git_dir_watch_and_both_sessions_receive_events() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .worktree(
            "wt-1",
            WorktreeOptions {
                branch: Some("side".to_owned()),
                detach: false,
            },
        )
        .build()
        .unwrap();
    run(async |ex| {
        let t = make_registry(ex, &repo, PartialEngine::default());
        let snapshot = repo.snapshot().unwrap();
        let linked = snapshot
            .worktrees
            .iter()
            .find(|w| w.branch.as_deref() == Some("refs/heads/side"))
            .expect("the linked worktree")
            .path
            .clone();
        let main = open_ok(&t, repo.path()).await;
        let wt = open_ok(&t, Path::new(&linked)).await;
        assert_ne!(wt.id, main.id);
        assert_eq!(t.watcher.git_dir_watches.load(Ordering::SeqCst), 1);
        let groups: Vec<String> = t
            .registry
            .list()
            .into_iter()
            .map(|s| s.worktree_group)
            .collect();
        assert_eq!(
            groups,
            [
                main.info.common_dir.to_string(),
                main.info.common_dir.to_string()
            ]
        );
        let rec_main = Rec::of(&main);
        let rec_wt = Rec::of(&wt);
        repo.git(&["tag", "v1"]).unwrap();
        wait_for(
            || {
                rec_main.areas().contains(&ChangeArea::Refs)
                    && rec_wt.areas().contains(&ChangeArea::Refs)
            },
            "shared tag",
        )
        .await;
        // A commit in the linked worktree moves its HEAD's branch: head for it, refs for both.
        with_external_git(&repo, |git| {
            git(&[
                "-C",
                &linked,
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "in worktree",
            ])
        })
        .unwrap();
        wait_for(
            || rec_wt.areas().contains(&ChangeArea::Head),
            "linked worktree head",
        )
        .await;
        // Closing one keeps the shared watch for the other.
        t.registry.close(&main.id, &CallOptions::default()).await;
        settle(&wt).await;
        rec_wt.reset();
        repo.git(&["branch", "after-close"]).unwrap();
        wait_for(
            || rec_wt.areas().contains(&ChangeArea::Refs),
            "still watched",
        )
        .await;
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}

#[test]
fn chaos_external_commits_checkouts_and_gc_while_the_session_refreshes() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .branch("other", BranchOptions::default())
        .build()
        .unwrap();
    run(async |ex| {
        let t = make_registry(ex, &repo, PartialEngine::default());
        let _log = t.logger.install();
        let session = open_ok(&t, repo.path()).await;
        let rec = Rec::of(&session);
        let failures: Arc<Mutex<Vec<AppError>>> = Arc::default();
        let f = Arc::clone(&failures);
        let _failed = session.events.on(move |e| {
            if let RepoEvent::RefreshFailed { error } = e {
                f.lock().unwrap().push(error.clone());
            }
        });
        let done = Arc::new(AtomicBool::new(false));
        // The external git runs on its own thread so the session keeps refreshing meanwhile.
        let path = repo.path().to_path_buf();
        let git = repo.git_executable().to_owned();
        let env_vars = repo.env().clone();
        let finished = Arc::clone(&done);
        let external = std::thread::spawn(move || {
            let run = |args: &[&str]| {
                let r = gitaverse_git_fixtures::run_git(
                    &git,
                    args,
                    &gitaverse_git_fixtures::GitRunOptions {
                        cwd: Some(&path),
                        ..gitaverse_git_fixtures::GitRunOptions::new(&env_vars)
                    },
                )
                .unwrap();
                assert_eq!(r.code, 0, "git {args:?}: {}", r.stderr);
            };
            for i in 0..6 {
                std::fs::write(path.join("a.txt"), format!("v{i}\n")).unwrap();
                run(&["commit", "-q", "-am", &format!("c{i}")]);
                run(&["checkout", "-q", if i % 2 == 0 { "other" } else { "main" }]);
                if i == 3 {
                    run(&["gc", "-q", "--prune=now"]);
                }
            }
            finished.store(true, Ordering::SeqCst);
        });
        let mut reads = 0;
        while !done.load(Ordering::SeqCst) {
            session
                .refresh
                .force_refresh(&[ChangeArea::Refs, ChangeArea::Index], RefreshCause::Manual)
                .await;
            let s = &session;
            let r = session
                .caches
                .load_status(gitaverse_domain::UntrackedMode::All, || async move {
                    s.lock
                        .worktree_read(
                            |signal| async move {
                                s.engine
                                    .status
                                    .status(
                                        &s.info,
                                        &StatusOptions {
                                            untracked: gitaverse_domain::UntrackedMode::All,
                                            ignored: false,
                                            paths: Vec::new(),
                                        },
                                        &CallOptions::with_cancel(signal),
                                    )
                                    .await
                            },
                            &CallOptions::default(),
                        )
                        .await
                })
                .await;
            assert!(r.is_ok());
            reads += 1;
            smol::Timer::after(Duration::from_millis(5)).await;
        }
        external.join().unwrap();
        assert!(reads > 0);
        wait_for(|| quiet(&session), "quiescence").await;
        // Generations only ever grow, and the last event reports the current ones.
        let events = rec.events.lock().unwrap().clone();
        for pair in events.windows(2) {
            for a in gitaverse_domain::CHANGE_AREAS {
                assert!(pair[1].1.get(a) >= pair[0].1.get(a));
            }
        }
        wait_for(
            || {
                rec.events.lock().unwrap().last().map(|e| e.1)
                    == Some(session.generations.current())
            },
            "last event is current",
        )
        .await;
        assert!(failures.lock().unwrap().is_empty());
        assert_eq!(
            t.logger.messages(Some(LogLevel::Error)),
            Vec::<String>::new()
        );
        assert_eq!(session.lock.state(), RepoLockState::default());
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}

/// A `MaintenancePort` over real git and the real file system.
struct RealMaintenance {
    repo_git_dir: PathBuf,
    git: std::ffi::OsString,
    env: std::collections::BTreeMap<String, String>,
    cwd: PathBuf,
}

impl RealMaintenance {
    fn present(&self) -> bool {
        let info = self.repo_git_dir.join("objects").join("info");
        info.join("commit-graph").exists() || info.join("commit-graphs").exists()
    }
}

impl MaintenancePort for RealMaintenance {
    fn write_commit_graph<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        write: &'a CommitGraphWriteOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let mut args = vec!["commit-graph", "write", "--reachable"];
        if write.changed_paths {
            args.push("--changed-paths");
        }
        let r = gitaverse_git_fixtures::run_git(
            &self.git,
            &args,
            &gitaverse_git_fixtures::GitRunOptions {
                cwd: Some(&self.cwd),
                ..gitaverse_git_fixtures::GitRunOptions::new(&self.env)
            },
        );
        let r = match r {
            Ok(run) if run.code == 0 => Ok(()),
            Ok(run) => Err(AppError::new(
                ErrorCode::GitFailed,
                Message::new("g", run.stderr),
            )),
            Err(e) => Err(e),
        };
        Box::pin(std::future::ready(r))
    }

    fn has_commit_graph<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommitGraphInfo>> {
        let present = self.present();
        Box::pin(std::future::ready(Ok(CommitGraphInfo {
            present,
            changed_paths: present,
        })))
    }

    fn gc<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _gc: &'a GcOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[test]
fn writes_a_commit_graph_through_the_maintenance_port_and_then_reports_it_present() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .commit("b", CommitOptions::with_files([("b.txt", "b\n")]))
        .build()
        .unwrap();
    let maintenance = Arc::new(RealMaintenance {
        repo_git_dir: repo.git_dir().to_path_buf(),
        git: repo.git_executable().to_owned(),
        env: repo.env().clone(),
        cwd: repo.path().to_path_buf(),
    });
    let extra = PartialEngine {
        maintenance: Some(Arc::clone(&maintenance) as Arc<dyn MaintenancePort>),
        ..PartialEngine::default()
    };
    run(async |ex| {
        let t = make_registry(ex, &repo, extra);
        let session = open_ok(&t, repo.path()).await;
        let changed: Arc<Mutex<Vec<Vec<ChangeArea>>>> = Arc::default();
        let c = Arc::clone(&changed);
        let _sub = session.events.on(move |e| {
            if let RepoEvent::Changed(e) = e {
                c.lock().unwrap().push(e.areas.clone());
            }
        });
        let m = CommitGraphMaintenance::with_tasks(BackgroundTasks::new());
        assert_eq!(
            m.ensure(&*session, &CallOptions::default()).await.unwrap(),
            CommitGraphState::Scheduled
        );
        m.when_idle().await;
        assert!(maintenance.present());
        assert_eq!(
            m.ensure(&*session, &CallOptions::default()).await.unwrap(),
            CommitGraphState::Present
        );
        wait_for(
            || {
                changed
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|a| a.contains(&ChangeArea::Objects))
            },
            "objects refreshed",
        )
        .await;
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}

#[test]
fn the_worktree_watch_skips_directories_git_ignores() {
    let env = IsolatedGitEnv::new();
    let mut repo = RepoFixture::in_env(&env)
        .commit(
            "a",
            CommitOptions::with_files([(".gitignore", "target/\n"), ("src/a.txt", "a\n")]),
        )
        .build()
        .unwrap();
    // Far more directories under the ignored tree than the watcher may watch: watching them
    // would report an overflow batch.
    for i in 0..64 {
        std::fs::create_dir_all(repo.path().join(format!("target/debug/d{i}/deps"))).unwrap();
    }
    let watcher = RecordingWatcher::with_options(OsFileWatcherOptions {
        max_watched_dirs: 16,
        ..OsFileWatcherOptions::default()
    });
    run(async |ex| {
        let t = make_registry_with(ex, &repo, PartialEngine::default(), watcher);
        let session = open_ok(&t, repo.path()).await;
        let rec = Rec::of(&session);
        t.watcher.reset();
        // An existing ignored directory, and a new one inside the ignored tree.
        repo.write_file("target/debug/d3/deps/out.o", "o").unwrap();
        repo.write_file("target/debug/new/deeper/y.o", "y").unwrap();
        repo.write_file("src/b.txt", "b\n").unwrap();
        wait_for(
            || {
                rec.areas().contains(&ChangeArea::Worktree)
                    && t.watcher.paths().iter().any(|p| p.ends_with("src/b.txt"))
            },
            "worktree change",
        )
        .await;
        let target = repo.path().join("target");
        let paths = t.watcher.paths();
        assert!(paths.iter().all(|p| !p.starts_with(&target)), "{paths:?}");
        assert!(!t.watcher.overflowed.load(Ordering::SeqCst));
        t.registry.dispose().await;
        t.stop.cancel();
    });
    repo.dispose().unwrap();
}
