//! Forwarding of log records as `log` events (port of `groups/log-events.ts`): a kernel
//! [`LogSink`] the host adds to its logger, read by the read group.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_kernel::{LogLevel, LogRecord, LogSink, Release, Result};

/// A source of log records (TS `LogSource`).
pub trait LogSource: Send + Sync {
    /// Calls `f` with every record; dropping the handle unsubscribes.
    fn on(&self, f: Box<dyn Fn(&LogRecord) + Send + Sync>) -> Release;
}

type Listener = Arc<dyn Fn(&LogRecord) + Send + Sync>;

#[derive(Default)]
struct Listeners {
    entries: Vec<(u64, Listener)>,
}

static NEXT_SINK: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// The sinks whose listeners run on this thread (re-entrancy guard).
    static FORWARDING: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// A `LogSink` that republishes records at or above its level to its listeners (TS
/// `LogEventSink`; `None` is TS `'silent'`: nothing is republished). Records written while a
/// listener runs are not republished, so a listener that logs (the server warning about a
/// dropped event) cannot loop.
pub struct LogEventSink {
    level: Option<LogLevel>,
    listeners: Arc<Mutex<Listeners>>,
    instance: u64,
    ids: AtomicU64,
}

impl std::fmt::Debug for LogEventSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogEventSink")
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}

impl Default for LogEventSink {
    /// Republishes `info` and above (the TS default).
    fn default() -> Self {
        Self::new(Some(LogLevel::Info))
    }
}

impl LogEventSink {
    /// A sink republishing records at or above `level` (`None`: none).
    pub fn new(level: Option<LogLevel>) -> Self {
        Self {
            level,
            listeners: Arc::default(),
            instance: NEXT_SINK.fetch_add(1, Ordering::Relaxed),
            ids: AtomicU64::new(0),
        }
    }

    fn listeners(&self) -> Vec<Listener> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .iter()
            .map(|(_, l)| Arc::clone(l))
            .collect()
    }
}

/// Leaves the re-entrancy guard even when a listener panics.
struct Leave(u64);

impl Drop for Leave {
    fn drop(&mut self) {
        FORWARDING.with(|f| f.borrow_mut().retain(|i| *i != self.0));
    }
}

impl LogSink for LogEventSink {
    fn write(&self, record: &LogRecord) -> Result<()> {
        if self.level.is_none_or(|l| record.level < l) {
            return Ok(());
        }
        let entered = FORWARDING.with(|f| {
            let mut f = f.borrow_mut();
            if f.contains(&self.instance) {
                false
            } else {
                f.push(self.instance);
                true
            }
        });
        if !entered {
            return Ok(());
        }
        let _leave = Leave(self.instance);
        for listener in self.listeners() {
            listener(record);
        }
        Ok(())
    }
}

impl LogSource for LogEventSink {
    fn on(&self, f: Box<dyn Fn(&LogRecord) + Send + Sync>) -> Release {
        let id = self.ids.fetch_add(1, Ordering::SeqCst);
        {
            let mut listeners = self
                .listeners
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            listeners.entries.push((id, Arc::from(f)));
        }
        let weak = Arc::downgrade(&self.listeners);
        Release::new(move || {
            if let Some(listeners) = weak.upgrade() {
                listeners
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entries
                    .retain(|(i, _)| *i != id);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    //! Port of `groups/log-events.test.ts`.

    use std::collections::BTreeMap;

    use gitaverse_kernel::{LogOptions, RedactingSubscriber};

    use super::*;

    fn record(level: LogLevel, msg: &str) -> LogRecord {
        LogRecord {
            level,
            msg: msg.to_owned(),
            time: None,
            fields: BTreeMap::new(),
        }
    }

    fn collect(sink: &LogEventSink) -> (Arc<Mutex<Vec<String>>>, Release) {
        let got: Arc<Mutex<Vec<String>>> = Arc::default();
        let into = Arc::clone(&got);
        let release = sink.on(Box::new(move |r| into.lock().unwrap().push(r.msg.clone())));
        (got, release)
    }

    #[test]
    fn forwards_records_at_or_above_its_level() {
        let sink = Arc::new(LogEventSink::new(Some(LogLevel::Warn)));
        let (got, sub) = collect(&sink);
        let sinks: [Arc<dyn LogSink>; 1] = [Arc::clone(&sink) as Arc<dyn LogSink>];
        let subscriber =
            RedactingSubscriber::new(&sinks, Some(LogLevel::Trace), LogOptions::default());
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("quiet");
            tracing::warn!(a = 1, "loud");
            tracing::error!("louder");
            sub.release();
            tracing::error!("after release");
        });
        assert_eq!(*got.lock().unwrap(), ["loud", "louder"]);
    }

    #[test]
    fn does_not_republish_records_logged_by_its_own_listeners() {
        let sink = Arc::new(LogEventSink::default());
        let sinks: [Arc<dyn LogSink>; 1] = [Arc::clone(&sink) as Arc<dyn LogSink>];
        let subscriber =
            RedactingSubscriber::new(&sinks, Some(LogLevel::Trace), LogOptions::default());
        let got: Arc<Mutex<Vec<String>>> = Arc::default();
        let into = Arc::clone(&got);
        let _sub = sink.on(Box::new(move |r| {
            into.lock().unwrap().push(r.msg.clone());
            tracing::warn!("logged from a listener");
        }));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("first");
        });
        assert_eq!(*got.lock().unwrap(), ["first"]);
    }

    #[test]
    fn defaults_to_info_and_ignores_silent() {
        let sink = LogEventSink::default();
        let (got, _sub) = collect(&sink);
        sink.write(&record(LogLevel::Debug, "d")).unwrap();
        sink.write(&record(LogLevel::Info, "i")).unwrap();
        assert_eq!(*got.lock().unwrap(), ["i"]);
        let silent = LogEventSink::new(None);
        let (silent_got, _sub2) = collect(&silent);
        silent.write(&record(LogLevel::Error, "e")).unwrap();
        assert!(silent_got.lock().unwrap().is_empty());
    }
}
