//! Port of `store/json-file-document-store.int.test.ts`: the store with the real watcher and a
//! second process.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures_lite::future::block_on;
use gitaverse_adapter_os::{JsonFileDocumentStore, OsFileSystem, OsFileWatcher, OsProcessSpawner};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{DocumentStorePort, FileWatcherPort, ProcessSpawnerPort, ProcessSpec};
use serde_json::json;

const CHILD: &str = env!("CARGO_BIN_EXE_gitaverse-os-test-child");

fn o() -> CallOptions {
    CallOptions::default()
}

#[test]
fn notifies_when_another_process_writes_the_document_through_its_own_store() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap().join("app data");
    let watcher: Arc<dyn FileWatcherPort> = Arc::new(OsFileWatcher::new());
    let store = JsonFileDocumentStore::with_os_file_system(
        &dir,
        Arc::new(OsFileSystem::new()),
        Some(watcher),
    );
    assert_eq!(
        block_on(store.write("settings", &json!({"theme": "dark"}), None, &o())).unwrap(),
        1
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let w = store.watch(
        "settings",
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }),
    );
    // The other process does what a second store instance does: an atomic replace.
    let file = dir.join("settings.json");
    // Each replace differs (trailing spaces): a replace that lands before the watch has taken
    // its first fingerprint is the baseline, and only a later, different one is a change.
    let spec = |round: usize| ProcessSpec {
        executable: PathBuf::from(CHILD),
        args: vec![
            "replace".into(),
            file.to_string_lossy().into_owned(),
            format!(
                r#"{{"version":2,"doc":{{"theme":"light"}}}}{}"#,
                " ".repeat(round)
            ),
        ],
        env: BTreeMap::new(),
        ..ProcessSpec::default()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut attempts = 0;
    while calls.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "no external change notification");
        if attempts % 10 == 0 {
            let child = OsProcessSpawner::new()
                .spawn(&spec(attempts / 10), &o())
                .unwrap();
            assert_eq!(block_on(child.exit).code, Some(0));
        }
        attempts += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        block_on(store.read("settings", &o())).unwrap().unwrap().doc,
        json!({"theme": "light"})
    );
    let stale = block_on(store.write("settings", &json!({"theme": "mine"}), Some(1), &o()));
    assert_eq!(stale.unwrap_err().code(), ErrorCode::Stale);
    // Our own write notifies exactly once even though the watcher sees it too.
    let before = calls.load(Ordering::SeqCst);
    block_on(store.write("settings", &json!({"theme": "mine"}), Some(2), &o())).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    drop(w);
}

#[test]
fn appended_journal_lines_survive_a_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("store");
    let a = JsonFileDocumentStore::with_os_file_system(&dir, Arc::new(OsFileSystem::new()), None);
    for i in 0..100 {
        block_on(a.append_line("undo-journal/repo", &json!({ "i": i }).to_string(), &o())).unwrap();
    }
    let b = JsonFileDocumentStore::with_os_file_system(&dir, Arc::new(OsFileSystem::new()), None);
    let lines = block_on(b.read_lines("undo-journal/repo", &o())).unwrap();
    assert_eq!(lines.len(), 100);
    assert_eq!(lines[99], r#"{"i":99}"#);
}
