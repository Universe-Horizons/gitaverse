//! Log capture (the `RecordingLogger` of the TypeScript tests): a `tracing` layer installed for
//! the current thread that records every event's level, message and fields.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

use crate::exec::lock;

#[derive(Debug, Clone)]
pub(crate) struct LogRecord {
    pub(crate) level: Level,
    pub(crate) message: String,
    pub(crate) fields: BTreeMap<String, String>,
}

#[derive(Default)]
struct Visitor {
    message: String,
    fields: BTreeMap<String, String>,
}

impl Visit for Visitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields
            .insert(field.name().to_owned(), value.to_owned());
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

struct Capture(Arc<Mutex<Vec<LogRecord>>>);

impl<S: Subscriber> Layer<S> for Capture {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = Visitor::default();
        event.record(&mut visitor);
        lock(&self.0).push(LogRecord {
            level: *event.metadata().level(),
            message: visitor.message,
            fields: visitor.fields,
        });
    }
}

/// Runs `f` with a capturing subscriber on this thread; returns its result and the records.
pub(crate) fn capture_logs<T>(f: impl FnOnce() -> T) -> (T, Vec<LogRecord>) {
    let records: Arc<Mutex<Vec<LogRecord>>> = Arc::default();
    let subscriber = tracing_subscriber::registry().with(Capture(Arc::clone(&records)));
    let out = tracing::subscriber::with_default(subscriber, f);
    let records = lock(&records).clone();
    (out, records)
}
