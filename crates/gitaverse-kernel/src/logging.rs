//! Redacting log subscriber: the Rust form of `createLogger` and `LoggerSink`. Port of
//! `packages/kernel/src/logger.ts`.
//!
//! Code logs through the `tracing` macros (coding standards §8). A host installs a
//! [`RedactingSubscriber`] as the `tracing` dispatcher; it turns every event into a
//! [`LogRecord`] whose message and fields are **redacted** (registered secrets, URL credentials,
//! `Authorization` headers, values under credential-like keys) before any [`LogSink`] sees them,
//! so log redaction does not depend on discipline at each call site. Sinks (console, JSON file,
//! diagnostics ring buffer) live in adapters and hosts, as in TypeScript.
//!
//! Spans play the role of TS child loggers: the fields of every enclosing span (`repo_id`,
//! `correlation_id`, ...) are merged into the record, inner spans over outer ones and the
//! event's own fields over all of them.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Serialize, Serializer};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

use crate::call_options::TimerSource;
use crate::error::{AppError, DetailValue};
use crate::secret::{redact, redact_keyed};
use crate::wake::lock;

/// A severity, lowest first (TS `logLevels`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    /// Protocol detail.
    Trace,
    /// Per-command detail.
    Debug,
    /// Lifecycle.
    Info,
    /// Degraded behaviour.
    Warn,
    /// Failures converted at a boundary.
    Error,
}

/// Every level, lowest first.
pub const LOG_LEVELS: [LogLevel; 5] = [
    LogLevel::Trace,
    LogLevel::Debug,
    LogLevel::Info,
    LogLevel::Warn,
    LogLevel::Error,
];

impl LogLevel {
    /// The TS name (`"trace"` ... `"error"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    /// The level of a `tracing` event or span.
    pub fn from_tracing(level: &Level) -> Self {
        match *level {
            Level::TRACE => Self::Trace,
            Level::DEBUG => Self::Debug,
            Level::INFO => Self::Info,
            Level::WARN => Self::Warn,
            _ => Self::Error,
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[expect(
    clippy::ref_option,
    reason = "the signature serde's `serialize_with` requires"
)]
fn as_millis<S: Serializer>(time: &Option<Duration>, s: S) -> Result<S::Ok, S::Error> {
    match time {
        Some(t) => s.serialize_u64(u64::try_from(t.as_millis()).unwrap_or(u64::MAX)),
        None => s.serialize_none(),
    }
}

/// One structured log record as handed to sinks. Message and fields are already redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogRecord {
    /// Severity.
    pub level: LogLevel,
    /// The redacted message.
    pub msg: String,
    /// The subscriber clock's time (serialised in milliseconds); `None` when the subscriber
    /// has no clock (sinks stamp it).
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "as_millis")]
    pub time: Option<Duration>,
    /// Span fields merged with the event's fields (event fields win), redacted.
    pub fields: BTreeMap<String, DetailValue>,
}

/// Destination of log records. `write` must be cheap and must not block.
pub trait LogSink: Send + Sync {
    /// Takes one record.
    ///
    /// # Errors
    ///
    /// Any code: the subscriber still hands the record to the other sinks and keeps the first
    /// error for [`RedactingSubscriber::take_sink_error`].
    fn write(&self, record: &LogRecord) -> crate::Result<()>;
}

/// Options of [`RedactingSubscriber::new`] (TS `LoggerOptions`).
#[derive(Clone, Default)]
pub struct LogOptions {
    /// Stamps [`LogRecord::time`].
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl fmt::Debug for LogOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogOptions")
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

struct SpanEntry {
    /// The span's own fields merged over its parent's at creation (TS child-logger bindings).
    fields: BTreeMap<String, DetailValue>,
    refs: usize,
}

struct Inner {
    /// Distinguishes this subscriber's entries in the per-thread span stack.
    instance: u64,
    sinks: Vec<Arc<dyn LogSink>>,
    threshold: Option<LogLevel>,
    clock: Option<Arc<dyn TimerSource>>,
    spans: Mutex<HashMap<u64, SpanEntry>>,
    next_span: AtomicU64,
    sink_error: Mutex<Option<AppError>>,
}

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Spans entered on this thread, innermost last, tagged with their subscriber instance.
    static ENTERED: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
}

