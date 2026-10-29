//! Port of `session/repository-registry.test.ts`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use futures_lite::future::yield_now;
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{Deferred, LogLevel, Resolver};
use gitaverse_ports::{WatchCallback, WatchWorktreeOptions, WatcherBackend};
use gitaverse_testing::read_model::InMemoryReadModel;
use gitaverse_testing::{
    FakeClock, FakeFileWatcher, FakeMetrics, InMemoryFileSystem, InMemoryFileSystemOptions,
    RecordingLogger, WatchKind,
};
use smol::LocalExecutor;
use tracing::subscriber::DefaultGuard;

use super::*;
use crate::refresh_scheduler::RefreshChange;
use crate::resource_governor::ResourceGovernorOptions;
use crate::session_types::{RefreshCause, RepoEvent};
use crate::test_harness::{
    CountingDisposer, InfoOptions, engine_of, make_info, ms, run_local, scenario, seed_git_dir,
    settle,
};

type Recorded = Arc<Mutex<Vec<(Vec<ChangeArea>, RefreshCause)>>>;

fn main_info() -> RepositoryInfo {
    make_info(&InfoOptions::default())
}

fn wt_info() -> RepositoryInfo {
    make_info(&InfoOptions {
        root: Some("/wt/a"),
        git_dir: Some("/repo/.git/worktrees/a"),
        common_dir: Some("/repo/.git"),
        ..InfoOptions::default()
    })
}

fn spaced_info() -> RepositoryInfo {
    make_info(&InfoOptions {
        root: Some("/wt/my tree"),
        git_dir: Some("/repo/.git/worktrees/my tree"),
        common_dir: Some("/repo/.git"),
        ..InfoOptions::default()
    })
}

fn other_info() -> RepositoryInfo {
    make_info(&InfoOptions {
        id: Some("other"),
        root: Some("/other"),
        ..InfoOptions::default()
    })
}

/// Separate repositories whose engine reports the same id (and the same git dir name).
fn twins() -> Vec<RepositoryInfo> {
    ["/twin1", "/twin2", "/twin3"]
        .into_iter()
        .map(|root| {
            make_info(&InfoOptions {
                id: Some("twin"),
                root: Some(root),
                ..InfoOptions::default()
            })
        })
        .collect()
}

fn lock_of<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap()
}

#[derive(Default)]
struct Factory {
    infos: Vec<RepositoryInfo>,
    model: Option<Arc<InMemoryReadModel>>,
    engines: Mutex<Vec<Arc<CountingDisposer>>>,
    /// Creates wait while this is set.
    gate: Mutex<Option<Arc<AtomicBool>>>,
    discover_failure: Mutex<Option<AppError>>,
    create_failure: Mutex<Option<AppError>>,
    discover_calls: AtomicUsize,
    create_calls: AtomicUsize,
}

impl EngineFactory for Factory {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        self.discover_calls.fetch_add(1, Ordering::SeqCst);
        let r = if let Some(e) = lock_of(&self.discover_failure).clone() {
            Err(e)
        } else {
            let path = path.to_string_lossy();
            self.infos
                .iter()
                .find(|i| {
                    i.worktree
                        .as_ref()
                        .is_some_and(|w| path == w.as_str() || path.starts_with(&format!("{w}/")))
                })
                .cloned()
                .ok_or_else(|| AppError::new(ErrorCode::NotARepository, Message::new("n", "no")))
        };
        Box::pin(std::future::ready(r))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GitEngine>> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let gate = lock_of(&self.gate).clone();
            if let Some(gate) = gate {
                while gate.load(Ordering::SeqCst) {
                    yield_now().await;
                }
            }
            if let Some(e) = lock_of(&self.create_failure).clone() {
                return Err(e);
            }
            let model = self.model.as_ref().unwrap();
            let (engine, disposer) = engine_of(model);
            lock_of(&self.engines).push(disposer);
            Ok(engine)
        })
    }
}

/// A watcher whose next git-dir watch waits for a gate (TS `gateWatch`).
struct GatedWatcher {
    inner: Arc<FakeFileWatcher>,
    gate: Mutex<Option<Deferred<()>>>,
    started: Mutex<Option<Resolver<()>>>,
}

