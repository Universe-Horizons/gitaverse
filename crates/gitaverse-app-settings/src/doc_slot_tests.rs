//! Port of `settings/internal/doc-slot.test.ts`.

use std::sync::atomic::{AtomicU64, Ordering};

use gitaverse_kernel::TimerSource;
use gitaverse_testing::{DocumentStoreOp, FakeClock, InMemoryDocumentStore};
use serde::Deserialize;
use serde_json::json;

use super::*;
use crate::test_support::{HookedStore, cancelled, code, ext, join_all, o, run};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Doc {
    schema_version: i64,
    items: Vec<String>,
}

impl SlotDoc for Doc {
    fn issue(&self) -> Option<String> {
        None
    }
}

const NAME: &str = "test/doc";

struct Made {
    store: Arc<InMemoryDocumentStore>,
    hooks: Arc<HookedStore>,
    clock: Arc<FakeClock>,
    slot: DocumentSlot<Doc>,
}

fn make_on(store: Arc<InMemoryDocumentStore>) -> Made {
    let clock = Arc::new(FakeClock::new());
    let hooks = Arc::new(HookedStore::new(Arc::clone(&store)));
    let slot = DocumentSlot::new(SlotOptions {
        store: Arc::clone(&hooks) as Arc<dyn DocumentStorePort>,
        clock: Arc::clone(&clock) as Arc<dyn ClockPort>,
        name: NAME,
        label: "test",
        empty: || Doc {
            schema_version: 1,
            items: Vec::new(),
        },
        current_version: 1,
    });
    Made {
        store,
        hooks,
        clock,
        slot,
    }
}

fn make() -> Made {
    make_on(Arc::new(InMemoryDocumentStore::new()))
}

fn add(s: &str) -> impl FnMut(&Doc) -> Result<Doc> + Send + '_ {
    move |d: &Doc| {
        let mut d = d.clone();
        d.items.push(s.to_owned());
        Ok(d)
    }
}

fn items(slot: &DocumentSlot<Doc>) -> Vec<String> {
    slot.value().items
}

/// A watcher: what TS passed to `slot.watch(onExternal)`, recorded.
struct Watcher {
    pending: Arc<Pending>,
    seen: Vec<std::result::Result<bool, ErrorCode>>,
}

impl Watcher {
    fn on(slot: &DocumentSlot<Doc>) -> Self {
        let pending = Arc::new(Pending::default());
        slot.watch(&pending, 0);
        Self {
            pending,
            seen: Vec::new(),
        }
    }

    /// TS `settle()`: runs the queued reloads.
    fn settle(&mut self, slot: &DocumentSlot<Doc>) {
        while self.pending.next().is_some() {
            if let Some(r) = run(slot.reload()) {
                self.seen.push(r.map_err(|e| e.code()));
            }
        }
    }
}

#[test]
fn starts_empty_and_loads_nothing_from_an_empty_store() {
    let m = make();
    assert!(!run(m.slot.load(&o())).unwrap());
    assert!(items(&m.slot).is_empty());
    assert!(m.store.writes().is_empty());
}

#[test]
fn writes_with_expected_version_null_first_and_then_increments() {
    let m = make();
    assert!(run(m.slot.update(add("a"), &o())).is_ok());
    assert!(run(m.slot.update(add("b"), &o())).is_ok());
    let versions: Vec<u64> = m.store.writes().iter().map(|w| w.version).collect();
    assert_eq!(versions, [1, 2]);
    assert_eq!(items(&m.slot), ["a", "b"]);
}

#[test]
fn does_not_write_when_nothing_changes() {
    let m = make();
    assert!(!run(m.slot.update(|d: &Doc| Ok(d.clone()), &o())).unwrap());
    assert!(m.store.writes().is_empty());
}

#[test]
fn keeps_the_old_value_when_the_mutation_fails_or_the_write_fails() {
    let m = make();
    run(m.slot.update(add("a"), &o())).unwrap();
    let bad = run(m.slot.update(
        |_: &Doc| {
            Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new("k", "f"),
            ))
        },
        &o(),
    ));
    assert_eq!(code(bad), ErrorCode::InvalidArgument);
    m.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    assert_eq!(code(run(m.slot.update(add("b"), &o()))), ErrorCode::Io);
    assert_eq!(items(&m.slot), ["a"]);
}

