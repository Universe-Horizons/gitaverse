//! Log sinks (port of `log/sinks.ts`): kernel [`LogSink`]s behind the `RedactingSubscriber`
//! (coding standards §8): the diagnostics ring buffer, a console sink, and JSON lines written
//! by a background thread (the pino sink).

use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use event_listener::Event;
use gitaverse_kernel::{LogLevel, LogRecord, LogSink, Result};

use crate::internal::lock;

/// Keeps the last `capacity` records in memory (diagnostics export, `doctor`). `write` is
/// O(1).
pub struct RingBufferSink {
    capacity: NonZeroUsize,
    records: Mutex<VecDeque<LogRecord>>,
}

impl fmt::Debug for RingBufferSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RingBufferSink")
            .field("capacity", &self.capacity)
            .field("len", &lock(&self.records).len())
            .finish()
    }
}

impl RingBufferSink {
    /// A buffer keeping at most `capacity` records.
    pub fn new(capacity: NonZeroUsize) -> Self {
        Self {
            capacity,
            records: Mutex::new(VecDeque::with_capacity(capacity.get().min(4096))),
        }
    }

    /// The kept records, oldest first (a copy).
    pub fn snapshot(&self) -> Vec<LogRecord> {
        lock(&self.records).iter().cloned().collect()
    }

    /// Drops every kept record.
    pub fn clear(&self) {
        lock(&self.records).clear();
    }
}

impl LogSink for RingBufferSink {
    fn write(&self, record: &LogRecord) -> Result<()> {
        let mut records = lock(&self.records);
        if records.len() == self.capacity.get() {
            records.pop_front();
        }
        records.push_back(record.clone());
        Ok(())
    }
}

/// Where a [`ConsoleLogSink`] writes.
pub trait TextStream: Send + Sync {
    /// Writes `text`; failures are ignored by the sink (logging is best effort).
    ///
    /// # Errors
    ///
    /// The I/O error of the destination.
    fn write_text(&self, text: &str) -> io::Result<()>;
}

/// The process's standard error (stdout is reserved for command output such as `--json`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Stderr;

impl TextStream for Stderr {
    fn write_text(&self, text: &str) -> io::Result<()> {
        io::stderr().lock().write_all(text.as_bytes())
    }
}

/// Human-readable single-line records on a text stream: `LEVEL msg {"field":...}`.
pub struct ConsoleLogSink {
    stream: Arc<dyn TextStream>,
    level: Option<LogLevel>,
}

impl fmt::Debug for ConsoleLogSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConsoleLogSink")
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}

impl Default for ConsoleLogSink {
    fn default() -> Self {
        Self::new(Arc::new(Stderr), Some(LogLevel::Trace))
    }
}

impl ConsoleLogSink {
    /// A sink writing records at or above `level` to `stream`; `None` writes nothing (TS
    /// `'silent'`).
    pub fn new(stream: Arc<dyn TextStream>, level: Option<LogLevel>) -> Self {
        Self { stream, level }
    }
}

/// The record line of a [`ConsoleLogSink`].
fn console_line(record: &LogRecord) -> String {
    let fields = if record.fields.is_empty() {
        String::new()
    } else {
        format!(
            " {}",
            serde_json::to_string(&record.fields)
                .unwrap_or_else(|_| "\"[unserialisable]\"".to_owned())
        )
    };
    // Messages are single-line by convention; escaping keeps one record per line regardless.
    let msg = record.msg.replace("\r\n", "\\n").replace('\n', "\\n");
    format!(
        "{:<5} {msg}{fields}\n",
        record.level.as_str().to_uppercase()
    )
}

impl LogSink for ConsoleLogSink {
    fn write(&self, record: &LogRecord) -> Result<()> {
        if self.level.is_some_and(|min| record.level >= min) {
            let _ = self.stream.write_text(&console_line(record));
        }
        Ok(())
    }
}

/// Options of [`JsonLinesSink`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsonLinesSinkOptions {
    /// Log file (parent directories are created); `None`: standard error.
    pub file: Option<PathBuf>,
    /// Records below this level are dropped; `None` writes nothing (TS `'silent'`).
    pub level: Option<LogLevel>,
}

/// pino's numeric levels.
fn pino_level(level: LogLevel) -> u8 {
    match level {
        LogLevel::Trace => 10,
        LogLevel::Debug => 20,
        LogLevel::Info => 30,
        LogLevel::Warn => 40,
        LogLevel::Error => 50,
    }
}

/// One JSON line in pino's layout: `level`, `time` (epoch milliseconds), `pid`, the record's
/// fields at the top level, `t` (the subscriber clock's time, when set) and `msg`.
fn json_line(record: &LogRecord) -> Vec<u8> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut line = format!(
        "{{\"level\":{},\"time\":{time},\"pid\":{}",
        pino_level(record.level),
        std::process::id()
    );
    for (key, value) in &record.fields {
        if let (Ok(k), Ok(v)) = (serde_json::to_string(key), serde_json::to_string(value)) {
            line.push(',');
            line.push_str(&k);
            line.push(':');
            line.push_str(&v);
        }
    }
    if let Some(t) = record.time {
        let _ = write!(line, ",\"t\":{}", t.as_millis());
    }
    let msg = serde_json::to_string(&record.msg).unwrap_or_else(|_| "\"\"".to_owned());
    let _ = writeln!(line, ",\"msg\":{msg}}}");
    line.into_bytes()
}

/// Where the writer is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    /// Taking records.
    #[default]
    Open,
    /// `dispose` was called: the queue drains, then the destination closes.
    Disposed,
    /// The writer thread ended.
    Closed,
}