impl FileWatcherPort for GatedWatcher {
    fn watch_git_dir<'a>(
        &'a self,
        git_dir: &'a Path,
        common_dir: &'a Path,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        Box::pin(async move {
            if let Some(started) = lock_of(&self.started).take() {
                started.resolve(());
            }
            let gate = lock_of(&self.gate).take();
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            self.inner
                .watch_git_dir(git_dir, common_dir, callback, opts)
                .await
        })
    }

    fn watch_worktree<'a>(
        &'a self,
        root: &'a Path,
        watch: &'a WatchWorktreeOptions,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        self.inner.watch_worktree(root, watch, callback, opts)
    }

    fn backend(&self) -> WatcherBackend {
        self.inner.backend()
    }
}

struct Setup {
    clock: FakeClock,
    watcher: Arc<FakeFileWatcher>,
    gated: Arc<GatedWatcher>,
    logger: RecordingLogger,
    metrics: Arc<FakeMetrics>,
    governor: Arc<ResourceGovernor>,
    registry: Arc<RepositoryRegistry>,
    factory: Arc<Factory>,
    registry_events: Arc<Mutex<Vec<String>>>,
    _subscriptions: Vec<Release>,
    _log: DefaultGuard,
}

fn setup(ex: &'static LocalExecutor<'static>, min_wait: Option<u64>) -> Setup {
    let clock = FakeClock::new();
    let fs = Arc::new(InMemoryFileSystem::with_options(
        InMemoryFileSystemOptions {
            windows: false,
            clock: Some(Arc::new(clock.clone())),
        },
    ));
    seed_git_dir(&fs, "/repo/.git");
    seed_git_dir(&fs, "/repo/.git/worktrees/a");
    seed_git_dir(&fs, "/other/.git");
    let watcher = Arc::new(FakeFileWatcher::new());
    let gated = Arc::new(GatedWatcher {
        inner: Arc::clone(&watcher),
        gate: Mutex::new(None),
        started: Mutex::new(None),
    });
    let logger = RecordingLogger::new();
    let log = logger.install();
    let metrics = Arc::new(FakeMetrics::new());
    let governor = Arc::new(ResourceGovernor::new(
        ResourceGovernorOptions {
            total_bytes: 1_000_000,
            max_cat_file_processes: 4,
            background_after: ms(60_000),
        },
        Arc::new(clock.clone()),
    ));
    let mut infos = vec![main_info(), wt_info(), spaced_info(), other_info()];
    infos.extend(twins());
    let factory = Arc::new(Factory {
        infos,
        model: Some(Arc::new(InMemoryReadModel::new(&scenario()))),
        ..Factory::default()
    });
    let mut refresh = RefreshSchedulerOptions {
        idle_refresh_index: Some(Duration::ZERO),
        ..RefreshSchedulerOptions::default()
    };
    if let Some(min) = min_wait {
        refresh.min_wait = ms(min);
    }
    let registry = Arc::new(RepositoryRegistry::new(RepositoryRegistryDeps {
        engine_factory: Arc::clone(&factory) as Arc<dyn EngineFactory>,
        watcher: Arc::clone(&gated) as Arc<dyn FileWatcherPort>,
        fs: fs as Arc<dyn FileSystemPort>,
        clock: Arc::new(clock.clone()),
        metrics: Arc::clone(&metrics) as Arc<dyn Metrics>,
        governor: Arc::clone(&governor),
        refresh,
    }));
    let registry_events: Arc<Mutex<Vec<String>>> = Arc::default();
    let recorded = Arc::clone(&registry_events);
    let subscription = registry.events.on(move |e| {
        lock_of(&recorded).push(match e {
            RegistryEvent::Opened { summary } => format!("opened:{}", summary.id),
            RegistryEvent::Closed { id } => format!("closed:{id}"),
        });
    });
    let runner = Arc::clone(&registry);
    ex.spawn(async move { runner.run(CancellationToken::new()).await })
        .detach();
    Setup {
        clock,
        watcher,
        gated,
        logger,
        metrics,
        governor,
        registry,
        factory,
        registry_events,
        _subscriptions: vec![subscription],
        _log: log,
    }
}

impl Setup {
    async fn open(&self, path: &str) -> Arc<RepositorySession> {
        self.registry
            .open(
                Path::new(path),
                OpenOptions::default(),
                &CallOptions::default(),
            )
            .await
            .unwrap_or_else(|e| panic!("open failed: {:?}", e.code()))
    }

    fn spawn_open(
        &self,
        ex: &'static LocalExecutor<'static>,
        path: &str,
        opts: CallOptions,
    ) -> smol::Task<Result<Arc<RepositorySession>>> {
        let registry = Arc::clone(&self.registry);
        let path = path.to_owned();
        ex.spawn(async move {
            registry
                .open(Path::new(&path), OpenOptions::default(), &opts)
                .await
        })
    }