/// A `tracing` subscriber that redacts every record and writes it to every sink (TS
/// `createLogger`).
///
/// Records below the level are dropped (`None` is TS `'silent'`: nothing is written). Spans are
/// always recorded (unless silent), so their fields reach the events of any level inside them.
/// If a sink fails, the others still receive the record and the first error is kept for
/// [`take_sink_error`](Self::take_sink_error): a `tracing` macro cannot return it to the call
/// site, which is where TypeScript rethrew it.
///
/// Clones share the subscriber: a host installs one clone (`tracing::subscriber::set_global_default`
/// or `with_default`) and keeps another to collect sink errors.
#[derive(Clone)]
pub struct RedactingSubscriber {
    inner: Arc<Inner>,
}

impl fmt::Debug for RedactingSubscriber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedactingSubscriber")
            .field("sinks", &self.inner.sinks.len())
            .field("threshold", &self.inner.threshold)
            .finish_non_exhaustive()
    }
}

impl RedactingSubscriber {
    /// A subscriber writing to `sinks` (copied: the list is fixed from now on) every record at
    /// or above `level`; `None` writes nothing.
    pub fn new(sinks: &[Arc<dyn LogSink>], level: Option<LogLevel>, options: LogOptions) -> Self {
        Self {
            inner: Arc::new(Inner {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                sinks: sinks.to_vec(),
                threshold: level,
                clock: options.clock,
                spans: Mutex::new(HashMap::new()),
                next_span: AtomicU64::new(1),
                sink_error: Mutex::new(None),
            }),
        }
    }

    /// The first sink error since the last call, if any.
    pub fn take_sink_error(&self) -> Option<AppError> {
        lock(&self.inner.sink_error).take()
    }

    fn passes(&self, level: Level) -> bool {
        self.inner
            .threshold
            .is_some_and(|t| LogLevel::from_tracing(&level) >= t)
    }

    /// The innermost span of this subscriber entered on this thread.
    fn current(&self) -> Option<u64> {
        ENTERED.with(|stack| {
            stack
                .borrow()
                .iter()
                .rev()
                .find(|(instance, _)| *instance == self.inner.instance)
                .map(|(_, id)| *id)
        })
    }

    fn bindings_of(&self, span: Option<u64>) -> BTreeMap<String, DetailValue> {
        span.and_then(|id| {
            lock(&self.inner.spans)
                .get(&id)
                .map(|entry| entry.fields.clone())
        })
        .unwrap_or_default()
    }

    fn write(&self, record: &LogRecord) {
        let mut first: Option<AppError> = None;
        for sink in &self.inner.sinks {
            if let Err(e) = sink.write(record) {
                first.get_or_insert(e);
            }
        }
        if let Some(e) = first {
            lock(&self.inner.sink_error).get_or_insert(e);
        }
    }
}

/// Collects `tracing` fields as [`DetailValue`]s (the event's `message` separately).
struct FieldVisitor<'a> {
    fields: &'a mut BTreeMap<String, DetailValue>,
    message: Option<&'a mut String>,
}

impl FieldVisitor<'_> {
    fn put(&mut self, field: &Field, value: DetailValue) {
        if field.name() == "message"
            && let Some(message) = self.message.as_deref_mut()
        {
            *message = match value {
                DetailValue::Text(text) => text,
                DetailValue::Int(n) => n.to_string(),
                DetailValue::Bool(b) => b.to_string(),
                other => format!("{other:?}"),
            };
            return;
        }
        self.fields.insert(field.name().to_owned(), value);
    }
}

