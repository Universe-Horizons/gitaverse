//! Port of the `PipeIterable` cases of `process/process.test.ts`, over in-memory readers.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::StreamExt as _;
use futures_lite::future::block_on;

use super::*;

/// Yields the queued chunks (or errors), then end of file; counts reads.
struct ChunkReader {
    chunks: VecDeque<io::Result<Vec<u8>>>,
    reads: Arc<AtomicUsize>,
}

impl ChunkReader {
    fn new(chunks: Vec<io::Result<Vec<u8>>>) -> (Self, Arc<AtomicUsize>) {
        let reads = Arc::new(AtomicUsize::new(0));
        (
            Self {
                chunks: chunks.into(),
                reads: Arc::clone(&reads),
            },
            reads,
        )
    }
}

impl AsyncRead for ChunkReader {
    fn poll_read(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.reads.fetch_add(1, Ordering::SeqCst);
        match this.chunks.pop_front() {
            None => Poll::Ready(Ok(0)),
            Some(Err(e)) => Poll::Ready(Err(e)),
            Some(Ok(chunk)) => {
                let n = chunk.len().min(buf.len());
                buf[..n].copy_from_slice(&chunk[..n]);
                Poll::Ready(Ok(n))
            }
        }
    }
}

fn collect(stream: PipeStream) -> Vec<u8> {
    block_on(stream.fold(Vec::new(), |mut acc, chunk| {
        acc.extend_from_slice(&chunk);
        acc
    }))
}

fn slot() -> Arc<DiscardSlot> {
    Arc::new(DiscardSlot::default())
}

#[test]
fn yields_chunks_in_order_and_ends_with_the_stream() {
    let (reader, _) = ChunkReader::new(vec![
        Ok(b"ab".to_vec()),
        Ok(b"cd".to_vec()),
        Ok(b"ef".to_vec()),
    ]);
    assert_eq!(collect(PipeStream::new(reader, slot())), b"abcdef");
}

#[test]
fn keeps_data_written_before_iteration_starts() {
    let reader = futures_lite::io::Cursor::new(b"early".to_vec());
    assert_eq!(collect(PipeStream::new(reader, slot())), b"early");
}

#[test]
fn reads_only_while_polled_so_the_os_pipe_applies_back_pressure() {
    // TS paused the pipe at a high-water mark; here nothing is read until the consumer polls,
    // so the child blocks on the full OS pipe instead.
    let (reader, reads) = ChunkReader::new(vec![Ok(vec![0; 6]), Ok(vec![0; 6])]);
    let mut stream = PipeStream::new(reader, slot());
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert_eq!(block_on(stream.next()).map(|c| c.len()), Some(6));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[test]
fn discards_the_rest_after_an_early_break_so_the_writer_never_blocks() {
    let chunks: Vec<io::Result<Vec<u8>>> = (0..100).map(|_| Ok(vec![0; 1000])).collect();
    let (reader, reads) = ChunkReader::new(chunks);
    let slot = slot();
    let mut stream = PipeStream::new(reader, Arc::clone(&slot));
    assert!(block_on(stream.next()).is_some());
    drop(stream);
    let drained = Arc::clone(&reads);
    block_on(futures_lite::future::or(slot.drain_forever(), async move {
        // 100 chunks and the end of file.
        while drained.load(Ordering::SeqCst) < 101 {
            futures_lite::future::yield_now().await;
        }
    }));
    assert_eq!(reads.load(Ordering::SeqCst), 101);
}

#[test]
fn a_stream_dropped_at_its_end_leaves_nothing_to_drain() {
    let (reader, _) = ChunkReader::new(vec![Ok(b"x".to_vec())]);
    let slot = slot();
    let stream = PipeStream::new(reader, Arc::clone(&slot));
    assert_eq!(collect(stream), b"x");
    assert!(lock(&slot.pipe).is_none());
}

#[test]
fn ends_quietly_on_a_stream_error() {
    let (reader, _) = ChunkReader::new(vec![
        Ok(b"x".to_vec()),
        Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        Ok(b"never".to_vec()),
    ]);
    assert_eq!(collect(PipeStream::new(reader, slot())), b"x");
}
