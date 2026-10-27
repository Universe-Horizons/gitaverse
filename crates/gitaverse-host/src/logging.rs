//! Log destinations of a core and the plumbing that keeps one subscriber per core: the
//! [`CoreSink`] trait (a kernel `LogSink` the core can flush, TS `LoggerSink.flush`), and the
//! spawner wrapper that runs every task the core spawns with the core's dispatcher
//! (rust-coding-standards.md §14.8).

use std::sync::Arc;

use gitaverse_adapter_os::{ConsoleLogSink, JsonLinesSink, RingBufferSink};
use gitaverse_api::{LogEventSink, Spawner};
use gitaverse_kernel::{BoxFuture, LogSink, Result};
use tracing::Dispatch;
use tracing::instrument::WithSubscriber as _;

/// A log destination of a core (TS `LoggerSink`): a kernel [`LogSink`] that `Core::dispose`
/// flushes last. The default `flush` has nothing to do.
pub trait CoreSink: LogSink {
    /// Writes out what the sink buffers.
    ///
    /// # Errors
    ///
    /// Any; the core logs `core.sink.flushFailed` and flushes the other sinks.
    fn flush(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

impl CoreSink for ConsoleLogSink {}

impl CoreSink for RingBufferSink {}

impl CoreSink for LogEventSink {}

impl CoreSink for JsonLinesSink {
    fn flush(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            JsonLinesSink::flush(self).await;
            Ok(())
        })
    }
}

/// `spawn` with every task running under `dispatch` (TS: one logger per core).
pub(crate) fn with_dispatch(spawn: Spawner, dispatch: Dispatch) -> Spawner {
    Arc::new(move |fut| {
        let dispatch = dispatch.clone();
        spawn(Box::pin(fut.with_subscriber(dispatch)));
    })
}
