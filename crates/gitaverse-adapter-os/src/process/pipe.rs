//! Single-consumer byte streams over a child's stdout or stderr pipe (port of
//! `process/pipe-iterable.ts`).
//!
//! TypeScript read the pipe from construction into a queue capped by a high-water mark and
//! paused the pipe above it. Here the stream reads only while it is polled, so the queue is the
//! OS pipe buffer: a child that writes faster than the consumer reads blocks in its next write
//! (back-pressure), and nothing is lost before the first poll. When the consumer drops a stream
//! before its end, the pipe moves to a [`DiscardSlot`] that the handle's `exit` future drains,
//! so the child does not block forever (TS discarded the rest after an early `break`).

use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};

use event_listener::Event;
use futures_lite::Stream;
use futures_lite::io::{AsyncRead, AsyncReadExt as _};

use crate::internal::lock;

/// Bytes read per chunk at most.
const CHUNK: usize = 64 * 1024;

type Pipe = Pin<Box<dyn AsyncRead + Send>>;

/// Where a stream dropped before its end leaves its pipe, to be drained.
#[derive(Default)]
pub(crate) struct DiscardSlot {
    pipe: Mutex<Option<Pipe>>,
    filled: Event,
}

impl DiscardSlot {
    fn put(&self, pipe: Pipe) {
        *lock(&self.pipe) = Some(pipe);
        self.filled.notify(usize::MAX);
    }

    /// Reads the discarded pipe to its end once there is one; never resolves (it runs next to
    /// the exit status, which ends the race).
    pub(crate) async fn drain_forever(&self) {
        loop {
            let pipe = lock(&self.pipe).take();
            if let Some(mut pipe) = pipe {
                let mut buf = vec![0u8; CHUNK];
                while let Ok(n) = pipe.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                }
                std::future::pending::<()>().await;
            }
            let listener = self.filled.listen();
            if lock(&self.pipe).is_some() {
                continue;
            }
            listener.await;
        }
    }
}

/// A chunked stream over one pipe. Ends at end of file or on a read error (pipe errors end the
/// stream; the exit status carries the outcome).
pub(crate) struct PipeStream {
    pipe: Option<Pipe>,
    buf: Vec<u8>,
    slot: std::sync::Arc<DiscardSlot>,
}

impl PipeStream {
    pub(crate) fn new(
        pipe: impl AsyncRead + Send + 'static,
        slot: std::sync::Arc<DiscardSlot>,
    ) -> Self {
        Self {
            pipe: Some(Box::pin(pipe)),
            buf: vec![0u8; CHUNK],
            slot,
        }
    }
}

impl Stream for PipeStream {
    type Item = Vec<u8>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Vec<u8>>> {
        let this = self.get_mut();
        let Some(pipe) = this.pipe.as_mut() else {
            return Poll::Ready(None);
        };
        match pipe.as_mut().poll_read(cx, &mut this.buf) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(n)) if n > 0 => Poll::Ready(this.buf.get(..n).map(<[u8]>::to_vec)),
            Poll::Ready(_) => {
                this.pipe = None;
                Poll::Ready(None)
            }
        }
    }
}

impl Drop for PipeStream {
    fn drop(&mut self) {
        if let Some(pipe) = self.pipe.take() {
            self.slot.put(pipe);
        }
    }
}

#[cfg(test)]
#[path = "pipe_tests.rs"]
mod tests;