    /// Holds creates until the returned closure runs (TS `gateCreate`).
    fn gate_create(&self) -> Arc<AtomicBool> {
        let gate = Arc::new(AtomicBool::new(true));
        *lock_of(&self.factory.gate) = Some(Arc::clone(&gate));
        gate
    }

    /// Holds the next git-dir watch start; returns (started, release).
    fn gate_watch(&self) -> (Deferred<()>, Resolver<()>) {
        let (open, gate) = deferred::<()>();
        let (started_tx, started) = deferred::<()>();
        *lock_of(&self.gated.gate) = Some(gate);
        *lock_of(&self.gated.started) = Some(started_tx);
        (started, open)
    }

    fn engines(&self) -> Vec<usize> {
        lock_of(&self.factory.engines)
            .iter()
            .map(|e| e.count())
            .collect()
    }

    fn events(&self) -> Vec<String> {
        lock_of(&self.registry_events).clone()
    }

    fn kinds(&self) -> Vec<WatchKind> {
        self.watcher.watches().into_iter().map(|w| w.kind).collect()
    }

    fn count_of(&self, kind: WatchKind) -> usize {
        self.kinds().into_iter().filter(|k| *k == kind).count()
    }

    async fn advance(&self, n: u64) {
        self.clock.advance_and_settle(ms(n)).await;
    }

    async fn settle(&self) {
        settle(&self.clock).await;
    }
}

fn release_gate(gate: &AtomicBool) {
    gate.store(false, Ordering::SeqCst);
}

fn summary(id: &str) -> RepoSummary {
    RepoSummary {
        id: RepoId::parse(id).unwrap(),
        path: "/repo".to_owned(),
        git_dir: "/repo/.git".to_owned(),
        common_dir: "/repo/.git".to_owned(),
        worktree_group: "/repo/.git".to_owned(),
        is_bare: false,
        is_linked_worktree: false,
        visibility: SessionVisibility::Visible,
        watching: true,
    }
}

fn id(s: &str) -> RepoId {
    RepoId::parse(s).unwrap()
}

#[test]
fn opens_a_repository_into_a_started_watched_session() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let s = t.open("/repo").await;
        assert_eq!(s.id, id("scenario-repo"));
        assert_eq!(s.info, main_info());
        assert_eq!(s.visibility(), SessionVisibility::Visible);
        assert!(Arc::ptr_eq(&t.registry.get(&s.id).unwrap(), &s));
        assert_eq!(t.registry.list(), [summary("scenario-repo")]);
        assert_eq!(t.events(), ["opened:scenario-repo"]);
        assert_eq!(t.metrics.counter_value("session.opened", &[]), 1);
        // Open returns once the git-dir watch is up; the worktree watch follows.
        assert_eq!(t.kinds(), [WatchKind::GitDir]);
        t.settle().await;
        assert_eq!(t.kinds(), [WatchKind::GitDir, WatchKind::Worktree]);
        assert_eq!(
            serde_json::to_value(summary("x")).unwrap()["worktreeGroup"],
            "/repo/.git"
        );
        assert!(format!("{:?} {s:?}", t.registry).contains("RepositoryRegistry"));
    });
}

#[test]
fn delivers_watcher_changes_to_the_session_as_repo_changed() {
    run_local(|ex| async move {
        let t = setup(ex, Some(20));
        let s = t.open("/repo").await;
        t.settle().await;
        let changed: Recorded = Arc::default();
        let c = Arc::clone(&changed);
        let _sub = s.events.on(move |e| {
            if let RepoEvent::Changed(e) = e {
                lock_of(&c).push((e.areas.clone(), e.cause));
            }
        });
        t.watcher
            .emit_git_dir(&["/repo/.git/refs/heads/feature"], false);
        t.watcher.emit_worktree(&["/repo/src/a.ts"], false);
        t.advance(20).await;
        t.advance(0).await;
        assert_eq!(
            *lock_of(&changed),
            [(
                vec![ChangeArea::Refs, ChangeArea::Worktree],
                RefreshCause::Watcher
            )]
        );
    });
}

#[test]
fn returns_the_open_session_for_the_same_worktree_any_path_inside_it() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let a = t.open("/repo").await;
        let b = t.open("/repo/src/deep").await;
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(t.factory.create_calls.load(Ordering::SeqCst), 1);
        assert_eq!(t.registry.list().len(), 1);
    });
}