impl Visit for FieldVisitor<'_> {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.put(field, DetailValue::Text(value.to_string()));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.put(field, DetailValue::Int(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        let value =
            i64::try_from(value).map_or_else(|_| value.to_string().into(), DetailValue::Int);
        self.put(field, value);
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        let value =
            i64::try_from(value).map_or_else(|_| value.to_string().into(), DetailValue::Int);
        self.put(field, value);
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        let value =
            i64::try_from(value).map_or_else(|_| value.to_string().into(), DetailValue::Int);
        self.put(field, value);
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.put(field, DetailValue::Bool(value));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, DetailValue::Text(value.to_owned()));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        let mut text = value.to_string();
        let mut source = value.source();
        while let Some(e) = source {
            text.push_str(": ");
            text.push_str(&e.to_string());
            source = e.source();
        }
        self.put(field, DetailValue::Text(text));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.put(field, DetailValue::Text(format!("{value:?}")));
    }
}

impl Subscriber for RedactingSubscriber {
    fn register_callsite(&self, _metadata: &'static Metadata<'static>) -> Interest {
        // Never `never`: the interest cache is process-wide, and another dispatcher (or a later
        // one) may want the callsite. `enabled` decides per call.
        Interest::sometimes()
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        if metadata.is_span() {
            return self.inner.threshold.is_some();
        }
        self.passes(*metadata.level()) && !self.inner.sinks.is_empty()
    }

    fn new_span(&self, attrs: &Attributes<'_>) -> Id {
        let parent = if let Some(parent) = attrs.parent() {
            Some(parent.into_u64())
        } else if attrs.is_contextual() {
            self.current()
        } else {
            None
        };
        let mut fields = self.bindings_of(parent);
        attrs.record(&mut FieldVisitor {
            fields: &mut fields,
            message: None,
        });
        let id = self.inner.next_span.fetch_add(1, Ordering::Relaxed);
        lock(&self.inner.spans).insert(id, SpanEntry { fields, refs: 1 });
        Id::from_u64(id)
    }

