//! Port of `session/watcher-hub.test.ts`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_domain::RefName;
use gitaverse_kernel::{
    BoxFuture, CancellationToken, Deferred, ErrorCode, LogLevel, Resolver, deferred,
};
use gitaverse_ports::{WatchCallback, WatcherBackend};
use gitaverse_testing::{FakeFileWatcher, FakeWatch, WatchKind};
use smol::LocalExecutor;

use super::*;
use crate::repository_session::RepositorySession;
use crate::test_harness::{Harness, HarnessOptions, InfoOptions, make_info, run_local};

/// A session whose `notify` calls are recorded (TS `vi.spyOn(refresh, 'notify')`).
struct Recorded {
    inner: Arc<RepositorySession>,
    calls: Mutex<Vec<Vec<RefreshChange>>>,
    /// What `ignored_directories` returns (`None`: an `Unsupported` error).
    ignored: Mutex<Option<Vec<String>>>,
    ignored_calls: AtomicUsize,
}

impl WatchedSession for Recorded {
    fn id(&self) -> &RepoId {
        &self.inner.id
    }

    fn info(&self) -> &RepositoryInfo {
        &self.inner.info
    }

    fn visibility(&self) -> SessionVisibility {
        self.inner.visibility()
    }

    fn events(&self) -> &EventBus<RepoEvent> {
        &self.inner.events
    }

    fn notify(&self, changes: &[RefreshChange]) {
        lock(&self.calls).push(changes.to_vec());
        self.inner.refresh.notify(changes);
    }

    fn set_watched(&self, reason: &str, watched: bool) {
        self.inner.refresh.set_watched(reason, watched);
    }

    fn ignored_directories(&self) -> BoxFuture<'_, Result<Vec<String>>> {
        self.ignored_calls.fetch_add(1, Ordering::SeqCst);
        let r = lock(&self.ignored).clone().ok_or_else(|| {
            AppError::new(
                ErrorCode::Unsupported,
                gitaverse_kernel::Message::new("t", "no listing"),
            )
        });
        Box::pin(std::future::ready(r))
    }
}

impl Recorded {
    fn of(h: &Harness) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::clone(&h.session),
            calls: Mutex::default(),
            ignored: Mutex::new(Some(Vec::new())),
            ignored_calls: AtomicUsize::new(0),
        })
    }

    fn ignoring(&self, dirs: Option<&[&str]>) {
        *lock(&self.ignored) = dirs.map(|d| d.iter().map(|s| (*s).to_owned()).collect());
    }

    fn calls(&self) -> Vec<Vec<RefreshChange>> {
        lock(&self.calls).clone()
    }

    fn clear(&self) {
        lock(&self.calls).clear();
    }
}

/// Attaches `rec` and lets its worktree watch start (in the background), then forgets the
/// catch-up change delivered once it is up.
async fn attach_ready(hub: &WatcherHub, rec: &Arc<Recorded>, h: &Harness) -> Release {
    let release = hub.attach(watched(rec), &none()).await.unwrap();
    h.settle().await;
    rec.clear();
    release
}

fn watched(r: &Arc<Recorded>) -> Arc<dyn WatchedSession> {
    Arc::clone(r) as Arc<dyn WatchedSession>
}

async fn harness(ex: &'static LocalExecutor<'static>, info: Option<RepositoryInfo>) -> Harness {
    Harness::new(
        ex,
        HarnessOptions {
            info,
            ..HarnessOptions::default()
        },
    )
    .await
}

fn worktree_info() -> RepositoryInfo {
    make_info(&InfoOptions {
        id: Some("scenario-repo~a"),
        root: Some("/wt/a"),
        git_dir: Some("/repo/.git/worktrees/a"),
        common_dir: Some("/repo/.git"),
        ..InfoOptions::default()
    })
}

struct Two {
    main: Harness,
    _wt: Harness,
    main_rec: Arc<Recorded>,
    wt_rec: Arc<Recorded>,
}

async fn two_worktrees(ex: &'static LocalExecutor<'static>) -> Two {
    let main = harness(ex, None).await;
    let wt = harness(ex, Some(worktree_info())).await;
    let main_rec = Recorded::of(&main);
    let wt_rec = Recorded::of(&wt);
    Two {
        main,
        _wt: wt,
        main_rec,
        wt_rec,
    }
}