#[test]
fn concurrent_opens_share_one_creation() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let gate = t.gate_create();
        let opens = [
            t.spawn_open(ex, "/repo", CallOptions::default()),
            t.spawn_open(ex, "/repo", CallOptions::default()),
            t.spawn_open(ex, "/repo/x", CallOptions::default()),
        ];
        t.settle().await;
        release_gate(&gate);
        let mut sessions = Vec::new();
        for o in opens {
            sessions.push(o.await.unwrap());
        }
        assert!(sessions.iter().all(|s| Arc::ptr_eq(s, &sessions[0])));
        assert_eq!(t.factory.create_calls.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn worktrees_of_one_repository_get_distinct_sessions_sharing_one_git_dir_watch() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let main = t.open("/repo").await;
        let wt = t.open("/wt/a").await;
        let spaced = t.open("/wt/my tree").await;
        t.settle().await;
        assert_eq!(main.id, id("scenario-repo"));
        assert_eq!(wt.id, id("scenario-repo~a"));
        assert_eq!(spaced.id, id("scenario-repo~my_tree"));
        assert_eq!(t.count_of(WatchKind::GitDir), 1);
        assert_eq!(t.count_of(WatchKind::Worktree), 3);
        let summaries = t.registry.list();
        assert!(summaries.iter().all(|s| s.worktree_group == "/repo/.git"));
        let linked: Vec<bool> = summaries.iter().map(|s| s.is_linked_worktree).collect();
        assert_eq!(linked, [false, true, true]);
        // Both sessions receive a shared ref change.
        let seen: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let (s1, s2) = (Arc::clone(&seen), Arc::clone(&seen));
        let _a = main.events.on(move |e| {
            if matches!(e, RepoEvent::Changed(_)) {
                lock_of(&s1).push("main");
            }
        });
        let _b = wt.events.on(move |e| {
            if matches!(e, RepoEvent::Changed(_)) {
                lock_of(&s2).push("wt");
            }
        });
        t.watcher.emit_git_dir(&["/repo/.git/refs/tags/v1"], false);
        t.advance(150).await;
        t.advance(0).await;
        let mut seen = lock_of(&seen).clone();
        seen.sort_unstable();
        assert_eq!(seen, ["main", "wt"]);
    });
}

#[test]
fn a_session_id_collision_suffixes_a_counter_when_the_worktree_name_repeats() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        t.open("/repo").await;
        t.open("/wt/a").await;
        // Close the main worktree, reopen: the plain id is free again.
        t.registry
            .close(&id("scenario-repo"), &CallOptions::default())
            .await;
        let again = t.open("/repo").await;
        assert_eq!(again.id, id("scenario-repo"));
    });
}

#[test]
fn repeated_colliding_ids_get_a_counter() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let mut ids = Vec::new();
        for root in ["/twin1", "/twin2", "/twin3"] {
            ids.push(t.open(root).await.id.to_string());
        }
        assert_eq!(ids, ["twin", "twin~.git", "twin~.git~2"]);
    });
}

#[test]
fn different_repositories_are_independent() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        t.open("/repo").await;
        let other = t.open("/other").await;
        assert_eq!(other.id, id("other"));
        assert_eq!(t.count_of(WatchKind::GitDir), 2);
    });
}

#[test]
fn passes_discovery_and_engine_errors_through_without_registering_anything() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let not_repo = t
            .registry
            .open(
                Path::new("/nowhere"),
                OpenOptions::default(),
                &CallOptions::default(),
            )
            .await;
        assert_eq!(not_repo.unwrap_err().code(), ErrorCode::NotARepository);
        *lock_of(&t.factory.create_failure) = Some(AppError::new(
            ErrorCode::GitNotFound,
            Message::new("g", "g"),
        ));
        let no_git = t
            .registry
            .open(
                Path::new("/repo"),
                OpenOptions::default(),
                &CallOptions::default(),
            )
            .await;
        assert_eq!(no_git.unwrap_err().code(), ErrorCode::GitNotFound);
        assert!(t.registry.list().is_empty());
        assert!(t.watcher.watches().is_empty());
        *lock_of(&t.factory.discover_failure) =
            Some(AppError::new(ErrorCode::NotFound, Message::new("n", "n")));
        let missing = t
            .registry
            .open(
                Path::new("/repo"),
                OpenOptions::default(),
                &CallOptions::default(),
            )
            .await;
        assert_eq!(missing.unwrap_err().code(), ErrorCode::NotFound);
    });
}

