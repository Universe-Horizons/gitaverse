//! Where the CLI writes (TS `TextSink`, `CliIo`): the command's output on `stdout`, errors and
//! log lines on `stderr`.

use std::fmt;
use std::io::Write as _;
use std::sync::Arc;

use gitaverse_adapter_os::TextStream;

/// A text destination of the CLI (TS `TextSink`). Writing never fails: a closed stream (a pipe
/// whose reader went away) has nobody left to tell.
pub trait TextSink: Send + Sync {
    /// Writes `text` as it is.
    fn write(&self, text: &str);
}

/// The output streams of one run (TS `CliIo`).
#[derive(Clone)]
pub struct CliIo {
    /// The command's output (text or `--json`), nothing else.
    pub stdout: Arc<dyn TextSink>,
    /// Errors, usage messages and log lines.
    pub stderr: Arc<dyn TextSink>,
}

impl fmt::Debug for CliIo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CliIo").finish_non_exhaustive()
    }
}

impl CliIo {
    /// The process's standard output and standard error.
    pub fn process() -> Self {
        Self {
            stdout: Arc::new(ProcessStdout),
            stderr: Arc::new(ProcessStderr),
        }
    }
}

/// The process's standard output (flushed after every write, so a reader sees each line at
/// once).
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessStdout;

impl TextSink for ProcessStdout {
    fn write(&self, text: &str) {
        let mut out = std::io::stdout().lock();
        // A closed pipe leaves nobody to report the failure to.
        let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    }
}

/// The process's standard error.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessStderr;

impl TextSink for ProcessStderr {
    fn write(&self, text: &str) {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(text.as_bytes()).and_then(|()| err.flush());
    }
}

/// A [`TextSink`] as the text stream of the adapter's console log sink (TS
/// `ConsoleLoggerSink({ stream: io.stderr })`).
pub(crate) struct SinkStream(pub(crate) Arc<dyn TextSink>);

impl TextStream for SinkStream {
    fn write_text(&self, text: &str) -> std::io::Result<()> {
        self.0.write(text);
        Ok(())
    }
}