fn hub(watcher: &Arc<FakeFileWatcher>, h: &Harness) -> WatcherHub {
    WatcherHub::new(
        Arc::clone(watcher) as Arc<dyn FileWatcherPort>,
        h.tasks.clone(),
    )
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn of_kind(watcher: &FakeFileWatcher, kind: WatchKind) -> Vec<FakeWatch> {
    watcher
        .watches()
        .into_iter()
        .filter(|w| w.kind == kind)
        .collect()
}

fn active_of_kind(watcher: &FakeFileWatcher, kind: WatchKind) -> usize {
    of_kind(watcher, kind).iter().filter(|w| w.active).count()
}

fn stats(git_dir_watches: usize, worktree_watches: usize, sessions: usize) -> WatcherHubStats {
    WatcherHubStats {
        git_dir_watches,
        worktree_watches,
        sessions,
    }
}

fn change(area: ChangeArea, path: &str) -> RefreshChange {
    RefreshChange::area(area).with_path(path)
}

fn ref_change(area: ChangeArea, name: &str, path: &str) -> RefreshChange {
    RefreshChange::area(area)
        .with_ref(RefName::parse(name).unwrap())
        .with_path(path)
}

/// A watcher whose first git-dir watch waits for a gate (TS `gateWatch`).
struct GatedWatcher {
    inner: Arc<FakeFileWatcher>,
    gate: Mutex<Option<Deferred<()>>>,
    started: Mutex<Option<Resolver<()>>>,
}

impl GatedWatcher {
    fn new(inner: &Arc<FakeFileWatcher>) -> (Arc<Self>, Deferred<()>, Resolver<()>) {
        let (open, gate) = deferred::<()>();
        let (started_tx, started) = deferred::<()>();
        (
            Arc::new(Self {
                inner: Arc::clone(inner),
                gate: Mutex::new(Some(gate)),
                started: Mutex::new(Some(started_tx)),
            }),
            started,
            open,
        )
    }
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
            if let Some(started) = lock(&self.started).take() {
                started.resolve(());
            }
            let gate = lock(&self.gate).take();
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

#[test]
fn shares_one_git_dir_watch_per_common_dir_and_fans_batches_out_per_session() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let t = two_worktrees(ex).await;
        let hub = hub(&watcher, &t.main);
        let _r1 = attach_ready(&hub, &t.main_rec, &t.main).await;
        let _r2 = attach_ready(&hub, &t.wt_rec, &t.main).await;
        assert_eq!(
            of_kind(&watcher, WatchKind::GitDir),
            [FakeWatch {
                kind: WatchKind::GitDir,
                roots: vec![PathBuf::from("/repo/.git")],
                ignore: Vec::new(),
                active: true
            }]
        );
        assert_eq!(hub.stats(), stats(1, 2, 2));
        watcher.emit_git_dir(
            &[
                "/repo/.git/worktrees/a/HEAD",
                "/repo/.git/refs/heads/a",
                "/repo/.git/objects/x",
            ],
            false,
        );
        assert_eq!(
            t.main_rec.calls(),
            [vec![
                change(ChangeArea::Refs, "/repo/.git/worktrees/a/HEAD"),
                ref_change(ChangeArea::Refs, "refs/heads/a", "/repo/.git/refs/heads/a"),
            ]]
        );
        assert_eq!(
            t.wt_rec.calls(),
            [vec![
                change(ChangeArea::Head, "/repo/.git/worktrees/a/HEAD"),
                ref_change(ChangeArea::Refs, "refs/heads/a", "/repo/.git/refs/heads/a"),
            ]]
        );
        assert!(format!("{hub:?}").contains("WatcherHub"));
    });
}

#[test]
fn keeps_the_shared_watch_until_the_last_session_detaches() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let t = two_worktrees(ex).await;
        let hub = hub(&watcher, &t.main);
        let r1 = hub.attach(watched(&t.main_rec), &none()).await.unwrap();
        let r2 = hub.attach(watched(&t.wt_rec), &none()).await.unwrap();
        r1.release();
        assert!(of_kind(&watcher, WatchKind::GitDir)[0].active);
        watcher.emit_git_dir(&["/repo/.git/index"], false);
        assert!(t.wt_rec.calls().is_empty());
        watcher.emit_git_dir(&["/repo/.git/worktrees/a/index"], false);
        assert_eq!(
            t.wt_rec.calls(),
            [vec![change(
                ChangeArea::Index,
                "/repo/.git/worktrees/a/index"
            )]]
        );
        r2.release();
        assert_eq!(watcher.active(), 0);
        assert_eq!(hub.stats(), stats(0, 0, 0));
        // A new attach starts a new watch.
        let _r3 = hub.attach(watched(&t.main_rec), &none()).await.unwrap();
        assert_eq!(active_of_kind(&watcher, WatchKind::GitDir), 1);
    });
}

