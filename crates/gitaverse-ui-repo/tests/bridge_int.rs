//! The bridge and the store over the real core and real git (Rust tests): the core's events
//! reach the window as `BridgeEvent`s (TS `client.on(...)` in `electron/main.ts`), and the
//! store-level flows of `AppReal.test.tsx` (open, live refresh, staging, commit, undo) run
//! against a real repository instead of the fake bridge.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, fixture repositories on disk"
)]

mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gitaverse_adapter_os::SystemClock;
use gitaverse_api::Spawner;
use gitaverse_git_fixtures::{IsolatedGitEnv, ScenarioName};
use gitaverse_host::test_support::boot_real_core;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Release, Result,
};
use gitaverse_ports::{FileWatcherPort, WatchCallback, WatchWorktreeOptions, WatcherBackend};
use gitaverse_ui_model::{
    AppStore, BridgeEvent, BridgeListener, BridgeResult, ChangedAreas, Churn, CommitDetail,
    CredentialAnswer, DiffTarget, FileDiff, FilePickRequest, GitBridge, HeadState, OpOutcome,
    RecentRepository, RepoOp, RepoSnapshot, Shared, SshKeyChoice, SshKeyFiles, StageState,
    StatusSnapshot, StoreDeps, TabKind,
};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{eventually, ok, parts, path_of, run, scenario, sleep, write};

#[test]
fn the_core_s_repo_changed_events_reach_the_window() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let rc = boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {}).await;
        let bridge = RepoBridge::new(Arc::new(NoWindow));
        // A call made while the core starts waits for it (TS `ensureService`).
        let pending = bridge.recents(o());
        bridge.attach(rc.core.client.clone());
        assert!(ok(pending.await).is_empty());
        assert!(bridge.service().is_some());

        let events: Arc<Mutex<Vec<BridgeEvent>>> = Arc::default();
        let into = Arc::clone(&events);
        let _sub = bridge.subscribe(Box::new(move |e| into.lock().unwrap().push(e.clone())));
        let snap = ok(bridge.open(path_of(&repo), o()).await);
        assert_eq!(snap.head_state, HeadState::Branch);
        sleep(300).await;
        write(&repo, "README.md", "changed on disk\n");
        // The event carries the core's counters, past the ones the open snapshot started at,
        // and what changed: the working copy alone.
        let opened = snap.generations.expect("the snapshot's counters");
        eventually(|| {
            let seen = events.lock().unwrap().iter().any(|e| {
                matches!(e, BridgeEvent::Changed { repo_id, generations: Some(g), areas }
                    if *repo_id == snap.repo_id && !opened.covers(g)
                        && areas.within(ChangedAreas::STATUS))
            });
            async move { seen }
        })
        .await;
        // The caller's token reaches the core (rust-coding-standards.md §15.4): a cancelled
        // load fails with the core's `Cancelled`, and the session keeps working.
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let head = snap.commits.last().unwrap().id.clone();
        let e = bridge
            .details(
                snap.repo_id.clone(),
                head.clone(),
                CallOptions::with_cancel(cancelled),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, "Cancelled");
        assert!(
            bridge
                .details(snap.repo_id.clone(), head, o())
                .await
                .is_ok()
        );
        bridge.close(snap.repo_id.clone(), o()).await;
        // The session is gone: a refresh of it fails with the core's error.
        assert!(bridge.refresh(snap.repo_id, None, o()).await.is_err());
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn store_over(bridge: &RepoBridge, spawn: &Spawner) -> Arc<AppStore> {
    AppStore::new(StoreDeps {
        clock: Arc::new(SystemClock::new()),
        bridge: Some(Arc::new(bridge.clone()) as Arc<dyn GitBridge>),
        spawn: Arc::clone(spawn),
    })
}