#[test]
fn close_disposes_the_session_its_engine_watches_and_budget() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let s = t.open("/repo").await;
        t.registry.close(&s.id, &CallOptions::default()).await;
        t.registry.close(&s.id, &CallOptions::default()).await;
        assert!(t.registry.get(&s.id).is_none());
        assert!(t.registry.list().is_empty());
        assert_eq!(t.engines(), [1]);
        assert_eq!(t.watcher.active(), 0);
        assert!(t.governor.stats().sessions.is_empty());
        assert_eq!(t.events(), ["opened:scenario-repo", "closed:scenario-repo"]);
        assert_eq!(t.metrics.counter_value("session.closed", &[]), 1);
        // Disposed sessions ignore visibility changes and emit nothing.
        s.set_visibility(SessionVisibility::Hidden);
        assert_eq!(s.visibility(), SessionVisibility::Visible);
    });
}

#[test]
fn closing_an_unknown_id_is_a_no_op_close_ignores_cancellation() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        t.registry.close(&id("nope"), &CallOptions::default()).await;
        let s = t.open("/repo").await;
        let token = CancellationToken::new();
        token.cancel();
        t.registry
            .close(&s.id, &CallOptions::with_cancel(token))
            .await;
        assert!(t.registry.list().is_empty());
        assert!(
            t.logger
                .messages(Some(LogLevel::Debug))
                .contains(&"close ignores cancellation".to_owned())
        );
    });
}

#[test]
fn disposing_a_session_directly_removes_it_from_the_registry() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let s = t.open("/repo").await;
        s.dispose().await;
        assert!(t.registry.get(&s.id).is_none());
        let again = t.open("/repo").await;
        assert!(!Arc::ptr_eq(&again, &s));
    });
}

#[test]
fn a_watcher_that_cannot_start_leaves_a_usable_unwatched_session() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        t.watcher.fail_next(ErrorCode::Io, Some(WatchKind::GitDir));
        let s = t.open("/repo").await;
        assert!(!t.registry.list()[0].watching);
        assert!(
            t.logger
                .messages(Some(LogLevel::Warn))
                .contains(&"repository watcher unavailable; refresh on demand only".to_owned())
        );
        let seen: Arc<Mutex<Vec<Vec<ChangeArea>>>> = Arc::default();
        let c = Arc::clone(&seen);
        let _sub = s.events.on(move |e| {
            if let RepoEvent::Changed(e) = e {
                lock_of(&c).push(e.areas.clone());
            }
        });
        s.refresh
            .force_refresh(&[ChangeArea::Worktree], RefreshCause::Manual)
            .await;
        assert_eq!(*lock_of(&seen), [vec![ChangeArea::Worktree]]);
        let _ = RefreshChange::area(ChangeArea::Worktree);
    });
}

#[test]
fn opens_with_the_requested_visibility() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let s = t
            .registry
            .open(
                Path::new("/repo"),
                OpenOptions {
                    visibility: Some(SessionVisibility::Hidden),
                },
                &CallOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(s.visibility(), SessionVisibility::Hidden);
        assert_eq!(t.governor.stats().sessions[0].weight, 2);
    });
}

// --- cancellation and disposal ----------------------------------------------------------------

#[test]
fn an_aborted_signal_before_open_returns_cancelled() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let token = CancellationToken::new();
        token.cancel();
        let r = t
            .registry
            .open(
                Path::new("/repo"),
                OpenOptions::default(),
                &CallOptions::with_cancel(token),
            )
            .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert_eq!(t.factory.discover_calls.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn aborting_while_the_engine_is_created_disposes_it_and_registers_nothing() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let gate = t.gate_create();
        let token = CancellationToken::new();
        let p = t.spawn_open(ex, "/repo", CallOptions::with_cancel(token.clone()));
        t.settle().await;
        token.cancel();
        release_gate(&gate);
        assert_eq!(p.await.unwrap_err().code(), ErrorCode::Cancelled);
        t.settle().await;
        assert_eq!(t.engines(), [1]);
        assert!(t.registry.list().is_empty());
        assert_eq!(t.watcher.active(), 0);
    });
}

