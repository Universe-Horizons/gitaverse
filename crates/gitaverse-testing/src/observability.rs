//! Metrics and log capture (port of `observability/`): [`FakeMetrics`] keeps every counter
//! increment and histogram observation; [`RecordingLogger`] is the Rust form of
//! `RecordingLogger` on the `tracing` facade (coding standards §8), and [`capture_raw_logs`]
//! records what a call site emits before redaction.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};

use gitaverse_kernel::{
    Counter, Histogram, LogLevel, LogOptions, LogRecord, LogSink, Metrics, RedactingSubscriber,
    Result, Tags,
};
use regex::Regex;
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::subscriber::{DefaultGuard, Interest};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

use crate::internal::lock;

// --- FakeMetrics ------------------------------------------------------------------------------

struct Series {
    name: String,
    tags: Vec<(String, String)>,
    count: AtomicU64,
    values: Mutex<Vec<f64>>,
}

impl Counter for Series {
    fn inc_by(&self, n: u64) {
        self.count.fetch_add(n, Ordering::SeqCst);
    }
}

impl Histogram for Series {
    fn observe(&self, value: f64) {
        lock(&self.values).push(value);
    }
}

fn sorted_tags(tags: Tags<'_>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = tags
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    out.sort();
    out
}

fn series(list: &Mutex<Vec<Arc<Series>>>, name: &str, tags: Tags<'_>) -> Arc<Series> {
    let tags = sorted_tags(tags);
    let mut list = lock(list);
    if let Some(s) = list.iter().find(|s| s.name == name && s.tags == tags) {
        return Arc::clone(s);
    }
    let s = Arc::new(Series {
        name: name.to_owned(),
        tags,
        count: AtomicU64::new(0),
        values: Mutex::new(Vec::new()),
    });
    list.push(Arc::clone(&s));
    s
}

fn carries(s: &Series, name: &str, wanted: Tags<'_>) -> bool {
    s.name == name
        && wanted
            .iter()
            .all(|(k, v)| s.tags.iter().any(|(sk, sv)| sk == k && sv == v))
}

/// [`Metrics`] that keeps every value. Instruments are cached by name and tags (tag order does
/// not matter). Queries with no tags aggregate every series of a name; with tags they
/// aggregate the series that carry those tags.
#[derive(Default)]
pub struct FakeMetrics {
    counters: Mutex<Vec<Arc<Series>>>,
    histograms: Mutex<Vec<Arc<Series>>>,
}

impl fmt::Debug for FakeMetrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeMetrics")
            .field("names", &self.names())
            .finish()
    }
}

impl FakeMetrics {
    /// Empty metrics.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sum of the counter series of `name` that carry `tags` (all series for `&[]`).
    pub fn counter_value(&self, name: &str, tags: Tags<'_>) -> u64 {
        lock(&self.counters)
            .iter()
            .filter(|s| carries(s, name, tags))
            .map(|s| s.count.load(Ordering::SeqCst))
            .sum()
    }

    /// Observations of the histogram series of `name` that carry `tags`, in recording order
    /// per series.
    pub fn histogram_values(&self, name: &str, tags: Tags<'_>) -> Vec<f64> {
        lock(&self.histograms)
            .iter()
            .filter(|s| carries(s, name, tags))
            .flat_map(|s| lock(&s.values).clone())
            .collect()
    }

    /// Names of every instrument created so far, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = lock(&self.counters)
            .iter()
            .chain(lock(&self.histograms).iter())
            .map(|s| s.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Forgets every value (instruments keep working).
    pub fn reset(&self) {
        for s in lock(&self.counters).iter() {
            s.count.store(0, Ordering::SeqCst);
        }
        for s in lock(&self.histograms).iter() {
            lock(&s.values).clear();
        }
    }
}

impl Metrics for FakeMetrics {
    fn counter(&self, name: &str, tags: Tags<'_>) -> Arc<dyn Counter> {
        series(&self.counters, name, tags)
    }

