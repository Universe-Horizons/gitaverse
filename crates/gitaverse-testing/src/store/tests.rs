//! Port of `store/in-memory-document-store.test.ts`.

use gitaverse_kernel::CancellationToken;
use serde_json::json;
use smol::block_on;

use super::*;

fn o() -> CallOptions {
    CallOptions::default()
}

fn read(s: &InMemoryDocumentStore, name: &str) -> Result<Option<VersionedDocument>> {
    block_on(s.read(name, &o()))
}

fn write(s: &InMemoryDocumentStore, name: &str, doc: &Value, expected: Option<u64>) -> Result<u64> {
    block_on(s.write(name, doc, expected, &o()))
}

fn append(s: &InMemoryDocumentStore, name: &str, line: &str) -> Result<()> {
    block_on(s.append_line(name, line, &o()))
}

fn lines(s: &InMemoryDocumentStore, name: &str) -> Result<Vec<String>> {
    block_on(s.read_lines(name, &o()))
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected Err").code()
}

fn counter() -> (Arc<AtomicU64>, Box<dyn Fn() + Send + Sync>) {
    let n = Arc::new(AtomicU64::new(0));
    let m = Arc::clone(&n);
    (
        n,
        Box::new(move || {
            m.fetch_add(1, Ordering::SeqCst);
        }),
    )
}

fn w(name: &str, version: u64) -> StoreWrite {
    StoreWrite {
        name: name.to_owned(),
        version,
    }
}

#[test]
fn reads_null_for_a_missing_document() {
    let s = InMemoryDocumentStore::new();
    assert_eq!(read(&s, "settings").unwrap(), None);
    assert_eq!(s.version("settings"), None);
}

#[test]
fn creates_with_expected_version_null_and_bumps_the_version_on_every_write_cas() {
    let s = InMemoryDocumentStore::new();
    assert_eq!(
        write(&s, "settings", &json!({"theme": "dark"}), None).unwrap(),
        1
    );
    assert_eq!(
        write(&s, "settings", &json!({"theme": "light"}), Some(1)).unwrap(),
        2
    );
    assert_eq!(
        read(&s, "settings").unwrap(),
        Some(VersionedDocument {
            doc: json!({"theme": "light"}),
            version: 2
        })
    );
    assert_eq!(s.writes(), [w("settings", 1), w("settings", 2)]);
}

#[test]
fn refuses_a_stale_expected_version_with_stale_and_keeps_the_stored_document() {
    let s = InMemoryDocumentStore::new();
    write(&s, "d", &json!({"v": 1}), None).unwrap();
    let stale = write(&s, "d", &json!({"v": "lost"}), None).unwrap_err();
    assert_eq!(stale.code(), ErrorCode::Stale);
    assert_eq!(
        stale.details().get("expectedVersion"),
        Some(&gitaverse_kernel::DetailValue::Null)
    );
    assert_eq!(
        stale
            .details()
            .get("currentVersion")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(1)
    );
    assert_eq!(
        code(write(&s, "d", &json!({"v": "lost"}), Some(7))),
        ErrorCode::Stale
    );
    assert_eq!(
        code(write(&s, "new", &json!({}), Some(1))),
        ErrorCode::Stale
    );
    assert_eq!(read(&s, "d").unwrap().unwrap().doc, json!({"v": 1}));
}

#[test]
fn two_writers_racing_on_the_same_version_exactly_one_wins() {
    let s = InMemoryDocumentStore::new();
    write(&s, "j", &json!([]), None).unwrap();
    let (a_doc, b_doc) = (json!(["a"]), json!(["b"]));
    let o = o();
    let (a, b) = block_on(futures_lite::future::zip(
        s.write("j", &a_doc, Some(1), &o),
        s.write("j", &b_doc, Some(1), &o),
    ));
    assert_eq!([a.is_ok(), b.is_ok()].iter().filter(|x| **x).count(), 1);
    assert_eq!(s.version("j"), Some(2));
}