#[test]
fn rejects_a_result_that_violates_the_schema_without_writing() {
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct Limited {
        #[serde(rename = "schemaVersion")]
        schema_version: i64,
        items: Vec<String>,
    }
    impl SlotDoc for Limited {
        fn issue(&self) -> Option<String> {
            (self.items.len() > 1).then(|| "too many".to_owned())
        }
    }
    let store = Arc::new(InMemoryDocumentStore::new());
    let slot = DocumentSlot::new(SlotOptions {
        store: Arc::clone(&store) as Arc<dyn DocumentStorePort>,
        clock: Arc::new(FakeClock::new()) as Arc<dyn ClockPort>,
        name: NAME,
        label: "test",
        empty: || Limited {
            schema_version: 1,
            items: Vec::new(),
        },
        current_version: 1,
    });
    // TS wrote a number into the string array; the Rust type cannot hold it, so a rule of
    // `issue()` stands in for the schema.
    let r = run(slot.update(
        |_: &Limited| {
            Ok(Limited {
                schema_version: 1,
                items: vec!["1".into(), "2".into()],
            })
        },
        &o(),
    ));
    let e = r.unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().key, "error.settings.invalid-document");
    assert!(store.writes().is_empty());
}

#[test]
fn loads_an_existing_document() {
    let store = Arc::new(InMemoryDocumentStore::new());
    ext(&store, NAME, &json!({"schemaVersion": 1, "items": ["x"]}));
    let m = make_on(store);
    assert!(run(m.slot.load(&o())).unwrap());
    assert_eq!(items(&m.slot), ["x"]);
}

#[test]
fn re_applies_the_mutation_on_stale_after_re_reading_the_winner() {
    let m = make();
    run(m.slot.load(&o())).unwrap();
    ext(
        &m.store,
        NAME,
        &json!({"schemaVersion": 1, "items": ["other"]}),
    );
    assert!(run(m.slot.update(add("mine"), &o())).unwrap());
    assert_eq!(items(&m.slot), ["other", "mine"]);
}

#[test]
fn gives_up_with_stale_after_repeated_conflicts() {
    let m = make();
    run(m.slot.load(&o())).unwrap();
    let counter = AtomicU64::new(0);
    m.hooks.set_before_write(move |name, store| {
        let n = counter.fetch_add(1, Ordering::SeqCst);
        store.simulate_external_change(
            name,
            Some(&json!({"schemaVersion": 1, "items": [n.to_string()]})),
        );
    });
    assert_eq!(code(run(m.slot.update(add("x"), &o()))), ErrorCode::Stale);
}

#[test]
fn quarantines_a_corrupt_document_reports_parse_error_and_recovers_on_the_next_write() {
    let store = Arc::new(InMemoryDocumentStore::new());
    ext(&store, NAME, &json!({"schemaVersion": 1, "items": "nope"}));
    let m = make_on(store);
    assert_eq!(code(run(m.slot.load(&o()))), ErrorCode::ParseError);
    assert!(items(&m.slot).is_empty());
    let backup = format!("{NAME}.corrupt-{}", m.clock.now().as_millis());
    assert_eq!(m.store.version(&backup), Some(1));
    assert!(run(m.slot.update(add("fresh"), &o())).is_ok());
    assert_eq!(items(&m.slot), ["fresh"]);
}

#[test]
fn blocks_writes_for_a_document_from_a_newer_version_and_never_overwrites_it() {
    let store = Arc::new(InMemoryDocumentStore::new());
    ext(
        &store,
        NAME,
        &json!({"schemaVersion": 2, "items": ["future"]}),
    );
    let m = make_on(store);
    assert_eq!(code(run(m.slot.load(&o()))), ErrorCode::Unsupported);
    assert_eq!(
        code(run(m.slot.update(add("x"), &o()))),
        ErrorCode::Unsupported
    );
    assert_eq!(m.store.version(NAME), Some(1));
}