#[test]
fn different_repositories_get_different_watches() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let a = harness(ex, None).await;
        let b = harness(
            ex,
            Some(make_info(&InfoOptions {
                id: Some("other"),
                root: Some("/other"),
                ..InfoOptions::default()
            })),
        )
        .await;
        let hub = hub(&watcher, &a);
        let _ra = hub
            .attach(watched(&Recorded::of(&a)), &none())
            .await
            .unwrap();
        let _rb = hub
            .attach(watched(&Recorded::of(&b)), &none())
            .await
            .unwrap();
        assert_eq!(hub.stats().git_dir_watches, 2);
    });
}

#[test]
fn concurrent_attaches_share_the_watch_that_is_still_starting() {
    run_local(|ex| async move {
        let fake = Arc::new(FakeFileWatcher::new());
        let (gated, started, open) = GatedWatcher::new(&fake);
        let t = two_worktrees(ex).await;
        let hub = Arc::new(WatcherHub::new(gated, t.main.tasks.clone()));
        let (h1, s1) = (Arc::clone(&hub), watched(&t.main_rec));
        let p1 = ex.spawn(async move { h1.attach(s1, &CallOptions::default()).await });
        let (h2, s2) = (Arc::clone(&hub), watched(&t.wt_rec));
        let p2 = ex.spawn(async move { h2.attach(s2, &CallOptions::default()).await });
        let _ = started.await;
        open.resolve(());
        let (r1, r2) = (p1.await, p2.await);
        assert!(r1.is_ok() && r2.is_ok());
        assert_eq!(of_kind(&fake, WatchKind::GitDir).len(), 1);
    });
}

#[test]
fn routes_worktree_batches_to_their_own_session_only() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let t = two_worktrees(ex).await;
        let hub = hub(&watcher, &t.main);
        let _r1 = attach_ready(&hub, &t.main_rec, &t.main).await;
        let _r2 = attach_ready(&hub, &t.wt_rec, &t.main).await;
        // Delivered to every worktree watch: each session classifies by its own worktree.
        watcher.emit_worktree(&["/wt/a/src/x.ts", "/wt/a/.git"], false);
        assert!(t.main_rec.calls().is_empty());
        assert_eq!(
            t.wt_rec.calls(),
            [vec![change(ChangeArea::Worktree, "/wt/a/src/x.ts")]]
        );
        let roots: Vec<Vec<PathBuf>> = of_kind(&watcher, WatchKind::Worktree)
            .into_iter()
            .map(|w| w.roots)
            .collect();
        assert_eq!(
            roots,
            [vec![PathBuf::from("/repo")], vec![PathBuf::from("/wt/a")]]
        );
    });
}

#[test]
fn overflow_batches_mark_every_area_of_their_kind_as_changed_without_paths() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        let hub = hub(&watcher, &h);
        let _r = attach_ready(&hub, &rec, &h).await;
        watcher.emit_git_dir::<&str>(&[], true);
        watcher.emit_worktree::<&str>(&[], true);
        let calls = rec.calls();
        let areas: Vec<ChangeArea> = calls[0].iter().map(|c| c.area).collect();
        assert_eq!(
            areas,
            [
                ChangeArea::Refs,
                ChangeArea::Head,
                ChangeArea::Index,
                ChangeArea::Stash,
                ChangeArea::Config,
                ChangeArea::OpState
            ]
        );
        assert!(calls[0].iter().all(|c| c.path.is_none()));
        assert_eq!(calls[1], [RefreshChange::area(ChangeArea::Worktree)]);
    });
}

#[test]
fn batches_of_ignored_paths_deliver_nothing() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        let hub = hub(&watcher, &h);
        let _r = attach_ready(&hub, &rec, &h).await;
        watcher.emit_git_dir(&["/repo/.git/objects/ab/cd", "/repo/.git/logs/HEAD"], false);
        assert!(rec.calls().is_empty());
    });
}