#[test]
fn returns_fresh_copies_callers_never_share_objects_with_the_store() {
    let s = InMemoryDocumentStore::new();
    let mut doc = json!({"list": [1, 2]});
    write(&s, "d", &doc, None).unwrap();
    doc["list"].as_array_mut().unwrap().push(json!(3));
    let mut read1 = read(&s, "d").unwrap().unwrap();
    assert_eq!(read1.doc, json!({"list": [1, 2]}));
    read1.doc["list"] = json!([]);
    assert_eq!(read(&s, "d").unwrap().unwrap().doc, json!({"list": [1, 2]}));
}

#[test]
fn accepts_json_primitives_and_unicode() {
    let s = InMemoryDocumentStore::new();
    write(&s, "n", &Value::Null, None).unwrap();
    write(&s, "s", &json!("héllo 😀"), None).unwrap();
    assert_eq!(read(&s, "n").unwrap().unwrap().doc, Value::Null);
    assert_eq!(read(&s, "s").unwrap().unwrap().doc, json!("héllo 😀"));
}

#[test]
fn reports_parse_error_for_stored_invalid_json() {
    let s = InMemoryDocumentStore::new();
    s.seed_raw("broken", "{\"truncated\":", 3);
    assert_eq!(code(read(&s, "broken")), ErrorCode::ParseError);
    assert_eq!(s.version("broken"), Some(3));
}

#[test]
fn validates_names() {
    let s = InMemoryDocumentStore::new();
    for bad in [
        "", "/abs", "a/../b", "..", "a//b", "sp ace", "a\\b", "ü", "a/",
    ] {
        assert_eq!(code(read(&s, bad)), ErrorCode::InvalidArgument, "{bad}");
    }
    assert!(read(&s, "undo-journal/repo-1.v2").is_ok());
    assert_eq!(code(append(&s, "../x", "l")), ErrorCode::InvalidArgument);
}

#[test]
fn notifies_watchers_after_a_write() {
    let s = InMemoryDocumentStore::new();
    let (n, cb) = counter();
    let _r = s.watch("d", cb);
    write(&s, "d", &json!(1), None).unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

#[test]
fn simulate_external_change_bumps_the_version_notifies_and_makes_cas_fail() {
    let s = InMemoryDocumentStore::new();
    write(&s, "settings", &json!({"a": 1}), None).unwrap();
    let (n, cb) = counter();
    let _r = s.watch("settings", cb);
    s.simulate_external_change("settings", Some(&json!({"a": 2})));
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert_eq!(
        read(&s, "settings").unwrap(),
        Some(VersionedDocument {
            doc: json!({"a": 2}),
            version: 2
        })
    );
    assert_eq!(
        code(write(&s, "settings", &json!({"a": 3}), Some(1))),
        ErrorCode::Stale
    );
    assert_eq!(s.writes().last(), Some(&w("settings", 2)));
}

#[test]
fn simulate_external_change_with_null_deletes_the_document() {
    let s = InMemoryDocumentStore::new();
    write(&s, "d", &json!(1), None).unwrap();
    let (n, cb) = counter();
    let _r = s.watch("d", cb);
    s.simulate_external_change("d", None);
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert_eq!(read(&s, "d").unwrap(), None);
    assert_eq!(write(&s, "d", &json!(2), None).unwrap(), 1);
}

#[test]
fn only_watchers_of_the_changed_name_are_called_release_stops_them() {
    let s = InMemoryDocumentStore::new();
    let calls: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let cb = |tag: &'static str| {
        let calls = Arc::clone(&calls);
        Box::new(move || calls.lock().unwrap().push(tag)) as Box<dyn Fn() + Send + Sync>
    };
    let r1 = s.watch("a", cb("a"));
    let _r2 = s.watch("a", cb("a"));
    let _r3 = s.watch("b", cb("b"));
    s.simulate_external_change("a", Some(&json!(1)));
    assert_eq!(*calls.lock().unwrap(), ["a", "a"]);
    r1.release();
    s.simulate_external_change("a", Some(&json!(2)));
    assert_eq!(*calls.lock().unwrap(), ["a", "a", "a"]);
}

