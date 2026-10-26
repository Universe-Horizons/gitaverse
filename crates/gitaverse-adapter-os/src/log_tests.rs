//! Port of `log/sinks.test.ts` (the pino sink's file tests are `tests/log_int.rs`).

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use std::collections::BTreeMap;

use gitaverse_kernel::{DetailValue, LogOptions, RedactingSubscriber};
use proptest::prelude::*;

use super::*;

fn rec(msg: &str, level: LogLevel) -> LogRecord {
    LogRecord {
        level,
        msg: msg.to_owned(),
        time: None,
        fields: BTreeMap::new(),
    }
}

fn info(msg: &str) -> LogRecord {
    rec(msg, LogLevel::Info)
}

fn ring(capacity: usize) -> RingBufferSink {
    RingBufferSink::new(NonZeroUsize::new(capacity).unwrap())
}

fn msgs(sink: &RingBufferSink) -> Vec<String> {
    sink.snapshot().into_iter().map(|r| r.msg).collect()
}

#[test]
fn keeps_records_oldest_first_while_below_capacity() {
    let sink = ring(3);
    assert!(sink.snapshot().is_empty());
    sink.write(&info("a")).unwrap();
    sink.write(&info("b")).unwrap();
    assert_eq!(msgs(&sink), ["a", "b"]);
}

#[test]
fn drops_the_oldest_records_beyond_capacity() {
    let sink = ring(3);
    for m in ["a", "b", "c", "d", "e"] {
        sink.write(&info(m)).unwrap();
    }
    assert_eq!(msgs(&sink), ["c", "d", "e"]);
}

#[test]
fn capacity_1_keeps_only_the_last_record_clear_empties() {
    let sink = ring(1);
    sink.write(&info("a")).unwrap();
    sink.write(&info("b")).unwrap();
    assert_eq!(msgs(&sink), ["b"]);
    sink.clear();
    assert!(sink.snapshot().is_empty());
    sink.write(&info("c")).unwrap();
    assert_eq!(msgs(&sink), ["c"]);
    assert!(format!("{sink:?}").contains("capacity"));
}

#[test]
fn snapshot_is_a_copy() {
    let sink = ring(2);
    sink.write(&info("a")).unwrap();
    let snap = sink.snapshot();
    sink.write(&info("b")).unwrap();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].msg, "a");
}

#[test]
fn rejects_non_positive_capacities() {
    // Fractional and infinite capacities cannot be expressed; zero is not a `NonZeroUsize`.
    assert!(NonZeroUsize::new(0).is_none());
}

proptest! {
    #[test]
    fn property_snapshot_equals_the_last_min_n_capacity_writes_in_order(
        cap in 1usize..=20,
        messages in proptest::collection::vec("\\PC{0,6}", 0..60),
    ) {
        let sink = ring(cap);
        for m in &messages {
            sink.write(&info(m)).unwrap();
        }
        let start = messages.len().saturating_sub(cap);
        prop_assert_eq!(msgs(&sink), messages[start..].to_vec());
    }
}

#[test]
fn works_as_a_kernel_log_sink_records_arrive_redacted() {
    let sink = Arc::new(ring(10));
    let sinks: [Arc<dyn LogSink>; 1] = [sink.clone()];
    let subscriber = RedactingSubscriber::new(&sinks, Some(LogLevel::Debug), LogOptions::default());
    tracing::subscriber::with_default(subscriber, || {
        let span = tracing::info_span!("repo", repo_id = "r1");
        let _entered = span.enter();
        tracing::trace!("dropped");
        tracing::info!(n = 1, "fetch https://user:hunter2@example.com/x");
    });
    let snapshot = sink.snapshot();
    assert_eq!(snapshot.len(), 1);
    assert!(!snapshot[0].msg.contains("hunter2"));
    let expected: BTreeMap<String, DetailValue> = [
        ("n".to_owned(), DetailValue::Int(1)),
        ("repo_id".to_owned(), DetailValue::Text("r1".into())),
    ]
    .into_iter()
    .collect();
    assert_eq!(snapshot[0].fields, expected);
}