#[test]
fn stops_the_worktree_watch_for_background_sessions_and_restarts_it() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let hub = hub(&watcher, &h);
        let _r = hub
            .attach(watched(&Recorded::of(&h)), &none())
            .await
            .unwrap();
        // The worktree watch starts in the background.
        assert_eq!(hub.stats().worktree_watches, 0);
        h.settle().await;
        assert_eq!(hub.stats().worktree_watches, 1);
        h.session.set_visibility(SessionVisibility::Background);
        assert_eq!(hub.stats().worktree_watches, 0);
        assert_eq!(active_of_kind(&watcher, WatchKind::Worktree), 0);
        h.session.set_visibility(SessionVisibility::Hidden);
        h.settle().await;
        assert_eq!(hub.stats().worktree_watches, 1);
        h.session.set_visibility(SessionVisibility::Visible);
        h.settle().await;
        assert_eq!(hub.stats().worktree_watches, 1);
    });
}

#[test]
fn a_background_session_attaches_with_git_dir_watching_only() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = Harness::new(
            ex,
            HarnessOptions {
                visibility: SessionVisibility::Background,
                ..HarnessOptions::default()
            },
        )
        .await;
        let hub = hub(&watcher, &h);
        let _r = hub
            .attach(watched(&Recorded::of(&h)), &none())
            .await
            .unwrap();
        assert_eq!(hub.stats(), stats(1, 0, 1));
    });
}

#[test]
fn a_bare_repository_gets_no_worktree_watch() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(
            ex,
            Some(make_info(&InfoOptions {
                bare: true,
                ..InfoOptions::default()
            })),
        )
        .await;
        let hub = hub(&watcher, &h);
        let _r = hub
            .attach(watched(&Recorded::of(&h)), &none())
            .await
            .unwrap();
        assert_eq!(hub.stats().worktree_watches, 0);
    });
}

#[test]
fn returns_the_git_dir_watch_error_and_leaves_nothing_behind() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let hub = hub(&watcher, &h);
        watcher.fail_next(ErrorCode::Io, Some(WatchKind::GitDir));
        let r = hub.attach(watched(&Recorded::of(&h)), &none()).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Io);
        assert_eq!(hub.stats(), stats(0, 0, 0));
        assert!(
            h.logger
                .messages(Some(LogLevel::Warn))
                .contains(&"git dir watch failed".to_owned())
        );
        // The next attach retries.
        assert!(
            hub.attach(watched(&Recorded::of(&h)), &none())
                .await
                .is_ok()
        );
    });
}

#[test]
fn a_failing_worktree_watch_degrades_the_session_but_keeps_the_git_dir_watch() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let hub = hub(&watcher, &h);
        watcher.fail_next(ErrorCode::Io, Some(WatchKind::Worktree));
        let _r = hub
            .attach(watched(&Recorded::of(&h)), &none())
            .await
            .unwrap();
        h.settle().await;
        assert_eq!(hub.stats(), stats(1, 0, 1));
        assert_eq!(
            h.events_named("repo.degraded"),
            [RepoEvent::Degraded {
                reason: "worktreeWatchUnavailable".to_owned()
            }]
        );
        // The session's checks read status until a worktree watch runs again.
        assert_eq!(h.session.refresh.degraded(), ["worktreeWatchUnavailable"]);
        h.session.set_visibility(SessionVisibility::Background);
        h.session.set_visibility(SessionVisibility::Visible);
        h.settle().await;
        assert_eq!(hub.stats(), stats(1, 1, 1));
        assert!(h.session.refresh.degraded().is_empty());
    });
}

#[test]
fn an_aborted_signal_fails_the_attach_before_any_watch_starts() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let hub = hub(&watcher, &h);
        let token = CancellationToken::new();
        token.cancel();
        let r = hub
            .attach(watched(&Recorded::of(&h)), &CallOptions::with_cancel(token))
            .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert!(watcher.watches().is_empty());
    });
}

#[test]
fn aborting_while_the_shared_watch_starts_detaches_only_that_caller() {
    run_local(|ex| async move {
        let fake = Arc::new(FakeFileWatcher::new());
        let (gated, started, open) = GatedWatcher::new(&fake);
        let t = two_worktrees(ex).await;
        let hub = Arc::new(WatcherHub::new(gated, t.main.tasks.clone()));
        let token = CancellationToken::new();
        let (h1, s1, o1) = (
            Arc::clone(&hub),
            watched(&t.main_rec),
            CallOptions::with_cancel(token.clone()),
        );
        let p1 = ex.spawn(async move { h1.attach(s1, &o1).await });
        let (h2, s2) = (Arc::clone(&hub), watched(&t.wt_rec));
        let p2 = ex.spawn(async move { h2.attach(s2, &CallOptions::default()).await });
        let _ = started.await;
        token.cancel();
        open.resolve(());
        let (r1, r2) = (p1.await, p2.await);
        assert!(r1.is_err());
        assert!(r2.is_ok());
        assert_eq!(hub.stats().sessions, 1);
        assert_eq!(hub.stats().git_dir_watches, 1);
    });
}