#[test]
fn a_failed_write_does_not_notify() {
    let s = InMemoryDocumentStore::new();
    let (n, cb) = counter();
    let _r = s.watch("d", cb);
    assert!(write(&s, "d", &json!(1), Some(5)).is_err());
    assert_eq!(n.load(Ordering::SeqCst), 0);
}

#[test]
fn appends_and_reads_lines_in_order_missing_logs_are_empty() {
    let s = InMemoryDocumentStore::new();
    assert!(lines(&s, "journal").unwrap().is_empty());
    append(&s, "journal", "{\"op\":1}").unwrap();
    append(&s, "journal", "").unwrap();
    append(&s, "journal", "ünïcode 😀").unwrap();
    assert_eq!(
        lines(&s, "journal").unwrap(),
        ["{\"op\":1}", "", "ünïcode 😀"]
    );
}

#[test]
fn rejects_line_breaks_lf_and_cr() {
    let s = InMemoryDocumentStore::new();
    assert_eq!(code(append(&s, "j", "a\nb")), ErrorCode::InvalidArgument);
    assert_eq!(code(append(&s, "j", "a\r")), ErrorCode::InvalidArgument);
    assert!(lines(&s, "j").unwrap().is_empty());
}

#[test]
fn drops_a_torn_last_line_which_the_next_append_supersedes() {
    let s = InMemoryDocumentStore::new();
    append(&s, "j", "one").unwrap();
    s.simulate_torn_line("j", "{\"half");
    assert_eq!(lines(&s, "j").unwrap(), ["one"]);
    append(&s, "j", "two").unwrap();
    assert_eq!(lines(&s, "j").unwrap(), ["one", "two"]);
}

#[test]
fn read_lines_returns_a_copy() {
    let s = InMemoryDocumentStore::new();
    append(&s, "j", "x").unwrap();
    let mut got = lines(&s, "j").unwrap();
    got.push("mutated".to_owned());
    assert_eq!(lines(&s, "j").unwrap(), ["x"]);
}

#[test]
fn handles_many_lines() {
    let s = InMemoryDocumentStore::new();
    for i in 0..2000 {
        append(&s, "big", &i.to_string()).unwrap();
    }
    let got = lines(&s, "big").unwrap();
    assert_eq!(got.len(), 2000);
    assert_eq!(got[1999], "1999");
}

#[test]
fn fail_next_injects_one_failure_per_call_per_operation() {
    let s = InMemoryDocumentStore::new();
    s.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    s.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    s.fail_next(DocumentStoreOp::AppendLine, ErrorCode::Io);
    s.fail_next(DocumentStoreOp::ReadLines, ErrorCode::Timeout);
    assert_eq!(code(write(&s, "d", &json!(1), None)), ErrorCode::Io);
    assert_eq!(s.version("d"), None);
    assert_eq!(code(read(&s, "d")), ErrorCode::Io);
    assert_eq!(code(append(&s, "l", "x")), ErrorCode::Io);
    assert_eq!(code(lines(&s, "l")), ErrorCode::Timeout);
    assert_eq!(write(&s, "d", &json!(1), None).unwrap(), 1);
    assert!(lines(&s, "l").unwrap().is_empty());
}

#[test]
fn every_operation_honours_an_aborted_signal() {
    let s = InMemoryDocumentStore::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let o = CallOptions::with_cancel(cancel);
    let c = ErrorCode::Cancelled;
    assert_eq!(code(block_on(s.read("d", &o))), c);
    assert_eq!(code(block_on(s.write("d", &json!(1), None, &o))), c);
    assert_eq!(code(block_on(s.append_line("d", "x", &o))), c);
    assert_eq!(code(block_on(s.read_lines("d", &o))), c);
    assert_eq!(s.version("d"), None);
}
