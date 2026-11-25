//! Port of `appstate-store.int.test.ts`: two `AppStateService`s over a real
//! `JsonFileDocumentStore` in a temporary directory see each other's writes through the file
//! watcher. It lives in the host (the composition root) because the application crates may not
//! use the OS adapters, not even in tests.
//!
//! Rust addition: each service's `run` loop (the reload of external changes, which TS ran in the
//! watch callback) is spawned on the test executor.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests: assertions, files on disk"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_adapter_os::{JsonFileDocumentStore, OsFileSystem, OsFileWatcher};
use gitaverse_api::Spawner;
use gitaverse_application::{
    AppStateEvent, AppStateKey, AppStateService, OpenTab, PerRepoUiStatePatch,
};
use gitaverse_host::test_support::temp_dir;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Release};
use gitaverse_testing::FakeClock;
use serde_json::{Value, json};
use support::{eventually, eventually_within, lock, run};

struct Instance {
    service: Arc<AppStateService>,
    events: Arc<Mutex<Vec<Vec<AppStateKey>>>>,
    stop: CancellationToken,
    _sub: Release,
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.stop.cancel();
        self.service.dispose();
    }
}

fn open(dir: &Path, spawn: &Spawner) -> Instance {
    let watcher = Arc::new(OsFileWatcher::new());
    let store = Arc::new(JsonFileDocumentStore::new(
        dir.to_path_buf(),
        Arc::new(OsFileSystem::new()),
        Some(watcher as _),
    ));
    let service = Arc::new(AppStateService::new(store, Arc::new(FakeClock::new())));
    let events: Arc<Mutex<Vec<Vec<AppStateKey>>>> = Arc::default();
    let into = Arc::clone(&events);
    let sub = service.events().on(move |e| {
        let AppStateEvent::Changed { keys } = e;
        lock(&into).push(keys.clone());
    });
    let stop = CancellationToken::new();
    {
        let service = Arc::clone(&service);
        let cancel = stop.clone();
        spawn(Box::pin(async move { service.run(cancel).await }));
    }
    Instance {
        service,
        events,
        stop,
        _sub: sub,
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

static PROBES: AtomicUsize = AtomicUsize::new(0);

/// The adapter arms its OS watcher asynchronously after `watch`, and a change made before it is
/// armed is never reported: `writer` writes probes until `reader` observes one of them. Each
/// call uses a fresh key, so a value left by an earlier call can never satisfy the check.
async fn until_watching(writer: &Instance, reader: &Instance) {
    let key = format!("probe-{}", PROBES.fetch_add(1, Ordering::SeqCst));
    for i in 0..40 {
        let limit = 500 + i;
        let w = writer
            .service
            .repo_ui()
            .update(
                &key,
                &PerRepoUiStatePatch {
                    initial_commit_limit: Some(limit),
                    ..PerRepoUiStatePatch::default()
                },
                &o(),
            )
            .await;
        assert!(w.is_ok());
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        while std::time::Instant::now() < deadline {
            if reader.service.repo_ui().get(&key).initial_commit_limit == limit {
                return;
            }
            support::settle().await;
            support::sleep(5).await;
        }
    }
    panic!("the file watcher never reported a change");
}

fn read_json(path: PathBuf) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn concurrent_instances_see_each_other_writes_via_watch() {
    run(|spawn| async move {
        let dir = temp_dir("gitaverse app state ");
        let a = open(&dir, &spawn);
        let b = open(&dir, &spawn);
        assert!(a.service.load(&o()).await.is_ok());
        assert!(b.service.load(&o()).await.is_ok());
        until_watching(&a, &b).await;
        until_watching(&b, &a).await;

        assert!(
            a.service
                .recents()
                .touch("/work/my repo", None, &o())
                .await
                .is_ok()
        );
        eventually(|| {
            b.service
                .recents()
                .list()
                .first()
                .is_some_and(|r| r.path == "/work/my repo")
        })
        .await;
        assert!(
            lock(&b.events)
                .iter()
                .any(|k| k.contains(&AppStateKey::Recents))
        );

        let tab = OpenTab {
            repo_path: "/work/my repo".to_owned(),
            alias: None,
            worktree_group: None,
            order: 0,
            kind: gitaverse_application::OpenTabKind::Repo,
            view: None,
        };
        assert!(b.service.tabs().set(&[tab], &o()).await.is_ok());
        eventually(|| a.service.tabs().list().len() == 1).await;
        assert_eq!(a.service.tabs().list()[0].repo_path, "/work/my repo");

        // The adapter's cross-process write is read-then-rename, so truly simultaneous writes to
        // one document can lose an update; the instances take turns on a key and overlap on
        // different keys.
        assert!(a.service.favourites().add("/fa", &o()).await.is_ok());
        eventually(|| {
            b.service
                .favourites()
                .list()
                .iter()
                .any(|f| f.path == "/fa")
        })
        .await;
        let patch = PerRepoUiStatePatch {
            initial_commit_limit: Some(600),
            ..PerRepoUiStatePatch::default()
        };
        let (fb, ui) = futures_lite::future::zip(
            b.service.favourites().add("/fb", &o()),
            a.service.repo_ui().update("/work/my repo", &patch, &o()),
        )
        .await;
        assert!(fb.is_ok());
        assert!(ui.is_ok());
        eventually(|| a.service.favourites().list().len() == 2).await;
        let paths: Vec<String> = a
            .service
            .favourites()
            .list()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(paths, ["/fa", "/fb"]);
        eventually_within(15_000, || {
            b.service
                .repo_ui()
                .get("/work/my repo")
                .initial_commit_limit
                == 600
        })
        .await;
        drop((a, b));
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn a_new_instance_restores_what_an_earlier_one_persisted() {
    run(|spawn| async move {
        let dir = temp_dir("gitaverse app state ");
        let first = open(&dir, &spawn);
        first.service.load(&o()).await.unwrap();
        first
            .service
            .recents()
            .touch("C:\\Users\\Ana\\repo", None, &o())
            .await
            .unwrap();
        first
            .service
            .repo_ui()
            .update(
                "k",
                &PerRepoUiStatePatch {
                    hidden_refs: Some(vec!["refs/heads/x".to_owned()]),
                    ..PerRepoUiStatePatch::default()
                },
                &o(),
            )
            .await
            .unwrap();
        drop(first);
        let second = open(&dir, &spawn);
        assert!(second.service.load(&o()).await.is_ok());
        assert_eq!(
            second.service.recents().list()[0].path,
            "C:\\Users\\Ana\\repo"
        );
        assert_eq!(
            second.service.repo_ui().get("k").hidden_refs,
            ["refs/heads/x"]
        );
        drop(second);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn upgrades_a_legacy_v0_file_on_disk_and_persists_the_upgrade() {
    run(|spawn| async move {
        let dir = temp_dir("gitaverse app state ");
        std::fs::create_dir_all(dir.join("appstate")).unwrap();
        std::fs::write(
            dir.join("appstate").join("recents.json"),
            json!({ "version": 4, "doc": ["/old/one", { "path": "/old/two", "lastOpened": 77 }] })
                .to_string(),
        )
        .unwrap();
        let i = open(&dir, &spawn);
        assert!(i.service.load(&o()).await.is_ok());
        let list = serde_json::to_value(i.service.recents().list()).unwrap();
        assert_eq!(
            list,
            json!([
                { "path": "/old/one", "lastOpenedAt": 0, "missing": false },
                { "path": "/old/two", "lastOpenedAt": 77, "missing": false },
            ])
        );
        let on_disk = read_json(dir.join("appstate").join("recents.json"));
        assert_eq!(on_disk["version"], 5);
        assert_eq!(on_disk["doc"]["schemaVersion"], 1);
        let backup = read_json(dir.join("appstate").join("recents.v0.bak.json"));
        assert_eq!(
            backup["doc"],
            json!(["/old/one", { "path": "/old/two", "lastOpened": 77 }])
        );
        drop(i);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn quarantines_a_schema_invalid_file_next_to_the_original_and_keeps_working() {
    run(|spawn| async move {
        let dir = temp_dir("gitaverse app state ");
        std::fs::create_dir_all(dir.join("appstate")).unwrap();
        std::fs::write(
            dir.join("appstate").join("tabs.json"),
            json!({ "version": 1, "doc": { "schemaVersion": 1, "items": "nope" } }).to_string(),
        )
        .unwrap();
        let i = open(&dir, &spawn);
        let r = i.service.load(&o()).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError);
        let files: Vec<String> = std::fs::read_dir(dir.join("appstate"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            files.iter().any(|f| f.starts_with("tabs.corrupt-")),
            "{files:?}"
        );
        let tab = OpenTab {
            repo_path: "/a b".to_owned(),
            alias: None,
            worktree_group: None,
            order: 0,
            kind: gitaverse_application::OpenTabKind::Repo,
            view: None,
        };
        assert!(i.service.tabs().set(&[tab], &o()).await.is_ok());
        let on_disk = read_json(dir.join("appstate").join("tabs.json"));
        assert_eq!(on_disk["version"], 2);
        assert_eq!(on_disk["doc"]["items"].as_array().unwrap().len(), 1);
        drop(i);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn reports_a_file_that_is_not_json_as_parse_error() {
    run(|spawn| async move {
        let dir = temp_dir("gitaverse app state ");
        std::fs::create_dir_all(dir.join("appstate")).unwrap();
        std::fs::write(dir.join("appstate").join("favourites.json"), "{broken").unwrap();
        let i = open(&dir, &spawn);
        let r = i.service.load(&o()).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError);
        let w = i.service.favourites().add("/x", &o()).await;
        assert_eq!(w.unwrap_err().code(), ErrorCode::ParseError);
        assert_eq!(
            std::fs::read_to_string(dir.join("appstate").join("favourites.json")).unwrap(),
            "{broken"
        );
        drop(i);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// Rust addition (F-020): `tabs` version 1 files are upgraded to version 2 on disk, beside a
/// backup of the version 1 file.
#[test]
fn a_v1_tabs_file_is_upgraded_to_v2_with_a_backup() {
    run(|spawn| async move {
        let dir = temp_dir("gitaverse app state ");
        std::fs::create_dir_all(dir.join("appstate")).unwrap();
        let v1 = json!({ "schemaVersion": 1, "items": [
            { "repoPath": "/home/ana/shop", "order": 0 },
            { "repoPath": "/home/ana/notes", "alias": "Notes", "order": 1 }
        ] });
        std::fs::write(
            dir.join("appstate").join("tabs.json"),
            json!({ "version": 3, "doc": v1 }).to_string(),
        )
        .unwrap();
        let i = open(&dir, &spawn);
        assert!(i.service.load(&o()).await.is_ok());
        let paths: Vec<String> = i
            .service
            .tabs()
            .list()
            .into_iter()
            .map(|t| t.repo_path)
            .collect();
        assert_eq!(paths, ["/home/ana/shop", "/home/ana/notes"]);
        let on_disk = read_json(dir.join("appstate").join("tabs.json"));
        assert_eq!(on_disk["doc"]["schemaVersion"], 2);
        // Repository tabs keep the version 1 shape: no `kind` (it defaults to `repo`).
        let items = on_disk["doc"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|t| t.get("kind").is_none()));
        let backup = read_json(dir.join("appstate").join("tabs.v1.bak.json"));
        assert_eq!(backup["doc"], v1);
        drop(i);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

fn peek_options(app_data: &Path, spawn: &Spawner) -> gitaverse_host::CoreOptions {
    let mut options = gitaverse_host::CoreOptions::new(Arc::clone(spawn));
    options.app_data_dir = Some(app_data.to_path_buf());
    options
}

fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

/// Rust addition (F-020): the desktop reads the window document before the core starts.
#[test]
fn peek_reads_the_window_document_without_writing() {
    run(|spawn| async move {
        let app_data = temp_dir("gitaverse peek ");
        let docs = app_data.join("state").join("appstate");
        std::fs::create_dir_all(&docs).unwrap();
        let window = json!({ "schemaVersion": 1,
            "geometry": { "x": 20, "y": 30, "width": 1300, "height": 800, "mode": "maximized" },
            "layout": { "theme": "light", "leftOpen": false } });
        std::fs::write(
            docs.join("window.json"),
            json!({ "version": 4, "doc": window }).to_string(),
        )
        .unwrap();
        // A version 1 tabs file is upgraded in memory only.
        std::fs::write(
            docs.join("tabs.json"),
            json!({ "version": 1, "doc": { "schemaVersion": 1, "items": [{ "repoPath": "/home/ana/a", "order": 0 }] } })
                .to_string(),
        )
        .unwrap();
        let before = listing(&docs);
        let options = peek_options(&app_data, &spawn);
        let doc = gitaverse_host::peek_app_state(&options, AppStateKey::Window)
            .await
            .unwrap()
            .unwrap();
        let gitaverse_application::AppStateDocument::Window(w) = doc else {
            panic!("not the window");
        };
        let geometry = w.geometry.unwrap();
        assert_eq!((geometry.x, geometry.width), (20, 1300));
        assert_eq!(geometry.mode, gitaverse_application::WindowMode::Maximized);
        assert!(!w.layout.left_open);
        assert_eq!(w.layout.theme, gitaverse_application::ThemeName::Light);
        let tabs = gitaverse_host::peek_app_state(&options, AppStateKey::Tabs)
            .await
            .unwrap()
            .unwrap();
        let gitaverse_application::AppStateDocument::Tabs(t) = tabs else {
            panic!("not tabs");
        };
        assert_eq!(t.schema_version, 2);
        assert_eq!(listing(&docs), before);
        let _ = std::fs::remove_dir_all(&app_data);
    });
}

/// Rust addition (F-020).
#[test]
fn peek_answers_none_without_a_document() {
    run(|spawn| async move {
        let app_data = temp_dir("gitaverse peek ");
        let options = peek_options(&app_data, &spawn);
        let doc = gitaverse_host::peek_app_state(&options, AppStateKey::Window)
            .await
            .unwrap();
        assert_eq!(doc, None);
        assert!(!app_data.join("state").join("appstate").exists());
        let _ = std::fs::remove_dir_all(&app_data);
    });
}