#[test]
fn a_cancelled_caller_does_not_cancel_the_open_for_the_others() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let gate = t.gate_create();
        let token = CancellationToken::new();
        let p1 = t.spawn_open(ex, "/repo", CallOptions::with_cancel(token.clone()));
        let p2 = t.spawn_open(ex, "/repo", CallOptions::default());
        t.settle().await;
        token.cancel();
        release_gate(&gate);
        assert!(p1.await.is_err());
        assert!(p2.await.is_ok());
        assert_eq!(t.registry.list().len(), 1);
    });
}

#[test]
fn an_open_of_another_path_into_a_creation_cancelled_by_its_own_callers_retries() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let gate = t.gate_create();
        let token = CancellationToken::new();
        let p1 = t.spawn_open(ex, "/repo", CallOptions::with_cancel(token.clone()));
        t.settle().await;
        let p2 = t.spawn_open(ex, "/repo/sub", CallOptions::default());
        t.settle().await;
        token.cancel();
        release_gate(&gate);
        assert!(p1.await.is_err());
        assert!(p2.await.is_ok());
        assert_eq!(t.factory.create_calls.load(Ordering::SeqCst), 2);
    });
}

#[test]
fn dispose_closes_every_session_and_refuses_later_opens() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        t.open("/repo").await;
        t.open("/wt/a").await;
        t.registry.dispose().await;
        t.registry.dispose().await;
        assert!(t.registry.list().is_empty());
        assert_eq!(t.engines(), [1, 1]);
        let r = t
            .registry
            .open(
                Path::new("/repo"),
                OpenOptions::default(),
                &CallOptions::default(),
            )
            .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::PreconditionFailed);
    });
}

#[test]
fn dispose_while_the_watcher_is_starting_releases_the_watch_and_registers_nothing() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let (started, release) = t.gate_watch();
        let p = t.spawn_open(ex, "/repo", CallOptions::default());
        let _ = started.await;
        assert_eq!(t.registry.list().len(), 1);
        let registry = Arc::clone(&t.registry);
        let d = ex.spawn(async move { registry.dispose().await });
        t.settle().await;
        release.resolve(());
        assert_eq!(p.await.unwrap_err().code(), ErrorCode::PreconditionFailed);
        d.await;
        t.settle().await;
        assert!(t.registry.list().is_empty());
        assert_eq!(t.watcher.active(), 0);
        assert_eq!(t.engines(), [1]);
        assert!(t.governor.stats().sessions.is_empty());
        assert_eq!(t.events(), ["closed:scenario-repo"]);
    });
}

#[test]
fn closing_the_session_while_it_is_being_opened_fails_the_open_without_a_retry() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let (started, release) = t.gate_watch();
        let p = t.spawn_open(ex, "/repo", CallOptions::default());
        let _ = started.await;
        t.registry
            .close(&id("scenario-repo"), &CallOptions::default())
            .await;
        release.resolve(());
        assert_eq!(p.await.unwrap_err().code(), ErrorCode::PreconditionFailed);
        t.settle().await;
        assert_eq!(t.factory.create_calls.load(Ordering::SeqCst), 1);
        assert!(t.registry.list().is_empty());
        assert_eq!(t.watcher.active(), 0);
        assert_eq!(t.engines(), [1]);
        // The registry is still usable.
        t.open("/repo").await;
    });
}

#[test]
fn dispose_during_an_open_disposes_the_new_engine() {
    run_local(|ex| async move {
        let t = setup(ex, None);
        let gate = t.gate_create();
        let p = t.spawn_open(ex, "/repo", CallOptions::default());
        t.settle().await;
        let registry = Arc::clone(&t.registry);
        let d = ex.spawn(async move { registry.dispose().await });
        t.settle().await;
        release_gate(&gate);
        assert_eq!(p.await.unwrap_err().code(), ErrorCode::PreconditionFailed);
        d.await;
        assert_eq!(t.engines(), [1]);
    });
}

// `a throwing registry listener is logged and the open still succeeds` is waived: listener
// panics are defects that propagate in Rust (rust-coding-standards.md §5.6).

#[test]
fn registry_events_carry_the_typescript_names() {
    assert_eq!(
        RegistryEvent::Opened {
            summary: summary("a")
        }
        .name(),
        "repo.opened"
    );
    assert_eq!(RegistryEvent::Closed { id: id("a") }.name(), "repo.closed");
    assert_eq!(sanitise("my \t tree\u{1}x"), "my_tree_x");
    assert_eq!(last_segment("/repo/.git/worktrees/a/"), "a");
}