/// Collects written text.
#[derive(Default)]
struct Capture(Mutex<Vec<String>>);

impl TextStream for Capture {
    fn write_text(&self, text: &str) -> io::Result<()> {
        lock(&self.0).push(text.to_owned());
        Ok(())
    }
}

fn console(level: Option<LogLevel>) -> (ConsoleLogSink, Arc<Capture>) {
    let capture = Arc::new(Capture::default());
    (ConsoleLogSink::new(capture.clone(), level), capture)
}

#[test]
fn writes_one_line_per_record_with_level_message_and_json_fields() {
    let (sink, lines) = console(Some(LogLevel::Trace));
    let mut warn = rec("disk almost full", LogLevel::Warn);
    warn.fields.insert("free".into(), DetailValue::Int(12));
    warn.fields
        .insert("path".into(), DetailValue::Text("/x y".into()));
    sink.write(&warn).unwrap();
    sink.write(&rec("plain", LogLevel::Error)).unwrap();
    assert_eq!(
        *lock(&lines.0),
        [
            "WARN  disk almost full {\"free\":12,\"path\":\"/x y\"}\n",
            "ERROR plain\n"
        ]
    );
}

#[test]
fn escapes_line_breaks_so_a_record_stays_on_one_line() {
    let (sink, lines) = console(Some(LogLevel::Trace));
    sink.write(&info("a\nb\r\nc")).unwrap();
    assert_eq!(*lock(&lines.0), ["INFO  a\\nb\\nc\n"]);
}

#[test]
fn filters_by_level() {
    let capture = Arc::new(Capture::default());
    let sink = ConsoleLogSink::new(capture.clone(), Some(LogLevel::Warn));
    sink.write(&rec("no", LogLevel::Info)).unwrap();
    sink.write(&rec("yes", LogLevel::Warn)).unwrap();
    let silent = ConsoleLogSink::new(capture.clone(), None);
    silent.write(&rec("never", LogLevel::Error)).unwrap();
    assert_eq!(*lock(&capture.0), ["WARN  yes\n"]);
}

#[test]
fn survives_fields_json_cannot_serialise() {
    // Record fields are `DetailValue`s, which always serialise (no cycles, no BigInt); nested
    // values are written as JSON.
    let (sink, lines) = console(Some(LogLevel::Trace));
    let mut r = info("b");
    r.fields.insert(
        "list".into(),
        DetailValue::List(vec![DetailValue::Null, DetailValue::Bool(true)]),
    );
    sink.write(&r).unwrap();
    assert_eq!(*lock(&lines.0), ["INFO  b {\"list\":[null,true]}\n"]);
}

#[test]
fn defaults_to_stderr() {
    let sink = ConsoleLogSink::default();
    assert!(format!("{sink:?}").contains("Trace"));
    // Writing to the real standard error must not fail.
    sink.write(&info("to stderr")).unwrap();
    assert!(Stderr.write_text("").is_ok());
}

#[test]
fn json_lines_use_pino_levels_and_keep_fields_at_the_top_level() {
    let mut r = rec("record", LogLevel::Warn);
    r.time = Some(std::time::Duration::from_millis(42));
    r.fields.insert("i".into(), DetailValue::Int(0));
    let line = String::from_utf8(json_line(&r)).unwrap();
    assert!(line.ends_with('\n'));
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["level"], 40);
    assert_eq!(v["msg"], "record");
    assert_eq!(v["i"], 0);
    assert_eq!(v["t"], 42);
    assert_eq!(v["pid"], std::process::id());
    assert!(v["time"].as_u64().unwrap() > 0);
    let levels: Vec<u8> = gitaverse_kernel::LOG_LEVELS
        .iter()
        .map(|l| pino_level(*l))
        .collect();
    assert_eq!(levels, [10, 20, 30, 40, 50]);
}
