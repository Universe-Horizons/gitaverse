//! Small buffering helpers for process output. Port of `exec/text-queue.ts`.
//!
//! Sizes are counted in UTF-8 bytes (TypeScript counts UTF-16 code units); cuts move forward to
//! the next character boundary, the Rust form of "do not start on a low surrogate".

use std::collections::VecDeque;

/// A single-consumer queue of text chunks with a bounded backlog: when the consumer lags by
/// more than `max_bytes`, the oldest chunks are dropped (stderr is diagnostic; the producer
/// must never block on it). The newest chunk is always kept.
#[derive(Debug, Clone)]
pub(crate) struct TextQueue {
    items: VecDeque<String>,
    bytes: usize,
    max_bytes: usize,
    ended: bool,
    dropped: usize,
}

impl TextQueue {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            items: VecDeque::new(),
            bytes: 0,
            max_bytes,
            ended: false,
            dropped: 0,
        }
    }

    /// Chunks dropped because the consumer lagged.
    #[cfg(test)]
    pub(crate) fn dropped(&self) -> usize {
        self.dropped
    }

    /// Queues `text`; ignored when empty or after [`end`](Self::end).
    pub(crate) fn push(&mut self, text: String) {
        if self.ended || text.is_empty() {
            return;
        }
        self.bytes += text.len();
        self.items.push_back(text);
        while self.bytes > self.max_bytes && self.items.len() > 1 {
            if let Some(old) = self.items.pop_front() {
                self.bytes -= old.len();
                self.dropped += 1;
            }
        }
    }

    /// No more chunks will be queued; the backlog can still be taken.
    pub(crate) fn end(&mut self) {
        self.ended = true;
    }

    /// The consumer stopped: the backlog is discarded and later pushes are ignored.
    pub(crate) fn discard(&mut self) {
        self.items.clear();
        self.bytes = 0;
        self.ended = true;
    }

    /// The oldest queued chunk.
    pub(crate) fn pop(&mut self) -> Option<String> {
        let item = self.items.pop_front()?;
        self.bytes -= item.len();
        Some(item)
    }

    /// Ended and drained.
    pub(crate) fn is_finished(&self) -> bool {
        self.ended && self.items.is_empty()
    }
}

/// Keeps the last `max` bytes of appended text (starting on a character boundary).
#[derive(Debug, Clone, Default)]
pub(crate) struct TextTail {
    text: String,
    max: usize,
    truncated: bool,
}

impl TextTail {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            text: String::new(),
            max,
            truncated: false,
        }
    }

    pub(crate) fn append(&mut self, s: &str) {
        self.text.push_str(s);
        if self.text.len() > self.max * 2 {
            self.trim();
        }
    }

    fn trim(&mut self) {
        if self.text.len() <= self.max {
            return;
        }
        let mut start = self.text.len() - self.max;
        while !self.text.is_char_boundary(start) {
            start += 1;
        }
        self.text.drain(..start);
        self.truncated = true;
    }

    /// Whether text was cut off.
    #[cfg(test)]
    pub(crate) fn truncated(&mut self) -> bool {
        self.trim();
        self.truncated
    }

    /// The kept text.
    pub(crate) fn text(&mut self) -> &str {
        self.trim();
        &self.text
    }
}

/// Concatenates byte chunks, truncated to `total` bytes when given.
pub(crate) fn concat_bytes(chunks: &[Vec<u8>], total: Option<usize>) -> Vec<u8> {
    let size = total.unwrap_or_else(|| chunks.iter().map(Vec::len).sum());
    let mut out = Vec::with_capacity(size);
    for c in chunks {
        let n = c.len().min(size - out.len());
        out.extend_from_slice(&c[..n]);
        if out.len() >= size {
            break;
        }
    }
    out
}

/// Incremental, lossy UTF-8 decoding (the `TextDecoder` stream mode): invalid sequences become
/// U+FFFD, and an incomplete sequence at the end of a chunk waits for the next one.
#[derive(Debug, Clone, Default)]
pub(crate) struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    /// Decodes `chunk` (with any bytes held back from the previous one).
    pub(crate) fn decode(&mut self, chunk: &[u8]) -> String {
        self.pending.extend_from_slice(chunk);
        let bytes = std::mem::take(&mut self.pending);
        let mut out = String::new();
        let mut rest: &[u8] = &bytes;
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    out.push_str(&String::from_utf8_lossy(valid));
                    let Some(n) = e.error_len() else {
                        self.pending = after.to_vec();
                        break;
                    };
                    out.push('\u{FFFD}');
                    rest = after.get(n..).unwrap_or(&[]);
                }
            }
        }
        out
    }

    /// Flushes the end of the stream: an incomplete sequence becomes U+FFFD.
    pub(crate) fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            String::new()
        } else {
            self.pending.clear();
            "\u{FFFD}".to_owned()
        }
    }
}