#[derive(Default)]
struct WriterState {
    lines: VecDeque<Vec<u8>>,
    writing: bool,
    failed: bool,
    phase: Phase,
}

impl WriterState {
    fn disposed(&self) -> bool {
        self.phase != Phase::Open
    }
}

struct WriterShared {
    state: Mutex<WriterState>,
    /// Wakes the writer thread.
    work: Condvar,
    /// Wakes `flush` and `dispose` waiters after every batch and at the end.
    idle: Event,
}

impl WriterShared {
    fn fail(&self) {
        let mut state = lock(&self.state);
        state.failed = true;
        state.lines.clear();
        state.writing = false;
        drop(state);
        self.idle.notify(usize::MAX);
    }
}

enum Destination {
    File(std::fs::File),
    Stderr,
}

impl Destination {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::File(file) => file.write_all(bytes),
            Self::Stderr => io::stderr().lock().write_all(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::File(file) => file.flush(),
            Self::Stderr => io::stderr().lock().flush(),
        }
    }
}

fn open_destination(file: Option<&PathBuf>) -> io::Result<Destination> {
    let Some(path) = file else {
        return Ok(Destination::Stderr);
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new().append(true).create(true).open(path)?;
    Ok(Destination::File(file))
}

fn writer_loop(shared: &WriterShared, file: Option<&PathBuf>) {
    let Ok(mut destination) = open_destination(file) else {
        shared.fail();
        lock(&shared.state).phase = Phase::Closed;
        shared.idle.notify(usize::MAX);
        return;
    };
    loop {
        let batch: Vec<Vec<u8>> = {
            let mut state = lock(&shared.state);
            while state.lines.is_empty() && !state.disposed() {
                state = shared
                    .work
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            if state.lines.is_empty() && state.disposed() {
                let _ = destination.flush();
                // A file is closed when the destination drops; stderr stays open.
                drop(destination);
                state.phase = Phase::Closed;
                drop(state);
                shared.idle.notify(usize::MAX);
                return;
            }
            state.writing = true;
            state.lines.drain(..).collect()
        };
        let mut ok = true;
        for line in &batch {
            if destination.write_all(line).is_err() {
                ok = false;
                break;
            }
        }
        if ok && destination.flush().is_err() {
            ok = false;
        }
        if ok {
            lock(&shared.state).writing = false;
            shared.idle.notify(usize::MAX);
        } else {
            // Best effort: a failed destination drops further records instead of buffering
            // them in memory.
            shared.fail();
        }
    }
}

/// JSON lines written by a background thread, so `write` never blocks on I/O (the port of the
/// pino sink with its asynchronous destination). Records keep their fields at the top level;
/// `t` carries the subscriber clock's time when set. [`flush`](Self::flush) waits for buffered
/// output; [`dispose`](Self::dispose) flushes and closes a log file.
///
/// Logging is best effort: when the destination fails (the file cannot be created, the disk is
/// full, the directory was deleted), the sink drops further records instead of buffering them,
/// and `flush` and `dispose` still resolve.
pub struct JsonLinesSink {
    shared: Arc<WriterShared>,
    level: Option<LogLevel>,
}

impl fmt::Debug for JsonLinesSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.shared.state);
        f.debug_struct("JsonLinesSink")
            .field("level", &self.level)
            .field("queued", &state.lines.len())
            .field("failed", &state.failed)
            .finish_non_exhaustive()
    }
}

impl JsonLinesSink {
    /// A sink with `options`; its writer thread opens the destination.
    pub fn new(options: JsonLinesSinkOptions) -> Self {
        let shared = Arc::new(WriterShared {
            state: Mutex::new(WriterState::default()),
            work: Condvar::new(),
            idle: Event::new(),
        });
        let thread_shared = Arc::clone(&shared);
        let file = options.file;
        let spawned = std::thread::Builder::new()
            .name("gitaverse-log".into())
            .spawn(move || writer_loop(&thread_shared, file.as_ref()));
        if spawned.is_err() {
            shared.fail();
            lock(&shared.state).phase = Phase::Closed;
        }
        Self {
            shared,
            level: options.level,
        }
    }

    /// Resolves when every record written so far reached the OS (or the destination failed).
    pub async fn flush(&self) {
        loop {
            let listener = self.shared.idle.listen();
            {
                let state = lock(&self.shared.state);
                if state.failed
                    || state.phase == Phase::Closed
                    || (state.lines.is_empty() && !state.writing)
                {
                    return;
                }
            }
            listener.await;
        }
    }

    /// Flushes and closes the destination (a log file; standard error stays open). Later
    /// records are dropped. Idempotent.
    pub async fn dispose(&self) {
        {
            let mut state = lock(&self.shared.state);
            if state.phase == Phase::Open {
                state.phase = Phase::Disposed;
            }
        }
        self.shared.work.notify_all();
        loop {
            let listener = self.shared.idle.listen();
            if lock(&self.shared.state).phase == Phase::Closed {
                return;
            }
            listener.await;
        }
    }
}

impl Drop for JsonLinesSink {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.shared.state);
            if state.phase == Phase::Open {
                state.phase = Phase::Disposed;
            }
        }
        self.shared.work.notify_all();
    }
}

impl LogSink for JsonLinesSink {
    fn write(&self, record: &LogRecord) -> Result<()> {
        if self.level.is_none_or(|min| record.level < min) {
            return Ok(());
        }
        let line = json_line(record);
        let mut state = lock(&self.shared.state);
        if state.disposed() || state.failed {
            return Ok(());
        }
        state.lines.push_back(line);
        drop(state);
        self.shared.work.notify_one();
        Ok(())
    }
}

#[cfg(test)]
#[path = "log_tests.rs"]
mod tests;