#[test]
fn blocks_writes_when_the_store_cannot_parse_the_document() {
    let store = Arc::new(InMemoryDocumentStore::new());
    store.seed_raw(NAME, "{not json", 1);
    let m = make_on(store);
    assert_eq!(code(run(m.slot.load(&o()))), ErrorCode::ParseError);
    assert_eq!(
        code(run(m.slot.update(add("x"), &o()))),
        ErrorCode::ParseError
    );
}

#[test]
fn unblocks_once_the_stored_document_becomes_valid_again() {
    let store = Arc::new(InMemoryDocumentStore::new());
    store.seed_raw(NAME, "{not json", 1);
    let m = make_on(store);
    let _ = run(m.slot.load(&o()));
    ext(
        &m.store,
        NAME,
        &json!({"schemaVersion": 1, "items": ["ok"]}),
    );
    assert!(run(m.slot.load(&o())).is_ok());
    assert!(run(m.slot.update(add("more"), &o())).is_ok());
}

#[test]
fn propagates_read_errors() {
    let m = make();
    m.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(code(run(m.slot.load(&o()))), ErrorCode::Io);
}

#[test]
fn is_cancellable_before_writing() {
    let m = make();
    assert_eq!(
        code(run(m.slot.update(add("x"), &cancelled()))),
        ErrorCode::Cancelled
    );
    assert!(m.store.writes().is_empty());
}

#[test]
fn serialises_concurrent_updates() {
    let m = make();
    let names: Vec<String> = (0..20).map(|i| i.to_string()).collect();
    let futures: Vec<_> = names
        .iter()
        .map(|n| {
            let opts = o();
            let slot = &m.slot;
            async move { slot.update(add(n), &opts).await }
        })
        .collect();
    for r in join_all(futures) {
        r.unwrap();
    }
    assert_eq!(items(&m.slot), names);
}

#[test]
fn notifies_on_external_changes_with_changed_false_for_identical_content() {
    let m = make();
    run(m.slot.load(&o())).unwrap();
    let mut w = Watcher::on(&m.slot);
    ext(&m.store, NAME, &json!({"schemaVersion": 1, "items": ["a"]}));
    w.settle(&m.slot);
    ext(&m.store, NAME, &json!({"schemaVersion": 1, "items": ["a"]}));
    w.settle(&m.slot);
    assert_eq!(w.seen, [Ok(true), Ok(false)]);
}

#[test]
fn does_not_report_its_own_writes_as_changes_and_stops_after_dispose() {
    let m = make();
    run(m.slot.load(&o())).unwrap();
    let mut w = Watcher::on(&m.slot);
    run(m.slot.update(add("own"), &o())).unwrap();
    w.settle(&m.slot);
    assert_eq!(w.seen, [Ok(false)]);
    m.slot.dispose();
    ext(&m.store, NAME, &json!({"schemaVersion": 1, "items": ["z"]}));
    w.settle(&m.slot);
    assert_eq!(w.seen, [Ok(false)]);
    m.slot.dispose();
}

#[test]
fn reports_a_failed_reload_to_the_watcher() {
    let m = make();
    run(m.slot.load(&o())).unwrap();
    let mut w = Watcher::on(&m.slot);
    m.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    ext(&m.store, NAME, &json!({"schemaVersion": 1, "items": ["q"]}));
    w.settle(&m.slot);
    assert_eq!(w.seen, [Err(ErrorCode::Io)]);
}

#[test]
fn rust_only_pending_wait_ends_on_report_cancel_and_close() {
    let pending = Arc::new(Pending::default());
    pending.mark(3);
    let token = CancellationToken::new();
    assert!(run(pending.wait_until(&token)));
    assert_eq!(pending.next(), Some(3));
    assert_eq!(pending.next(), None);
    token.cancel();
    assert!(!run(pending.wait_until(&token)));
    pending.close();
    pending.mark(1);
    assert!(!run(pending.wait_until(&CancellationToken::new())));
}