    fn record(&self, span: &Id, values: &Record<'_>) {
        let mut spans = lock(&self.inner.spans);
        if let Some(entry) = spans.get_mut(&span.into_u64()) {
            values.record(&mut FieldVisitor {
                fields: &mut entry.fields,
                message: None,
            });
        }
    }

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        if !self.passes(*event.metadata().level()) || self.inner.sinks.is_empty() {
            return;
        }
        let parent = if let Some(parent) = event.parent() {
            Some(parent.into_u64())
        } else if event.is_contextual() {
            self.current()
        } else {
            None
        };
        let mut merged = self.bindings_of(parent);
        let mut message = String::new();
        event.record(&mut FieldVisitor {
            fields: &mut merged,
            message: Some(&mut message),
        });
        // Depth 1: the record's fields object is the root container, as in TS `redact(merged)`.
        let fields = merged
            .iter()
            .map(|(key, value)| (key.clone(), redact_keyed(key, value, 1)))
            .collect();
        let record = LogRecord {
            level: LogLevel::from_tracing(event.metadata().level()),
            msg: redact(&message).into_owned(),
            time: self.inner.clock.as_ref().map(|clock| clock.now()),
            fields,
        };
        self.write(&record);
    }

    fn enter(&self, span: &Id) {
        let entry = (self.inner.instance, span.into_u64());
        ENTERED.with(|stack| stack.borrow_mut().push(entry));
    }

    fn exit(&self, span: &Id) {
        let entry = (self.inner.instance, span.into_u64());
        ENTERED.with(|stack| {
            let mut stack = stack.borrow_mut();
            if let Some(at) = stack.iter().rposition(|e| *e == entry) {
                stack.remove(at);
            }
        });
    }

    fn clone_span(&self, span: &Id) -> Id {
        if let Some(entry) = lock(&self.inner.spans).get_mut(&span.into_u64()) {
            entry.refs += 1;
        }
        span.clone()
    }

    fn try_close(&self, span: Id) -> bool {
        let mut spans = lock(&self.inner.spans);
        let id = span.into_u64();
        let Some(entry) = spans.get_mut(&id) else {
            return false;
        };
        entry.refs = entry.refs.saturating_sub(1);
        if entry.refs > 0 {
            return false;
        }
        spans.remove(&id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{ErrorCode, Message};
    use crate::release::Release;
    use crate::secret::{REDACTED, Secret};

    #[derive(Default)]
    struct MemorySink {
        records: Mutex<Vec<LogRecord>>,
    }

    impl MemorySink {
        fn records(&self) -> Vec<LogRecord> {
            lock(&self.records).clone()
        }
    }

    impl LogSink for MemorySink {
        fn write(&self, record: &LogRecord) -> crate::Result<()> {
            lock(&self.records).push(record.clone());
            Ok(())
        }
    }

    struct FailingSink(&'static str);

    impl LogSink for FailingSink {
        fn write(&self, _record: &LogRecord) -> crate::Result<()> {
            Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.sink", self.0),
            ))
        }
    }

    fn sinks(list: &[&Arc<MemorySink>]) -> Vec<Arc<dyn LogSink>> {
        list.iter()
            .map(|s| Arc::clone(*s) as Arc<dyn LogSink>)
            .collect()
    }

    fn with<T>(subscriber: &RedactingSubscriber, f: impl FnOnce() -> T) -> T {
        tracing::subscriber::with_default(subscriber.clone(), f)
    }

    fn log_at(level: LogLevel, msg: &str) {
        match level {
            LogLevel::Trace => tracing::trace!("{msg}"),
            LogLevel::Debug => tracing::debug!("{msg}"),
            LogLevel::Info => tracing::info!("{msg}"),
            LogLevel::Warn => tracing::warn!("{msg}"),
            LogLevel::Error => tracing::error!("{msg}"),
        }
    }

    fn text(s: &str) -> DetailValue {
        DetailValue::Text(s.to_owned())
    }

    #[test]
    fn writes_records_at_or_above_the_level_to_every_sink() {
        let a = Arc::new(MemorySink::default());
        let b = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&a, &b]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        with(&log, || {
            tracing::trace!("t");
            tracing::debug!("d");
            tracing::info!("i");
            tracing::warn!(n = 1, "w");
            tracing::error!("e");
        });
        let levels: Vec<LogLevel> = a.records().iter().map(|r| r.level).collect();
        assert_eq!(levels, [LogLevel::Info, LogLevel::Warn, LogLevel::Error]);
        assert_eq!(b.records(), a.records());
        assert_eq!(
            a.records()[1],
            LogRecord {
                level: LogLevel::Warn,
                msg: "w".to_owned(),
                time: None,
                fields: BTreeMap::from([("n".to_owned(), DetailValue::Int(1))]),
            }
        );
    }

    #[test]
    fn trace_level_writes_everything_silent_writes_nothing() {
        let sink = Arc::new(MemorySink::default());
        let all = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Trace),
            LogOptions::default(),
        );
        with(&all, || {
            for level in LOG_LEVELS {
                log_at(level, level.as_str());
            }
        });
        let msgs: Vec<String> = sink.records().into_iter().map(|r| r.msg).collect();
        assert_eq!(msgs, ["trace", "debug", "info", "warn", "error"]);
        let quiet = Arc::new(MemorySink::default());
        let none = RedactingSubscriber::new(&sinks(&[&quiet]), None, LogOptions::default());
        with(&none, || {
            let _span = tracing::error_span!("s", repo_id = "r").entered();
            for level in LOG_LEVELS {
                log_at(level, level.as_str());
            }
        });
        assert_eq!(quiet.records(), Vec::<LogRecord>::new());
    }

    #[test]
    fn works_with_no_sinks() {
        let log = RedactingSubscriber::new(&[], Some(LogLevel::Trace), LogOptions::default());
        with(&log, || tracing::error!("x"));
        assert!(log.take_sink_error().is_none());
    }

    #[test]
    fn child_loggers_merge_bindings_call_fields_win() {
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Debug),
            LogOptions::default(),
        );
        with(&log, || {
            // Spans are the child loggers; a trace-level span still binds at debug.
            let _outer = tracing::trace_span!("outer", repo_id = "r1", a = 1).entered();
            let _inner = tracing::info_span!("inner", correlation_id = "c9", a = 2).entered();
            tracing::debug!(a = 3, b = true, "x");
            tracing::info!("y");
        });
        let records = sink.records();
        assert_eq!(
            records[0].fields,
            BTreeMap::from([
                ("repo_id".to_owned(), text("r1")),
                ("correlation_id".to_owned(), text("c9")),
                ("a".to_owned(), DetailValue::Int(3)),
                ("b".to_owned(), DetailValue::Bool(true)),
            ])
        );
        assert_eq!(
            records[1].fields,
            BTreeMap::from([
                ("repo_id".to_owned(), text("r1")),
                ("correlation_id".to_owned(), text("c9")),
                ("a".to_owned(), DetailValue::Int(2)),
            ])
        );
    }

    struct TickingClock(Mutex<u64>);

    impl TimerSource for TickingClock {
        fn now(&self) -> Duration {
            let mut t = lock(&self.0);
            let now = Duration::from_millis(*t);
            *t += 1;
            now
        }

        fn set_timeout(&self, _delay: Duration, _callback: Box<dyn FnOnce() + Send>) -> Release {
            Release::noop()
        }
    }

    #[test]
    fn stamps_time_from_the_clock_when_given() {
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions {
                clock: Some(Arc::new(TickingClock(Mutex::new(1000)))),
            },
        );
        with(&log, || {
            tracing::info!("a");
            tracing::info!("b");
        });
        let times: Vec<Option<Duration>> = sink.records().iter().map(|r| r.time).collect();
        assert_eq!(
            times,
            [
                Some(Duration::from_millis(1000)),
                Some(Duration::from_millis(1001))
            ]
        );
        assert_eq!(
            serde_json::to_value(&sink.records()[0]).unwrap(),
            serde_json::json!({ "level": "info", "msg": "a", "time": 1000, "fields": {} })
        );
    }

    #[test]
    fn redacts_message_and_fields() {
        let sink = Arc::new(MemorySink::default());
        // Unique per run: a registered secret masks text in every test of this process.
        let token = Secret::new(format!(
            "logger-secret-{:x}",
            std::process::id() ^ 0x5eed_1234
        ));
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        with(&log, || {
            let _span = tracing::info_span!("req", url = "https://bob:pw@example.com/r").entered();
            tracing::info!(
                password = "x",
                header = format!("Authorization: Bearer {}", token.expose()),
                "push https://u:p@h/ with {}",
                token.expose()
            );
        });
        assert_eq!(
            sink.records()[0],
            LogRecord {
                level: LogLevel::Info,
                msg: format!("push https://{REDACTED}@h/ with {REDACTED}"),
                time: None,
                fields: BTreeMap::from([
                    ("password".to_owned(), text(REDACTED)),
                    (
                        "header".to_owned(),
                        text(&format!("Authorization: Bearer {REDACTED}"))
                    ),
                    (
                        "url".to_owned(),
                        text(&format!("https://{REDACTED}@example.com/r"))
                    ),
                ]),
            }
        );
    }

    #[test]
    fn a_throwing_sink_does_not_starve_the_others_the_error_is_rethrown() {
        let good = Arc::new(MemorySink::default());
        let bad: Arc<dyn LogSink> = Arc::new(FailingSink("disk full"));
        let list: Vec<Arc<dyn LogSink>> =
            vec![Arc::clone(&bad), Arc::clone(&good) as Arc<dyn LogSink>, bad];
        let log = RedactingSubscriber::new(&list, Some(LogLevel::Info), LogOptions::default());
        with(&log, || tracing::info!("x"));
        let e = log.take_sink_error().expect("the sink error is kept");
        assert_eq!(e.message().fallback, "disk full");
        assert_eq!(good.records().len(), 1);
        assert!(log.take_sink_error().is_none());
    }

    #[test]
    fn copies_the_sink_list() {
        let mut list: Vec<Arc<dyn LogSink>> = Vec::new();
        let log = RedactingSubscriber::new(&list, Some(LogLevel::Info), LogOptions::default());
        let late = Arc::new(MemorySink::default());
        list.push(Arc::clone(&late) as Arc<dyn LogSink>);
        with(&log, || tracing::info!("x"));
        assert_eq!(late.records(), Vec::<LogRecord>::new());
    }

    #[test]
    fn rethrows_the_first_sink_error_object() {
        let list: Vec<Arc<dyn LogSink>> = vec![
            Arc::new(FailingSink("first")),
            Arc::new(FailingSink("second")),
        ];
        let log = RedactingSubscriber::new(&list, Some(LogLevel::Info), LogOptions::default());
        with(&log, || tracing::warn!("x"));
        assert_eq!(log.take_sink_error().unwrap().message().fallback, "first");
    }

    #[test]
    fn records_without_fields_carry_only_the_bindings_object() {
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        with(&log, || tracing::info!("plain"));
        assert!(sink.records()[0].fields.is_empty());
        assert_eq!(sink.records()[0].msg, "plain");
    }

    // ---- Rust-only ----

    #[test]
    fn spans_are_per_thread_and_closed_spans_are_forgotten() {
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        with(&log, || {
            {
                let span = tracing::info_span!("a", repo_id = "r1");
                let _entered = span.enter();
                tracing::info!("inside");
                span.record("repo_id", "r2");
                tracing::info!("recorded");
            }
            tracing::info!("outside");
            // An explicit parent works without entering it.
            let parent = tracing::info_span!("p", k = "v");
            tracing::info!(parent: &parent, "explicit");
        });
        let records = sink.records();
        assert_eq!(records[0].fields.get("repo_id"), Some(&text("r1")));
        assert_eq!(records[1].fields.get("repo_id"), Some(&text("r2")));
        assert!(records[2].fields.is_empty());
        assert_eq!(records[3].fields.get("k"), Some(&text("v")));
        assert!(lock(&log.inner.spans).is_empty());
    }

    #[test]
    fn levels_options_and_subscribers_print_without_their_contents() {
        assert_eq!(LogLevel::Warn.to_string(), "warn");
        for (level, expected) in [
            (Level::TRACE, LogLevel::Trace),
            (Level::DEBUG, LogLevel::Debug),
            (Level::INFO, LogLevel::Info),
            (Level::WARN, LogLevel::Warn),
            (Level::ERROR, LogLevel::Error),
        ] {
            assert_eq!(LogLevel::from_tracing(&level), expected);
        }
        assert_eq!(
            format!("{:?}", LogOptions::default()),
            "LogOptions { clock: false }"
        );
        let log = RedactingSubscriber::new(&[], Some(LogLevel::Info), LogOptions::default());
        assert_eq!(
            format!("{log:?}"),
            "RedactingSubscriber { sinks: 0, threshold: Some(Info), .. }"
        );
    }

    #[test]
    fn explicit_roots_unknown_spans_and_shared_span_handles() {
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        with(&log, || {
            let _outer = tracing::info_span!("outer", repo_id = "r1").entered();
            // `parent: None` opts out of the current span, for spans and events alike.
            let root = tracing::info_span!(parent: None, "root", k = 1);
            tracing::info!(parent: &root, "in root");
            tracing::info!(parent: None, "no parent");
            // A cloned handle keeps the span alive until the last one is dropped.
            let copy = root.clone();
            drop(root);
            tracing::info!(parent: &copy, "still there");
            tracing::info!(message = 3, n = 5_i128, wide = u128::MAX, small = 7_u128);
        });
        let records = sink.records();
        assert_eq!(
            records[0].fields,
            BTreeMap::from([("k".to_owned(), DetailValue::Int(1))])
        );
        assert!(records[1].fields.is_empty());
        assert_eq!(records[2].fields.get("k"), Some(&DetailValue::Int(1)));
        assert_eq!(records[3].msg, "3");
        assert_eq!(records[3].fields.get("n"), Some(&DetailValue::Int(5)));
        assert_eq!(
            records[3].fields.get("wide"),
            Some(&text(&u128::MAX.to_string()))
        );
        assert_eq!(records[3].fields.get("small"), Some(&DetailValue::Int(7)));
        assert!(lock(&log.inner.spans).is_empty());

        // Ids this subscriber never issued are ignored.
        let unknown = Id::from_u64(9_999);
        assert!(!log.try_close(unknown.clone()));
        assert_eq!(log.clone_span(&unknown), unknown);
        log.record_follows_from(&unknown, &unknown);
        log.exit(&unknown);
        // Silent subscribers and subscribers without sinks enable nothing.
        let none = RedactingSubscriber::new(&sinks(&[&sink]), None, LogOptions::default());
        let no_sinks = RedactingSubscriber::new(&[], Some(LogLevel::Trace), LogOptions::default());
        with(&none, || tracing::error!("dropped"));
        with(&no_sinks, || tracing::error!("dropped"));
        assert_eq!(sink.records().len(), 4);
    }

    #[test]
    fn values_of_every_field_type_are_recorded_and_errors_keep_their_chain() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl fmt::Display for Outer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("outer")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        let err = Outer(std::io::Error::other("inner"));
        with(&log, || {
            tracing::info!(
                f = 1.5_f64,
                u = u64::MAX,
                i = -3_i64,
                d = ?vec![1, 2],
                e = &err as &(dyn std::error::Error + 'static),
                "m"
            );
        });
        let fields = &sink.records()[0].fields;
        assert_eq!(fields.get("f"), Some(&text("1.5")));
        assert_eq!(fields.get("u"), Some(&text(&u64::MAX.to_string())));
        assert_eq!(fields.get("i"), Some(&DetailValue::Int(-3)));
        assert_eq!(fields.get("d"), Some(&text("[1, 2]")));
        assert_eq!(fields.get("e"), Some(&text("outer: inner")));
    }

    #[test]
    fn enabled_answers_by_level_sinks_and_silence() {
        let sink = Arc::new(MemorySink::default());
        let info = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        with(&info, || {
            assert!(tracing::event_enabled!(Level::INFO));
            assert!(!tracing::event_enabled!(Level::DEBUG));
            assert!(tracing::span_enabled!(Level::TRACE));
        });
        let no_sinks = RedactingSubscriber::new(&[], Some(LogLevel::Trace), LogOptions::default());
        with(&no_sinks, || {
            assert!(!tracing::event_enabled!(Level::ERROR));
        });
        let silent = RedactingSubscriber::new(&sinks(&[&sink]), None, LogOptions::default());
        with(&silent, || {
            assert!(!tracing::span_enabled!(Level::ERROR));
            assert!(!tracing::event_enabled!(Level::ERROR));
        });
    }

    /// Hands every event to the inner subscriber without asking `enabled` first, as a
    /// dispatcher that wraps it may do.
    struct Unfiltered(RedactingSubscriber);

    impl Subscriber for Unfiltered {
        fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
            Interest::always()
        }
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, attrs: &Attributes<'_>) -> Id {
            self.0.new_span(attrs)
        }
        fn record(&self, span: &Id, values: &Record<'_>) {
            self.0.record(span, values);
        }
        fn record_follows_from(&self, span: &Id, follows: &Id) {
            self.0.record_follows_from(span, follows);
        }
        fn event(&self, event: &Event<'_>) {
            self.0.event(event);
        }
        fn enter(&self, span: &Id) {
            self.0.enter(span);
        }
        fn exit(&self, span: &Id) {
            self.0.exit(span);
        }
    }

    #[test]
    fn an_event_below_the_level_is_dropped_even_when_enabled_was_not_asked() {
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        tracing::subscriber::with_default(Unfiltered(log), || {
            tracing::debug!("hidden");
            tracing::info!("shown");
        });
        let messages: Vec<String> = sink.records().iter().map(|r| r.msg.clone()).collect();
        assert_eq!(messages, ["shown"]);
    }

    #[test]
    fn leaving_a_span_drops_its_fields_and_keeps_the_outer_ones() {
        let sink = Arc::new(MemorySink::default());
        let log = RedactingSubscriber::new(
            &sinks(&[&sink]),
            Some(LogLevel::Info),
            LogOptions::default(),
        );
        with(&log, || {
            let outer = tracing::info_span!("outer", a = 1_i64);
            let outer_guard = outer.enter();
            {
                let inner = tracing::info_span!("inner", b = 2_i64);
                let _inner_guard = inner.enter();
                tracing::info!("both");
            }
            tracing::info!("outer only");
            drop(outer_guard);
            tracing::info!("none");
        });
        let fields: Vec<Vec<String>> = sink
            .records()
            .iter()
            .map(|r| r.fields.keys().cloned().collect())
            .collect();
        assert_eq!(fields, [vec!["a", "b"], vec!["a"], vec![]]);
    }
}
