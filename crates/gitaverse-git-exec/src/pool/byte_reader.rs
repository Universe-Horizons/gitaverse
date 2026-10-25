//! Chunk-safe reading of lines and exact byte counts from a byte stream. Port of
//! `pool/byte-reader.ts`.

use std::collections::VecDeque;

use futures_lite::{Stream, StreamExt};

/// Default bound of [`ByteReader::read_line`].
pub(crate) const DEFAULT_MAX_LINE: usize = 64 * 1024;

/// Buffers chunks from `source` and serves [`read_line`](Self::read_line) and
/// [`read_exact`](Self::read_exact). `None` means the source ended before the request could be
/// satisfied.
#[derive(Debug)]
pub(crate) struct ByteReader<S> {
    source: S,
    chunks: VecDeque<Vec<u8>>,
    /// Bytes of the front chunk already taken.
    offset: usize,
    buffered: usize,
    ended: bool,
}

impl<S: Stream<Item = Vec<u8>> + Unpin> ByteReader<S> {
    pub(crate) fn new(source: S) -> Self {
        Self {
            source,
            chunks: VecDeque::new(),
            offset: 0,
            buffered: 0,
            ended: false,
        }
    }

    /// Bytes currently buffered.
    #[cfg(test)]
    pub(crate) fn buffered(&self) -> usize {
        self.buffered
    }

    async fn fill(&mut self) -> bool {
        if self.ended {
            return false;
        }
        match self.source.next().await {
            None => {
                self.ended = true;
                false
            }
            Some(chunk) => {
                if !chunk.is_empty() {
                    self.buffered += chunk.len();
                    self.chunks.push_back(chunk);
                }
                true
            }
        }
    }

    fn take(&mut self, n: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let Some(front) = self.chunks.front() else {
                break;
            };
            let available = &front[self.offset..];
            let want = n - out.len();
            if available.len() <= want {
                out.extend_from_slice(available);
                self.chunks.pop_front();
                self.offset = 0;
            } else {
                out.extend_from_slice(&available[..want]);
                self.offset += want;
            }
        }
        self.buffered -= out.len();
        out
    }

    fn index_of_lf(&self) -> Option<usize> {
        let mut seen = 0;
        for (i, c) in self.chunks.iter().enumerate() {
            let slice = if i == 0 { &c[self.offset..] } else { &c[..] };
            if let Some(at) = slice.iter().position(|&b| b == b'\n') {
                return Some(seen + at);
            }
            seen += slice.len();
        }
        None
    }

    /// The next line without its LF; `None` at the end of input (a partial line is dropped) or
    /// when more than `max_bytes` are buffered without a LF.
    pub(crate) async fn read_line(&mut self, max_bytes: usize) -> Option<Vec<u8>> {
        loop {
            if let Some(at) = self.index_of_lf() {
                let mut line = self.take(at + 1);
                line.pop();
                return Some(line);
            }
            if self.buffered > max_bytes || !self.fill().await {
                return None;
            }
        }
    }

    /// Exactly `n` bytes, or `None` when the input ends first.
    pub(crate) async fn read_exact(&mut self, n: usize) -> Option<Vec<u8>> {
        while self.buffered < n {
            if !self.fill().await {
                return None;
            }
        }
        Some(self.take(n))
    }

    /// Stops reading: the buffer is discarded and later reads return `None`.
    #[cfg(test)]
    pub(crate) fn close(&mut self) {
        self.chunks.clear();
        self.offset = 0;
        self.buffered = 0;
        self.ended = true;
    }
}