    fn histogram(&self, name: &str, tags: Tags<'_>) -> Arc<dyn Histogram> {
        series(&self.histograms, name, tags)
    }
}

// --- process-wide interest --------------------------------------------------------------------

/// A global subscriber that records nothing but keeps every callsite's interest at "sometimes"
/// and the maximum level at `TRACE`. `tracing` caches callsite interest process-wide: while
/// parallel tests install and drop thread-local subscribers, a callsite first hit on another
/// thread (with no subscriber, or racing the creation of the one under test) can be cached as
/// "never", and the event then never reaches the subscriber of the test that waits for it.
struct KeepInterest;

impl Subscriber for KeepInterest {
    fn register_callsite(&self, _metadata: &'static tracing::Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }

    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        false
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, _event: &Event<'_>) {}

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// Installs, once per process, the global subscriber that keeps every callsite's interest (see
/// `KeepInterest`), then rebuilds the interest cache. [`RecordingLogger::with_default`],
/// [`RecordingLogger::install`] and [`capture_raw_logs`] call it, so a test that reads logs
/// never misses an event because of a parallel test. If a global subscriber is already set
/// (a test helper of its own), that one is kept.
pub fn keep_tracing_interest() {
    static KEEPER: Once = Once::new();
    KEEPER.call_once(|| {
        drop(tracing::subscriber::set_global_default(KeepInterest));
    });
    tracing::callsite::rebuild_interest_cache();
}

// --- RecordingLogger --------------------------------------------------------------------------

#[derive(Default)]
struct MemorySink {
    records: Mutex<Vec<LogRecord>>,
}

impl LogSink for MemorySink {
    fn write(&self, record: &LogRecord) -> Result<()> {
        lock(&self.records).push(record.clone());
        Ok(())
    }
}

/// Keeps every log record, redacted exactly as in production: it is the kernel's
/// [`RedactingSubscriber`] writing to a memory sink. Install it for the code under test with
/// [`with_default`](Self::with_default) or [`install`](Self::install); `tracing` spans play the
/// role of TypeScript child loggers (their fields are merged into the records).
#[derive(Clone)]
pub struct RecordingLogger {
    sink: Arc<MemorySink>,
    subscriber: RedactingSubscriber,
}

impl Default for RecordingLogger {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for RecordingLogger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecordingLogger")
            .field("records", &lock(&self.sink.records).len())
            .finish_non_exhaustive()
    }
}

impl RecordingLogger {
    /// Records every level.
    pub fn new() -> Self {
        Self::with_level(LogLevel::Trace)
    }

    /// Records `level` and above.
    pub fn with_level(level: LogLevel) -> Self {
        let sink = Arc::new(MemorySink::default());
        let sinks: [Arc<dyn LogSink>; 1] = [Arc::clone(&sink) as Arc<dyn LogSink>];
        let subscriber = RedactingSubscriber::new(&sinks, Some(level), LogOptions::default());
        Self { sink, subscriber }
    }

    /// The subscriber (a clone shares the records).
    pub fn subscriber(&self) -> RedactingSubscriber {
        self.subscriber.clone()
    }

    /// Runs `f` with this logger as the thread's default subscriber.
    pub fn with_default<T>(&self, f: impl FnOnce() -> T) -> T {
        tracing::subscriber::with_default(self.subscriber.clone(), || {
            keep_tracing_interest();
            f()
        })
    }

    /// Makes this logger the thread's default subscriber until the guard is dropped.
    pub fn install(&self) -> DefaultGuard {
        let guard = tracing::subscriber::set_default(self.subscriber.clone());
        keep_tracing_interest();
        guard
    }

    /// Every record in order.
    pub fn records(&self) -> Vec<LogRecord> {
        lock(&self.sink.records).clone()
    }

