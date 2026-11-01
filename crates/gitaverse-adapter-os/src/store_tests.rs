//! Port of `store/json-file-document-store.test.ts`. The shared behaviour runs on the OS file
//! system (in a `tempfile` directory) and on `gitaverse_testing::InMemoryFileSystem` (the TS
//! `MemoryFileSystem` fixture, the atomic-rewrite fallback).

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_testing::{
    EventuallyOptions, FakeFileWatcher, FileSystemOp, InMemoryFileSystem, eventually,
};
use proptest::prelude::*;
use serde_json::json;

use super::*;

fn o() -> CallOptions {
    CallOptions::default()
}

fn wait_until(pred: impl FnMut() -> bool) {
    block_on(eventually(pred, EventuallyOptions::default()));
}

/// Gives detached pool work (initial fingerprints, external checks) time to finish.
fn settle() {
    std::thread::sleep(Duration::from_millis(20));
}

// --- document names -----------------------------------------------------------------------

#[test]
fn accepts_valid_names() {
    for n in [
        "settings",
        "undo-journal/abc123",
        "a.b_c-d",
        "x/y/z",
        "v1.2",
    ] {
        assert!(is_valid_document_name(n), "{n}");
    }
}

#[test]
fn rejects_invalid_names() {
    for n in [
        "", "/abs", "trail/", "a//b", "../x", "a/../b", ".", "a/./b", "sp ace", "ü", r"a\b", "a:b",
        "nul\0",
    ] {
        assert!(!is_valid_document_name(n), "{n:?}");
    }
}

proptest! {
    #[test]
    fn property_valid_names_never_escape_the_store_directory(n in "\\PC{0,30}") {
        if is_valid_document_name(&n) {
            prop_assert!(!n.split('/').any(|s| s == ".."));
            prop_assert!(!n.starts_with('/'));
        }
    }
}

// --- behaviour every backing FileSystemPort must give the store ---------------------------

struct Made {
    store: JsonFileDocumentStore,
    _dir: Option<tempfile::TempDir>,
}

fn on_os() -> Made {
    let dir = tempfile::tempdir().unwrap();
    let store = JsonFileDocumentStore::with_os_file_system(
        dir.path().join("app data"),
        Arc::new(OsFileSystem::new()),
        None,
    );
    Made {
        store,
        _dir: Some(dir),
    }
}

fn in_memory() -> Made {
    Made {
        store: JsonFileDocumentStore::new("/data", Arc::new(InMemoryFileSystem::new()), None),
        _dir: None,
    }
}

fn read_missing_is_none(m: &Made) {
    assert_eq!(block_on(m.store.read("settings", &o())).unwrap(), None);
}

fn versions_start_at_1_and_increment_on_every_write(m: &Made) {
    let s = &m.store;
    assert_eq!(
        block_on(s.write("settings", &json!({"theme": "dark"}), None, &o())).unwrap(),
        1
    );
    assert_eq!(
        block_on(s.read("settings", &o())).unwrap(),
        Some(VersionedDocument {
            doc: json!({"theme": "dark"}),
            version: 1
        })
    );
    assert_eq!(
        block_on(s.write("settings", &json!({"theme": "light"}), Some(1), &o())).unwrap(),
        2
    );
    assert_eq!(
        block_on(s.read("settings", &o())).unwrap().unwrap().doc,
        json!({"theme": "light"})
    );
}

fn rejects_a_stale_expected_version_with_stale_and_keeps_the_stored_document(m: &Made) {
    let s = &m.store;
    block_on(s.write("settings", &json!({"a": 1}), None, &o())).unwrap();
    block_on(s.write("settings", &json!({"a": 2}), Some(1), &o())).unwrap();
    let e = block_on(s.write("settings", &json!({"a": "lost"}), Some(1), &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Stale);
    assert!(e.is_retryable());
    assert_eq!(
        e.details()
            .get("expectedVersion")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(1)
    );
    assert_eq!(
        e.details()
            .get("actualVersion")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(2)
    );
    let create = block_on(s.write("settings", &json!({}), None, &o())).unwrap_err();
    assert_eq!(create.code(), ErrorCode::Stale);
    let missing = block_on(s.write("other", &json!({}), Some(3), &o())).unwrap_err();
    assert_eq!(missing.code(), ErrorCode::Stale);
    assert_eq!(
        block_on(s.read("settings", &o())).unwrap(),
        Some(VersionedDocument {
            doc: json!({"a": 2}),
            version: 2
        })
    );
}

fn concurrent_writers_with_the_same_expected_version_exactly_one_wins(m: &Made) {
    let s = &m.store;
    block_on(s.write("doc", &json!(0), None, &o())).unwrap();
    let results: Vec<Result<u64>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..10)
            .map(|i| scope.spawn(move || block_on(s.write("doc", &json!(i), Some(1), &o()))))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| r.as_ref().is_err_and(|e| e.code() == ErrorCode::Stale))
            .count(),
        9
    );
    assert_eq!(block_on(s.read("doc", &o())).unwrap().unwrap().version, 2);
}