#[test]
fn the_store_opens_a_real_repository_follows_disk_changes_stages_commits_and_undoes() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let rc = boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {}).await;
        let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
        let store = store_over(&bridge, &spawn);
        store.start().await;
        assert!(store.open_repository(path_of(&repo)).await);
        let s = store.state();
        let tab = s.active_tab().unwrap();
        assert_eq!(tab.kind, TabKind::Repo);
        assert_eq!(tab.path.as_deref(), Some(path_of(&repo).as_str()));
        assert_eq!(
            s.commits.iter().map(|c| c.msg.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert!(s.wip.is_empty());

        // Live refresh: the watcher's event makes the store reload (debounced).
        sleep(300).await;
        write(&repo, "README.md", "changed\n");
        eventually(|| {
            let seen = store.state().wip.len() == 1;
            async move { seen }
        })
        .await;

        store.stage_all();
        eventually(|| {
            let s = store.state();
            let staged = !s.wip.is_empty() && s.wip.iter().all(|f| f.st == StageState::Staged);
            async move { staged }
        })
        .await;

        store.update(|s| {
            s.summary = "Update readme".to_owned();
            true
        });
        // The real commit path (TS `commit` -> `realCommit`): `RepoOp::Commit` reaches the core,
        // the snapshot it returns replaces the history and the commit form is cleared.
        store.commit(false);
        eventually(|| {
            let s = store.state();
            let done = s.wip.is_empty()
                && s.summary.is_empty()
                && s.commits.len() == 4
                && s.commits.last().is_some_and(|c| {
                    c.msg == "Update readme" && is_full_oid(&c.id) && c.parents.len() == 1
                });
            async move { done }
        })
        .await;
        let s = store.state();
        let oid = s.commits.last().unwrap().id.clone();
        let parent = s.commits.last().unwrap().parents[0].clone();
        assert!(is_full_oid(&parent));
        assert!(s.commits.iter().any(|c| c.id == parent && c.msg == "c"));
        // The core has the commit too, not only the store's state.
        let repo_id = s.active_tab().unwrap().repo_id.clone().unwrap();
        let fresh = ok(bridge.refresh(repo_id.clone(), None, o()).await);
        assert!(
            fresh
                .commits
                .iter()
                .any(|c| c.id == oid && c.msg == "Update readme")
        );
        assert!(fresh.wip.is_empty());

        // Undo (the journal's last entry is the commit) takes the commit back out of the
        // repository and leaves its change in the working copy.
        store.undo();
        eventually(|| {
            let s = store.state();
            let undone = s.commits.len() == 3
                && s.commits.iter().all(|c| c.id != oid)
                && s.wip.iter().any(|f| f.p == "README.md");
            async move { undone }
        })
        .await;
        let fresh = ok(bridge.refresh(repo_id, None, o()).await);
        assert!(fresh.commits.iter().all(|c| c.id != oid));
        assert_eq!(
            fresh
                .commits
                .iter()
                .map(|c| c.msg.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        store.dispose();
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

/// A full 40-hex object id (a real commit, not the demo's short `n…` ids).
fn is_full_oid(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The real bridge, counting the snapshots the store asks for besides its operations': whole
/// ones and working-copy ones.
struct Counting {
    inner: RepoBridge,
    refreshes: AtomicUsize,
    status_refreshes: AtomicUsize,
}

impl GitBridge for Counting {
    fn launch_paths(&self) -> BoxFuture<'static, Vec<String>> {
        self.inner.launch_paths()
    }
    fn pick_folder(&self) -> BoxFuture<'static, Option<String>> {
        self.inner.pick_folder()
    }
    fn recents(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<RecentRepository>>> {
        self.inner.recents(opts)
    }
    fn open(
        &self,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>> {
        self.inner.open(path, opts)
    }
    fn close(&self, repo_id: String, opts: CallOptions) -> BoxFuture<'static, ()> {
        self.inner.close(repo_id, opts)
    }
    fn refresh(
        &self,
        repo_id: String,
        limit: Option<usize>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        self.inner.refresh(repo_id, limit, opts)
    }
    fn refresh_status(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<StatusSnapshot>> {
        self.status_refreshes.fetch_add(1, Ordering::SeqCst);
        self.inner.refresh_status(repo_id, opts)
    }
    fn details(
        &self,
        repo_id: String,
        oid: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<CommitDetail>> {
        self.inner.details(repo_id, oid, opts)
    }
    fn churn(
        &self,
        repo_id: String,
        oids: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<BTreeMap<String, Churn>>> {
        self.inner.churn(repo_id, oids, opts)
    }
    fn diff(
        &self,
        repo_id: String,
        target: DiffTarget,
        path: String,
        full: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FileDiff>> {
        self.inner.diff(repo_id, target, path, full, opts)
    }
    fn run(
        &self,
        repo_id: String,
        op: RepoOp,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<OpOutcome>> {
        self.inner.run(repo_id, op, opts)
    }
    fn respond_credential(
        &self,
        request_id: String,
        answer: CredentialAnswer,
        opts: CallOptions,
    ) -> BoxFuture<'static, ()> {
        self.inner.respond_credential(request_id, answer, opts)
    }
    fn open_terminal(&self, path: String) -> BoxFuture<'static, BridgeResult<()>> {
        self.inner.open_terminal(path)
    }
    fn pick_file(
        &self,
        request: FilePickRequest,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        self.inner.pick_file(request)
    }
    fn ssh_keys(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<Vec<SshKeyChoice>>> {
        self.inner.ssh_keys(opts)
    }
    fn inspect_ssh_key_files(
        &self,
        private_key: Option<String>,
        public_key: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<SshKeyFiles>> {
        self.inner
            .inspect_ssh_key_files(private_key, public_key, opts)
    }
    fn subscribe(&self, listener: BridgeListener) -> Release {
        self.inner.subscribe(listener)
    }
}

#[test]
fn without_a_window_the_file_picker_is_cancelled() {
    run(|_spawn| async move {
        let bridge = RepoBridge::new(Arc::new(NoWindow));
        let picked = bridge
            .pick_file(FilePickRequest {
                title: "Choose your SSH private key".to_owned(),
                accept: "Choose".to_owned(),
                near: None,
                filters: Vec::new(),
            })
            .await;
        assert_eq!(picked, Ok(None));
    });
}

#[test]
fn an_operation_of_the_window_loads_its_snapshot_once_and_disk_changes_still_show() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let rc = boot_real_core(parts(&iso), Arc::clone(&spawn), |_| {}).await;
        let counting = Arc::new(Counting {
            inner: RepoBridge::for_core(&rc.core, Arc::new(NoWindow)),
            refreshes: AtomicUsize::new(0),
            status_refreshes: AtomicUsize::new(0),
        });
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(SystemClock::new()),
            bridge: Some(Arc::clone(&counting) as Arc<dyn GitBridge>),
            spawn: Arc::clone(&spawn),
        });
        let refreshes = || counting.refreshes.load(Ordering::SeqCst);
        let status_refreshes = || counting.status_refreshes.load(Ordering::SeqCst);
        assert!(store.open_repository(path_of(&repo)).await);
        // The worktree watch starts in the background.
        sleep(500).await;
        write(&repo, "README.md", "changed\n");
        eventually(|| {
            let seen = store.state().wip.len() == 1;
            async move { seen }
        })
        .await;
        // Whatever the change's events still load has settled.
        sleep(800).await;

        // Staging: the operation's snapshot shows its own `repo.changed`, nothing else loads.
        let before = refreshes();
        store.stage_all();
        eventually(|| {
            let s = store.state();
            let staged = !s.wip.is_empty() && s.wip.iter().all(|f| f.st == StageState::Staged);
            async move { staged }
        })
        .await;
        sleep(800).await;
        assert_eq!(refreshes(), before, "staging loaded a second snapshot");

        // The same for a commit (refs, HEAD and the index change).
        store.update(|s| {
            s.summary = "Update readme".to_owned();
            true
        });
        store.commit(false);
        eventually(|| {
            let s = store.state();
            let done = s.wip.is_empty() && s.commits.len() == 4;
            async move { done }
        })
        .await;
        sleep(800).await;
        assert_eq!(refreshes(), before, "the commit loaded a second snapshot");

        // A change on disk afterwards is still shown: a file edit loads the status alone, so
        // the history keeps its list (and the graph its index).
        let history = store.state().commits.clone();
        let statuses = status_refreshes();
        write(&repo, "README.md", "changed again\n");
        eventually(|| {
            let seen = store.state().wip.len() == 1;
            async move { seen }
        })
        .await;
        sleep(800).await;
        assert!(status_refreshes() > statuses);
        assert_eq!(refreshes(), before, "a file edit loaded the whole snapshot");
        assert!(Shared::ptr_eq(&store.state().commits, &history));

        // A commit made in a terminal moves the refs: the whole snapshot loads.
        repo.git(&["commit", "-qam", "From the terminal"]).unwrap();
        eventually(|| {
            let s = store.state();
            let done = s.wip.is_empty() && s.commits.len() == 5;
            async move { done }
        })
        .await;
        assert!(refreshes() > before);
        store.dispose();
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

/// The OS watcher, except that every worktree watch is refused as at the system's watch limit.
struct NoWorktreeWatch(gitaverse_adapter_os::OsFileWatcher);

impl FileWatcherPort for NoWorktreeWatch {
    fn watch_git_dir<'a>(
        &'a self,
        git_dir: &'a Path,
        common_dir: &'a Path,
        callback: WatchCallback,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        self.0.watch_git_dir(git_dir, common_dir, callback, opts)
    }

    fn watch_worktree<'a>(
        &'a self,
        _root: &'a Path,
        _watch: &'a WatchWorktreeOptions,
        _callback: WatchCallback,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Release>> {
        let refused = AppError::new(ErrorCode::Io, Message::new("t.watchLimit", "watch limit"))
            .with_detail("reason", "watchLimit");
        Box::pin(std::future::ready(Err(refused)))
    }

    fn backend(&self) -> WatcherBackend {
        self.0.backend()
    }
}

#[test]
fn without_a_worktree_watch_the_window_says_so_and_still_shows_edits_by_polling_and_on_focus() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let rc = boot_real_core(parts(&iso), Arc::clone(&spawn), |o| {
            o.overrides.watcher = Some(Arc::new(NoWorktreeWatch(
                gitaverse_adapter_os::OsFileWatcher::default(),
            )));
        })
        .await;
        let bridge = RepoBridge::for_core(&rc.core, Arc::new(NoWindow));
        let store = store_over(&bridge, &spawn);
        assert!(store.open_repository(path_of(&repo)).await);
        store.set_window_active(true);
        let repo_id = store.real().unwrap().repo_id;
        eventually(|| {
            let degraded = store.state().degraded.get(&repo_id).cloned();
            async move { degraded == Some(vec!["worktreeWatchUnavailable".to_owned()]) }
        })
        .await;
        assert!(store.state().wip.is_empty());
        // The focus check and whatever it loaded settled.
        sleep(1000).await;
        assert!(store.state().wip.is_empty());

        // No watcher sees this edit: the 5 s poll does.
        let edited = Instant::now();
        write(&repo, "README.md", "changed on disk\n");
        eventually(|| {
            let seen = store.state().wip.len() == 1;
            async move { seen }
        })
        .await;
        let polled = edited.elapsed();
        eprintln!("edit shown by the poll after {polled:?}");
        assert!(polled < Duration::from_secs(7), "{polled:?}");

        // Focus coming back checks at once.
        store.set_window_active(false);
        sleep(300).await;
        write(&repo, "new.txt", "new\n");
        let focused = Instant::now();
        store.set_window_active(true);
        eventually(|| {
            let seen = store.state().wip.len() == 2;
            async move { seen }
        })
        .await;
        let on_focus = focused.elapsed();
        eprintln!("edit shown on focus after {on_focus:?}");
        assert!(on_focus < Duration::from_secs(3), "{on_focus:?}");
        store.dispose();
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}