    /// Messages of the records at `level` (every level for `None`).
    pub fn messages(&self, level: Option<LogLevel>) -> Vec<String> {
        lock(&self.sink.records)
            .iter()
            .filter(|r| level.is_none_or(|l| r.level == l))
            .map(|r| r.msg.clone())
            .collect()
    }

    /// Records whose message equals `msg`.
    pub fn find(&self, msg: &str) -> Vec<LogRecord> {
        lock(&self.sink.records)
            .iter()
            .filter(|r| r.msg == msg)
            .cloned()
            .collect()
    }

    /// Records whose message matches `pattern`.
    pub fn find_matching(&self, pattern: &Regex) -> Vec<LogRecord> {
        lock(&self.sink.records)
            .iter()
            .filter(|r| pattern.is_match(&r.msg))
            .cloned()
            .collect()
    }

    /// Forgets every record.
    pub fn clear(&self) {
        lock(&self.sink.records).clear();
    }
}

// --- raw capture ------------------------------------------------------------------------------

/// One event as a call site emitted it (no redaction, no span fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawLogRecord {
    /// Severity.
    pub level: LogLevel,
    /// The `message` field.
    pub message: String,
    /// Other fields, rendered with `Debug` (strings as written).
    pub fields: BTreeMap<String, String>,
}

#[derive(Default)]
struct RawVisitor {
    message: String,
    fields: BTreeMap<String, String>,
}

impl Visit for RawVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            value.clone_into(&mut self.message);
        } else {
            self.fields
                .insert(field.name().to_owned(), value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let text = format!("{value:?}");
        if field.name() == "message" {
            self.message = text;
        } else {
            self.fields.insert(field.name().to_owned(), text);
        }
    }
}

struct RawCapture(Arc<Mutex<Vec<RawLogRecord>>>);

impl<S: Subscriber> Layer<S> for RawCapture {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = RawVisitor::default();
        event.record(&mut visitor);
        lock(&self.0).push(RawLogRecord {
            level: LogLevel::from_tracing(event.metadata().level()),
            message: visitor.message,
            fields: visitor.fields,
        });
    }
}

/// Runs `f` with a capturing subscriber on this thread and returns its result with every event
/// emitted, before any redaction (to check what a call site logs).
pub fn capture_raw_logs<T>(f: impl FnOnce() -> T) -> (T, Vec<RawLogRecord>) {
    let records: Arc<Mutex<Vec<RawLogRecord>>> = Arc::default();
    let subscriber = tracing_subscriber::registry().with(RawCapture(Arc::clone(&records)));
    let out = tracing::subscriber::with_default(subscriber, || {
        keep_tracing_interest();
        f()
    });
    let records = lock(&records).clone();
    (out, records)
}

#[cfg(test)]
mod tests {
    //! Port of `observability/observability.test.ts`.

    use gitaverse_kernel::{DetailValue, REDACTED, Secret};

    use super::*;

    #[test]
    fn records_every_level_with_fields_in_order() {
        let log = RecordingLogger::new();
        log.with_default(|| {
            tracing::trace!("t");
            tracing::debug!(a = 1, "d");
            tracing::info!("i");
            tracing::warn!("w");
            tracing::error!(code = "Io", "e");
        });
        let levels: Vec<LogLevel> = log.records().iter().map(|r| r.level).collect();
        assert_eq!(
            levels,
            [
                LogLevel::Trace,
                LogLevel::Debug,
                LogLevel::Info,
                LogLevel::Warn,
                LogLevel::Error
            ]
        );
        assert_eq!(log.records()[1].fields.get("a"), Some(&DetailValue::Int(1)));
        assert_eq!(log.messages(None), ["t", "d", "i", "w", "e"]);
        assert_eq!(log.messages(Some(LogLevel::Error)), ["e"]);
    }

    #[test]
    fn honours_a_minimum_level() {
        let log = RecordingLogger::with_level(LogLevel::Warn);
        log.with_default(|| {
            tracing::info!("dropped");
            tracing::warn!("kept");
        });
        assert_eq!(log.messages(None), ["kept"]);
    }