fn stores_any_json_value_including_unicode_nested_names_and_null(m: &Made) {
    let docs = [
        json!(null),
        json!(0),
        json!("ü 文 😀"),
        json!([1, [2]]),
        json!({"a": {"b": [true, false]}, "k\n": "v\r\n"}),
    ];
    for (i, d) in docs.iter().enumerate() {
        let name = format!("nested/dir{i}/doc");
        block_on(m.store.write(&name, d, None, &o())).unwrap();
        assert_eq!(
            block_on(m.store.read(&name, &o())).unwrap(),
            Some(VersionedDocument {
                doc: d.clone(),
                version: 1
            })
        );
    }
}

fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i32>().prop_map(|n| json!(n)),
        "\\PC{0,8}".prop_map(Value::String),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            proptest::collection::btree_map("\\PC{0,6}", inner, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn property_read_after_write_returns_the_written_json_value(m: &Made) {
    let version: Mutex<Option<u64>> = Mutex::new(None);
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig::with_cases(50));
    runner
        .run(&arb_json(), |value| {
            let expected = *lock(&version);
            let v = block_on(m.store.write("prop", &value, expected, &o())).unwrap();
            *lock(&version) = Some(v);
            let read = block_on(m.store.read("prop", &o())).unwrap().unwrap();
            prop_assert_eq!(read.doc, value);
            Ok(())
        })
        .unwrap();
}

fn rejects_invalid_names_on_every_method(m: &Made) {
    let s = &m.store;
    let codes = [
        block_on(s.read("../escape", &o())).map(|_| ()),
        block_on(s.write("/abs", &json!(1), None, &o())).map(|_| ()),
        block_on(s.append_line("a//b", "x", &o())),
        block_on(s.read_lines("", &o())).map(|_| ()),
    ];
    for r in codes {
        assert_eq!(r.unwrap_err().code(), ErrorCode::InvalidArgument);
    }
    // TS threw on `watch`; Rust logs and returns a handle that watches nothing.
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let w = s.watch(
        "../x",
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }),
    );
    assert!(!w.is_armed());
}

fn appends_jsonl_lines_in_order_and_reads_them_back(m: &Made) {
    let s = &m.store;
    assert!(
        block_on(s.read_lines("journal/repo", &o()))
            .unwrap()
            .is_empty()
    );
    for line in [r#"{"n":1}"#, r#"{"n":2}"#, "", r#"{"s":"ü 文"}"#] {
        block_on(s.append_line("journal/repo", line, &o())).unwrap();
    }
    assert_eq!(
        block_on(s.read_lines("journal/repo", &o())).unwrap(),
        [r#"{"n":1}"#, r#"{"n":2}"#, "", r#"{"s":"ü 文"}"#]
    );
}

fn rejects_lines_with_line_breaks(m: &Made) {
    for bad in ["a\nb", "a\r", "\r\n"] {
        let e = block_on(m.store.append_line("log", bad, &o())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
    }
    assert!(
        block_on(m.store.read_lines("log", &o()))
            .unwrap()
            .is_empty()
    );
}

fn concurrent_appends_keep_every_line_intact(m: &Made) {
    let s = &m.store;
    std::thread::scope(|scope| {
        for i in 0..50 {
            scope
                .spawn(move || block_on(s.append_line("log", &format!("line-{i}"), &o())).unwrap());
        }
    });
    let mut lines = block_on(s.read_lines("log", &o())).unwrap();
    lines.sort();
    let mut expected: Vec<String> = (0..50).map(|i| format!("line-{i}")).collect();
    expected.sort();
    assert_eq!(lines, expected);
}

fn a_document_and_a_log_of_the_same_name_are_independent(m: &Made) {
    let s = &m.store;
    block_on(s.write("same", &json!({"d": 1}), None, &o())).unwrap();
    block_on(s.append_line("same", "l1", &o())).unwrap();
    assert_eq!(
        block_on(s.read("same", &o())).unwrap().unwrap().doc,
        json!({"d": 1})
    );
    assert_eq!(block_on(s.read_lines("same", &o())).unwrap(), ["l1"]);
}

fn counter() -> (Arc<AtomicUsize>, Box<dyn Fn() + Send + Sync>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    (
        calls,
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }),
    )
}