#[test]
fn releasing_every_session_while_the_watch_is_still_starting_stops_it_once_started() {
    run_local(|ex| async move {
        let fake = Arc::new(FakeFileWatcher::new());
        let (gated, started, open) = GatedWatcher::new(&fake);
        let h = harness(ex, None).await;
        let hub = Arc::new(WatcherHub::new(gated, h.tasks.clone()));
        let token = CancellationToken::new();
        let (h1, s1, o1) = (
            Arc::clone(&hub),
            watched(&Recorded::of(&h)),
            CallOptions::with_cancel(token.clone()),
        );
        let p = ex.spawn(async move { h1.attach(s1, &o1).await });
        let _ = started.await;
        token.cancel();
        open.resolve(());
        assert!(p.await.is_err());
        h.settle().await;
        assert_eq!(fake.active(), 0);
        assert_eq!(hub.stats().git_dir_watches, 0);
    });
}

// `a session that throws in notify does not stop delivery to others` is waived: a panicking
// `notify` is a defect that propagates on the watcher's thread in Rust
// (rust-coding-standards.md §5.6; `WatchCallback`s must not panic).

#[test]
fn a_released_session_receives_nothing_more() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        let hub = hub(&watcher, &h);
        let r = hub.attach(watched(&rec), &none()).await.unwrap();
        r.release();
        watcher.emit_git_dir(&["/repo/.git/index"], false);
        watcher.emit_worktree(&["/repo/a"], false);
        h.session.set_visibility(SessionVisibility::Background);
        h.session.set_visibility(SessionVisibility::Visible);
        h.settle().await;
        assert!(rec.calls().is_empty());
        assert_eq!(hub.stats().worktree_watches, 0);
    });
}

#[test]
fn a_worktree_watch_that_finishes_starting_after_a_stop_is_released() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = Harness::new(
            ex,
            HarnessOptions {
                visibility: SessionVisibility::Background,
                ..HarnessOptions::default()
            },
        )
        .await;
        let hub = hub(&watcher, &h);
        let _r = hub
            .attach(watched(&Recorded::of(&h)), &none())
            .await
            .unwrap();
        // Start (async) then immediately stop again.
        h.session.set_visibility(SessionVisibility::Visible);
        h.session.set_visibility(SessionVisibility::Background);
        h.settle().await;
        assert_eq!(hub.stats().worktree_watches, 0);
        assert_eq!(active_of_kind(&watcher, WatchKind::Worktree), 0);
    });
}

fn worktree_ignores(watcher: &FakeFileWatcher) -> Vec<(Vec<String>, bool)> {
    of_kind(watcher, WatchKind::Worktree)
        .into_iter()
        .map(|w| (w.ignore, w.active))
        .collect()
}

#[test]
fn attach_returns_before_the_worktree_watch_which_then_catches_up_once() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        let hub = hub(&watcher, &h);
        let _r = hub.attach(watched(&rec), &none()).await.unwrap();
        assert_eq!(hub.stats(), stats(1, 0, 1));
        assert_eq!(active_of_kind(&watcher, WatchKind::Worktree), 0);
        h.settle().await;
        assert_eq!(hub.stats(), stats(1, 1, 1));
        // Whatever changed while the watch was starting is refreshed once.
        assert_eq!(
            rec.calls(),
            [vec![RefreshChange::area(ChangeArea::Worktree)]]
        );
    });
}

#[test]
fn the_worktree_watch_skips_the_directories_git_ignores() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        rec.ignoring(Some(&["target/", "node_modules/", "odd*name/", "a/b?/"]));
        let hub = hub(&watcher, &h);
        let _r = attach_ready(&hub, &rec, &h).await;
        // Sorted; names with `*` or `?` would read as globs and stay watched.
        assert_eq!(
            worktree_ignores(&watcher),
            [(vec!["node_modules/".to_owned(), "target/".to_owned()], true)]
        );
    });
}