    #[test]
    fn children_write_into_the_parent_with_merged_bindings() {
        // TS child loggers are `tracing` spans: their fields are merged, the event's win.
        let log = RecordingLogger::new();
        log.with_default(|| {
            let repo = tracing::info_span!("repo", repo = "r1");
            let _repo = repo.enter();
            let op = tracing::info_span!("op", op = "commit");
            let _op = op.enter();
            tracing::info!(op = "override", "done");
        });
        let records = log.records();
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].fields.get("repo"),
            Some(&DetailValue::Text("r1".into()))
        );
        assert_eq!(
            records[0].fields.get("op"),
            Some(&DetailValue::Text("override".into()))
        );
    }

    #[test]
    fn redacts_secrets_exactly_like_production() {
        let log = RecordingLogger::new();
        let token = Secret::new("ghp_supersecret_recording");
        log.with_default(|| tracing::info!(token = token.expose(), "auth"));
        let json = serde_json::to_string(&log.records()).unwrap();
        assert!(!json.contains("ghp_supersecret_recording"));
        assert_eq!(
            log.records()[0].fields.get("token"),
            Some(&DetailValue::Text(REDACTED.to_owned()))
        );
    }

    #[test]
    fn find_and_clear() {
        let log = RecordingLogger::new();
        log.with_default(|| {
            tracing::info!("spawn git status");
            tracing::info!("spawn git log");
            tracing::info!("other");
        });
        assert_eq!(log.find("other").len(), 1);
        assert_eq!(log.find_matching(&Regex::new("^spawn ").unwrap()).len(), 2);
        log.clear();
        assert!(log.records().is_empty());
    }

    #[test]
    fn raw_capture_sees_what_a_call_site_emits() {
        let ((), records) = capture_raw_logs(|| tracing::debug!(exit_code = 3, "git finished"));
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].message, "git finished");
        assert_eq!(
            records[0].fields.get("exit_code").map(String::as_str),
            Some("3")
        );
        assert_eq!(records[0].level, LogLevel::Debug);
    }

    #[test]
    fn sums_counters_per_name_and_tags_tag_order_irrelevant() {
        let m = FakeMetrics::new();
        m.counter("spawn", &[("cmd", "status"), ("ok", "y")]).inc();
        m.counter("spawn", &[("ok", "y"), ("cmd", "status")])
            .inc_by(2);
        m.counter("spawn", &[("cmd", "log"), ("ok", "y")]).inc();
        m.counter("other", &[]).inc();
        assert_eq!(m.counter_value("spawn", &[]), 4);
        assert_eq!(m.counter_value("spawn", &[("cmd", "status")]), 3);
        assert_eq!(m.counter_value("spawn", &[("ok", "y")]), 4);
        assert_eq!(m.counter_value("spawn", &[("cmd", "gc")]), 0);
        assert_eq!(m.counter_value("missing", &[]), 0);
    }

    #[test]
    fn keeps_histogram_observations() {
        let m = FakeMetrics::new();
        let h = m.histogram("latency", &[("op", "diff")]);
        h.observe(1.5);
        h.observe(3.0);
        m.histogram("latency", &[("op", "blob")]).observe(9.0);
        assert_eq!(m.histogram_values("latency", &[("op", "diff")]), [1.5, 3.0]);
        assert_eq!(m.histogram_values("latency", &[]), [1.5, 3.0, 9.0]);
    }

    #[test]
    fn lists_names_and_resets_values_while_instruments_keep_working() {
        let m = FakeMetrics::new();
        let c = m.counter("b", &[]);
        c.inc();
        m.histogram("a", &[]).observe(1.0);
        assert_eq!(m.names(), ["a", "b"]);
        m.reset();
        assert_eq!(m.counter_value("b", &[]), 0);
        assert!(m.histogram_values("a", &[]).is_empty());
        c.inc_by(5);
        assert_eq!(m.counter_value("b", &[]), 5);
    }
}