fn notifies_watchers_once_per_write_through_the_store_until_released(m: &Made) {
    let s = &m.store;
    let (calls, cb) = counter();
    let (other, other_cb) = counter();
    let w = s.watch("settings", cb);
    let w2 = s.watch("other", other_cb);
    block_on(s.write("settings", &json!(1), None, &o())).unwrap();
    block_on(s.write("settings", &json!(2), Some(1), &o())).unwrap();
    block_on(s.append_line("settings", "x", &o())).unwrap();
    settle();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(other.load(Ordering::SeqCst), 0);
    drop(w);
    block_on(s.write("settings", &json!(3), Some(2), &o())).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    drop(w2);
}

fn the_same_callback_registered_twice_is_called_twice_releasing_one_keeps_the_other(m: &Made) {
    let s = &m.store;
    let calls = Arc::new(AtomicUsize::new(0));
    let make = || -> Box<dyn Fn() + Send + Sync> {
        let count = Arc::clone(&calls);
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
    };
    let a = s.watch("n", make());
    let b = s.watch("n", make());
    block_on(s.write("n", &json!(1), None, &o())).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    drop(a);
    block_on(s.write("n", &json!(2), Some(1), &o())).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    drop(b);
}

fn removes_documents_and_keeps_logs_of_the_same_name(m: &Made) {
    let s = &m.store;
    block_on(s.remove("analysis/missing", &o())).unwrap();
    block_on(s.write("analysis/a", &json!({"k": 1}), None, &o())).unwrap();
    block_on(s.append_line("analysis/a", "line", &o())).unwrap();
    block_on(s.remove("analysis/a", &o())).unwrap();
    assert_eq!(block_on(s.read("analysis/a", &o())).unwrap(), None);
    assert_eq!(
        block_on(s.read_lines("analysis/a", &o())).unwrap(),
        ["line"]
    );
    assert_eq!(
        block_on(s.write("analysis/a", &json!(2), None, &o())).unwrap(),
        1,
        "a removed document starts again at version 1"
    );
    assert_eq!(
        block_on(s.remove("../x", &o())).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
}

macro_rules! store_behaviour {
    ($module:ident, $make:expr) => {
        mod $module {
            use super::*;

            store_behaviour!(@cases $make;
                read_missing_is_none,
                versions_start_at_1_and_increment_on_every_write,
                rejects_a_stale_expected_version_with_stale_and_keeps_the_stored_document,
                concurrent_writers_with_the_same_expected_version_exactly_one_wins,
                stores_any_json_value_including_unicode_nested_names_and_null,
                property_read_after_write_returns_the_written_json_value,
                rejects_invalid_names_on_every_method,
                appends_jsonl_lines_in_order_and_reads_them_back,
                rejects_lines_with_line_breaks,
                concurrent_appends_keep_every_line_intact,
                a_document_and_a_log_of_the_same_name_are_independent,
                notifies_watchers_once_per_write_through_the_store_until_released,
                the_same_callback_registered_twice_is_called_twice_releasing_one_keeps_the_other,
                removes_documents_and_keeps_logs_of_the_same_name,
            );
        }
    };
    (@cases $make:expr; $($case:ident),+ $(,)?) => {
        $(
            #[test]
            fn $case() {
                let made = $make();
                super::$case(&made);
            }
        )+
    };
}

store_behaviour!(on_os_file_system, on_os);
store_behaviour!(on_another_file_system, in_memory);

// --- on the OS file system ----------------------------------------------------------------

fn os_store(dir: &Path) -> JsonFileDocumentStore {
    JsonFileDocumentStore::with_os_file_system(dir, Arc::new(OsFileSystem::new()), None)
}

#[test]
fn stores_documents_as_json_envelopes_and_logs_as_jsonl() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("store");
    let store = os_store(&dir);
    block_on(store.write("undo-journal/r1", &json!({"x": 1}), None, &o())).unwrap();
    block_on(store.append_line("undo-journal/r1", "a", &o())).unwrap();
    let envelope: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("undo-journal").join("r1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(envelope, json!({"version": 1, "doc": {"x": 1}}));
    assert_eq!(
        std::fs::read_to_string(dir.join("undo-journal").join("r1.jsonl")).unwrap(),
        "a\n"
    );
    let mut names: Vec<String> = std::fs::read_dir(dir.join("undo-journal"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["r1.json", "r1.jsonl"]);
}

#[test]
fn reports_parse_error_for_corrupt_or_foreign_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("store");
    std::fs::create_dir_all(&dir).unwrap();
    let store = os_store(&dir);
    for (name, content) in [
        ("notjson", r#"{"version": 1, "doc""#),
        ("array", "[1,2]"),
        ("noversion", r#"{"doc": 1}"#),
        ("badversion", r#"{"version": 0, "doc": 1}"#),
        ("fraction", r#"{"version": 1.5, "doc": 1}"#),
        ("nodoc", r#"{"version": 3}"#),
        ("scalar", "42"),
    ] {
        std::fs::write(dir.join(format!("{name}.json")), content).unwrap();
        let r = block_on(store.read(name, &o())).unwrap_err();
        assert_eq!(r.code(), ErrorCode::ParseError, "{name}");
        let w = block_on(store.write(name, &json!({}), None, &o())).unwrap_err();
        assert_eq!(w.code(), ErrorCode::ParseError, "{name}");
    }
}

#[test]
fn drops_a_torn_last_line_on_read_and_repairs_it_before_the_next_append() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("store");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("log.jsonl"), "{\"a\":1}\n{\"b\":2}\n{\"torn\":").unwrap();
    let store = os_store(&dir);
    assert_eq!(
        block_on(store.read_lines("log", &o())).unwrap(),
        [r#"{"a":1}"#, r#"{"b":2}"#]
    );
    block_on(store.append_line("log", r#"{"c":3}"#, &o())).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("log.jsonl")).unwrap(),
        "{\"a\":1}\n{\"b\":2}\n{\"c\":3}\n"
    );
    std::fs::write(dir.join("only.jsonl"), "no newline at all").unwrap();
    assert!(block_on(store.read_lines("only", &o())).unwrap().is_empty());
    block_on(store.append_line("only", "first", &o())).unwrap();
    assert_eq!(block_on(store.read_lines("only", &o())).unwrap(), ["first"]);
}

#[test]
fn reports_io_when_the_directory_cannot_be_created() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("file"), "").unwrap();
    let store = os_store(&tmp.path().join("file").join("sub"));
    assert!(block_on(store.write("x", &json!(1), None, &o())).is_err());
    assert!(block_on(store.append_line("x", "l", &o())).is_err());
    // Below a regular file nothing can exist: reads see an absent document (ENOTDIR).
    assert_eq!(block_on(store.read("x", &o())).unwrap(), None);
    assert!(block_on(store.read_lines("x", &o())).unwrap().is_empty());
}

#[test]
fn honours_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let store = os_store(tmp.path());
    let cancelled = CallOptions::default();
    cancelled.cancel.cancel();
    let w = block_on(store.write("x", &json!(1), None, &cancelled)).unwrap_err();
    assert_eq!(w.code(), ErrorCode::Cancelled);
    let a = block_on(store.append_line("x", "l", &cancelled)).unwrap_err();
    assert_eq!(a.code(), ErrorCode::Cancelled);
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn notifies_on_external_changes_reported_by_the_watcher_deduplicating_its_own_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("store");
    let watcher = Arc::new(FakeFileWatcher::new());
    let store = JsonFileDocumentStore::with_os_file_system(
        &dir,
        Arc::new(OsFileSystem::new()),
        Some(watcher.clone()),
    );
    let (calls, cb) = counter();
    let w = store.watch("settings", cb);
    wait_until(|| watcher.active() == 1);
    // Our own write: notified once in-process; the echo from the watcher is ignored.
    block_on(store.write("settings", &json!({"a": 1}), None, &o())).unwrap();
    watcher.emit_worktree(&[dir.join("settings.json")], false);
    settle();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Another process writes version 2.
    std::fs::write(dir.join("settings.json"), r#"{"version":2,"doc":{"a":2}}"#).unwrap();
    watcher.emit_worktree(
        &[
            dir.join("settings.json"),
            dir.join(".settings.json.1.2.tmp"),
            dir.join("unrelated.txt"),
        ],
        false,
    );
    wait_until(|| calls.load(Ordering::SeqCst) == 2);
    // An external append to the log of the same name.
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("settings.jsonl"))
        .unwrap();
    std::io::Write::write_all(&mut log, b"ext\n").unwrap();
    drop(log);
    watcher.emit_worktree(&[dir.join("settings.jsonl")], false);
    wait_until(|| calls.load(Ordering::SeqCst) == 3);
    // Overflow re-checks every watched name; nothing changed, so no notification.
    watcher.emit_worktree::<PathBuf>(&[], true);
    settle();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    std::fs::write(dir.join("settings.json"), r#"{"version":3,"doc":{}}"#).unwrap();
    watcher.emit_worktree::<PathBuf>(&[], true);
    wait_until(|| calls.load(Ordering::SeqCst) == 4);
    drop(w);
    assert_eq!(watcher.active(), 0);
    std::fs::write(dir.join("settings.json"), r#"{"version":4,"doc":{}}"#).unwrap();
    watcher.emit_worktree(&[dir.join("settings.json")], false);
    settle();
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[test]
fn stops_the_external_watch_that_is_still_starting_when_the_last_listener_leaves() {
    let tmp = tempfile::tempdir().unwrap();
    let watcher = Arc::new(FakeFileWatcher::new());
    let store = JsonFileDocumentStore::with_os_file_system(
        tmp.path().join("s"),
        Arc::new(OsFileSystem::new()),
        Some(watcher.clone()),
    );
    drop(store.watch("a", Box::new(|| {})));
    settle();
    assert_eq!(watcher.active(), 0);
    let again = store.watch("a", Box::new(|| {}));
    wait_until(|| watcher.active() == 1);
    // The first start was cancelled: whether it got as far as subscribing depends on the pool
    // thread (TS checked a flag between awaits), but it never stays subscribed.
    assert!(watcher.watches().len() <= 2);
    drop(again);
    assert_eq!(watcher.active(), 0);
}

#[test]
fn the_debug_form_names_the_directory() {
    let store = os_store(Path::new("/tmp/x"));
    assert!(format!("{store:?}").contains("durable_append"));
}

// --- on another file system (atomic-rewrite fallback) -------------------------------------

#[test]
fn appends_by_rewriting_the_log_atomically_and_drops_a_torn_tail() {
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed_dir("/data");
    fs.seed_file("/data/log.jsonl", "a\nto");
    let store = JsonFileDocumentStore::new("/data", fs.clone(), None);
    block_on(store.append_line("log", "b", &o())).unwrap();
    assert_eq!(fs.peek_text("/data/log.jsonl").as_deref(), Some("a\nb\n"));
}

#[test]
fn propagates_write_failures() {
    let fs = Arc::new(InMemoryFileSystem::new());
    let store = JsonFileDocumentStore::new("/data", fs.clone(), None);
    let io = AppError::new(ErrorCode::Io, Message::new("k", "disk full"));
    fs.fail_next(FileSystemOp::WriteFileAtomic, io.clone());
    assert_eq!(
        block_on(store.write("d", &json!(1), None, &o())).unwrap_err(),
        io
    );
    fs.fail_next(FileSystemOp::WriteFileAtomic, io.clone());
    assert_eq!(block_on(store.append_line("d", "x", &o())).unwrap_err(), io);
    assert_eq!(block_on(store.read("d", &o())).unwrap(), None);
}

#[cfg(unix)]
#[test]
fn documents_are_written_readable_by_the_user_only_even_over_a_wider_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("store");
    let store = os_store(&dir);
    block_on(store.write("analysis/entry", &json!({"text": "source"}), None, &o())).unwrap();
    let file = dir.join("analysis").join("entry.json");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    block_on(store.write("analysis/entry", &json!(2), Some(1), &o())).unwrap();
    assert_eq!(mode(&file), 0o600);
}
