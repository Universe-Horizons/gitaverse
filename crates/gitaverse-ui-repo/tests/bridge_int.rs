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

use std::sync::{Arc, Mutex};

use gitaverse_adapter_os::SystemClock;
use gitaverse_api::Spawner;
use gitaverse_git_fixtures::{IsolatedGitEnv, ScenarioName};
use gitaverse_host::test_support::boot_real_core;
use gitaverse_kernel::{CallOptions, CancellationToken};
use gitaverse_ui_model::{
    AppStore, BridgeEvent, GitBridge, HeadState, StageState, StoreDeps, TabKind,
};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{eventually, ok, parts, path_of, run, scenario, sleep, write};

#[test]
#[ignore = "real-git"]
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
        let changed = BridgeEvent::Changed {
            repo_id: snap.repo_id.clone(),
        };
        eventually(|| {
            let seen = events.lock().unwrap().contains(&changed);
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
#[ignore = "real-git"]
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