#[test]
fn a_failing_ignored_listing_watches_the_whole_worktree() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        rec.ignoring(None);
        let hub = hub(&watcher, &h);
        let _r = attach_ready(&hub, &rec, &h).await;
        assert_eq!(worktree_ignores(&watcher), [(Vec::new(), true)]);
        assert_eq!(hub.stats().worktree_watches, 1);
    });
}

#[test]
fn a_gitignore_change_restarts_the_watch_only_when_the_ignored_directories_changed() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        rec.ignoring(Some(&["target/"]));
        let hub = hub(&watcher, &h);
        let _r = attach_ready(&hub, &rec, &h).await;
        // Unchanged: listed again, the watch is kept.
        watcher.emit_worktree(&["/repo/.gitignore"], false);
        h.settle().await;
        assert_eq!(rec.ignored_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            worktree_ignores(&watcher),
            [(vec!["target/".to_owned()], true)]
        );
        // A nested `.gitignore` that now ignores `build/`: the watch restarts and catches up.
        rec.ignoring(Some(&["build/", "target/"]));
        rec.clear();
        watcher.emit_worktree(&["/repo/sub/.gitignore"], false);
        h.settle().await;
        assert_eq!(
            worktree_ignores(&watcher),
            [
                (vec!["target/".to_owned()], false),
                (vec!["build/".to_owned(), "target/".to_owned()], true)
            ]
        );
        assert_eq!(hub.stats().worktree_watches, 1);
        assert_eq!(
            rec.calls(),
            [
                vec![change(ChangeArea::Worktree, "/repo/sub/.gitignore")],
                vec![RefreshChange::area(ChangeArea::Worktree)]
            ]
        );
        // A listing that fails keeps the watch as it is.
        rec.ignoring(None);
        watcher.emit_worktree(&["/repo/.gitignore"], false);
        h.settle().await;
        assert_eq!(rec.ignored_calls.load(Ordering::SeqCst), 4);
        assert_eq!(active_of_kind(&watcher, WatchKind::Worktree), 1);
        assert_eq!(
            worktree_ignores(&watcher).last().unwrap().0,
            ["build/", "target/"]
        );
    });
}

#[test]
fn a_directory_that_appears_ignored_restarts_the_watch_without_it_and_checks_run_one_at_a_time() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        rec.ignoring(Some(&["target/"]));
        let hub = hub(&watcher, &h);
        let _r = attach_ready(&hub, &rec, &h).await;
        // A new directory that is not ignored: listed again, the watch is kept.
        watcher.emit_worktree_created(&["/repo/src/new"]);
        h.settle().await;
        assert_eq!(rec.ignored_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            worktree_ignores(&watcher),
            [(vec!["target/".to_owned()], true)]
        );
        // A build creates `build/` (ignored) and more directories below it before the first
        // check ran: one check, then one more for everything that asked meanwhile.
        rec.ignoring(Some(&["build/", "target/"]));
        rec.clear();
        for dir in ["/repo/build", "/repo/build/a", "/repo/build/b"] {
            watcher.emit_worktree_created(&[dir]);
        }
        h.settle().await;
        assert_eq!(rec.ignored_calls.load(Ordering::SeqCst), 4);
        assert_eq!(
            worktree_ignores(&watcher),
            [
                (vec!["target/".to_owned()], false),
                (vec!["build/".to_owned(), "target/".to_owned()], true)
            ]
        );
        assert_eq!(hub.stats().worktree_watches, 1);
        // The changes reported, then one catch-up for the restart.
        assert_eq!(
            rec.calls().last().unwrap(),
            &vec![RefreshChange::area(ChangeArea::Worktree)]
        );
        // A plain write lists nothing.
        watcher.emit_worktree(&["/repo/src/a.rs"], false);
        h.settle().await;
        assert_eq!(rec.ignored_calls.load(Ordering::SeqCst), 4);
    });
}

#[test]
fn a_session_released_before_its_worktree_watch_started_gets_none() {
    run_local(|ex| async move {
        let watcher = Arc::new(FakeFileWatcher::new());
        let h = harness(ex, None).await;
        let rec = Recorded::of(&h);
        let hub = hub(&watcher, &h);
        let r = hub.attach(watched(&rec), &none()).await.unwrap();
        r.release();
        h.settle().await;
        assert_eq!(active_of_kind(&watcher, WatchKind::Worktree), 0);
        assert_eq!(hub.stats(), stats(0, 0, 0));
        assert!(rec.calls().is_empty());
    });
}
