//! Port of `log/pino-logger-sink.int.test.ts`: the JSON lines sink writing real files through
//! its background thread.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_adapter_os::{JsonLinesSink, JsonLinesSinkOptions};
use gitaverse_kernel::{
    DetailValue, LogLevel, LogOptions, LogRecord, LogSink, RedactingSubscriber, Release,
    TimerSource,
};
use serde_json::Value;

/// A clock whose time is always 42 ms.
struct Fixed;

impl TimerSource for Fixed {
    fn now(&self) -> Duration {
        Duration::from_millis(42)
    }

    fn set_timeout(&self, _delay: Duration, _callback: Box<dyn FnOnce() + Send>) -> Release {
        Release::noop()
    }
}

fn lines(file: &Path) -> Vec<Value> {
    std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn record(level: LogLevel, msg: &str) -> LogRecord {
    LogRecord {
        level,
        msg: msg.to_owned(),
        time: None,
        fields: BTreeMap::new(),
    }
}

#[test]
fn writes_every_record_to_the_file_once_dispose_resolves() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("logs dir").join("core.log");
    let sink = Arc::new(JsonLinesSink::new(JsonLinesSinkOptions {
        file: Some(file.clone()),
        level: Some(LogLevel::Debug),
    }));
    let sinks: [Arc<dyn LogSink>; 1] = [sink.clone()];
    let subscriber = RedactingSubscriber::new(
        &sinks,
        Some(LogLevel::Trace),
        LogOptions {
            clock: Some(Arc::new(Fixed)),
        },
    );
    // In GitHub's token format, built at run time so that the source holds no token (GitHub
    // reports tokens found in public repositories to their issuer).
    let token = format!("ghp_{}", "a".repeat(36));
    tracing::subscriber::with_default(subscriber, || {
        let span = tracing::info_span!("repo", repo_id = "r1");
        let _entered = span.enter();
        for i in 0..5000 {
            tracing::info!(i, "record");
        }
        tracing::trace!("below the sink level");
        tracing::warn!("token {token} in https://u:secret@host/x");
    });
    block_on(sink.dispose());
    block_on(sink.dispose());
    let out = lines(&file);
    assert_eq!(out.len(), 5001);
    assert_eq!(out[0]["level"], 30);
    assert_eq!(out[0]["msg"], "record");
    assert_eq!(out[0]["i"], 0);
    assert_eq!(out[0]["repo_id"], "r1");
    assert_eq!(out[0]["t"], 42);
    assert_eq!(out[4999]["i"], 4999);
    assert!(!out[5000].to_string().contains("secret"));
    assert_eq!(out[5000]["level"], 40);
    // Writes after dispose are dropped and flush still resolves.
    sink.write(&record(LogLevel::Error, "late")).unwrap();
    block_on(sink.flush());
    assert_eq!(lines(&file).len(), 5001);
}

#[test]
fn flush_makes_buffered_records_visible_without_closing_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("flush.log");
    let sink = JsonLinesSink::new(JsonLinesSinkOptions {
        file: Some(file.clone()),
        level: Some(LogLevel::Info),
    });
    sink.write(&record(LogLevel::Info, "one")).unwrap();
    block_on(sink.flush());
    assert_eq!(lines(&file).len(), 1);
    let mut two = record(LogLevel::Error, "two");
    two.fields
        .insert("code".into(), DetailValue::Text("Io".into()));
    sink.write(&two).unwrap();
    block_on(sink.flush());
    let out = lines(&file);
    assert_eq!(out[1]["level"], 50);
    assert_eq!(out[1]["msg"], "two");
    assert_eq!(out[1]["code"], "Io");
    block_on(sink.dispose());
}

#[test]
fn drops_records_and_still_resolves_flush_and_dispose_when_the_log_file_cannot_be_created() {
    let tmp = tempfile::tempdir().unwrap();
    // The parent of the log directory is a regular file, so neither mkdir nor open succeeds.
    std::fs::write(tmp.path().join("file"), "").unwrap();
    let sink = Arc::new(JsonLinesSink::new(JsonLinesSinkOptions {
        file: Some(tmp.path().join("file").join("logs").join("core.log")),
        level: Some(LogLevel::Info),
    }));
    let long = "x".repeat(200);
    for _ in 0..20_000 {
        sink.write(&record(LogLevel::Info, &long)).unwrap();
    }
    block_on(sink.flush());
    for _ in 0..1000 {
        sink.write(&record(LogLevel::Error, "after the failure"))
            .unwrap();
    }
    block_on(sink.dispose());
    block_on(sink.flush());
    let names: Vec<String> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["file"]);
    assert!(format!("{sink:?}").contains("failed: true"));
}

#[test]
fn silent_level_writes_nothing_stderr_destination_flushes_without_closing_stderr() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("silent.log");
    let silent = JsonLinesSink::new(JsonLinesSinkOptions {
        file: Some(file.clone()),
        level: None,
    });
    silent.write(&record(LogLevel::Error, "x")).unwrap();
    block_on(silent.dispose());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    let stderr_sink = JsonLinesSink::new(JsonLinesSinkOptions {
        file: None,
        level: Some(LogLevel::Error),
    });
    block_on(stderr_sink.flush());
    block_on(stderr_sink.dispose());
    // Standard error is still usable.
    assert!(std::io::Write::flush(&mut std::io::stderr()).is_ok());
}
