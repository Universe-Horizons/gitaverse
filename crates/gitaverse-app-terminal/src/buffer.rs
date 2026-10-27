//! Bounded replay buffer for terminal output. Port of `terminal/buffer.ts`.

use std::collections::VecDeque;

use crate::support::utf16_len;

/// One appended chunk and its length in UTF-16 code units.
#[derive(Debug, Clone)]
struct Chunk {
    text: String,
    units: usize,
}

/// Front chunks are compacted (their consumed prefix removed) once that prefix is at least
/// this many bytes and at least half the chunk, so trimming stays amortised linear.
const COMPACT_MIN_BYTES: usize = 4096;

/// Keeps the most recent output, up to `cap` UTF-16 code units (TS `string.length`). Older
/// output is dropped from the front, never splitting a character: where TS skips one more unit
/// so a surrogate pair stays whole, Rust strings cannot hold half a pair, so the cut moves past
/// the whole character in the same way.
///
/// Trimming is amortised linear: a cut inside the oldest chunk moves a start offset instead of
/// copying the rest of the chunk (TS kept a lazily compacted head index for the same reason).
#[derive(Debug, Clone)]
pub struct OutputBuffer {
    cap: usize,
    chunks: VecDeque<Chunk>,
    /// Bytes of the front chunk already dropped.
    head_bytes: usize,
    /// UTF-16 units of the front chunk already dropped.
    head_units: usize,
    size: usize,
    total: u64,
    truncated: bool,
}

impl OutputBuffer {
    /// An empty buffer holding at most `cap` UTF-16 code units.
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            chunks: VecDeque::new(),
            head_bytes: 0,
            head_units: 0,
            size: 0,
            total: 0,
            truncated: false,
        }
    }

    /// UTF-16 code units held.
    pub fn size(&self) -> usize {
        self.size
    }

    /// UTF-16 code units appended over the buffer's lifetime.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Whether older output was ever dropped to respect the cap.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Appends `chunk` (empty chunks are ignored) and drops the oldest output over the cap.
    pub fn append(&mut self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        let units = utf16_len(chunk);
        self.total = self.total.saturating_add(units as u64);
        self.chunks.push_back(Chunk {
            text: chunk.to_owned(),
            units,
        });
        self.size += units;
        self.trim();
    }

    /// The held output, oldest first. Merges the held chunks into one (as TS does), so later
    /// snapshots are cheap.
    pub fn snapshot(&mut self) -> String {
        let mut joined = String::with_capacity(self.chunks.iter().map(|c| c.text.len()).sum());
        for (i, chunk) in self.chunks.iter().enumerate() {
            let start = if i == 0 { self.head_bytes } else { 0 };
            joined.push_str(chunk.text.get(start..).unwrap_or_default());
        }
        self.chunks.clear();
        self.head_bytes = 0;
        self.head_units = 0;
        if !joined.is_empty() {
            self.chunks.push_back(Chunk {
                text: joined.clone(),
                units: self.size,
            });
        }
        joined
    }

    fn trim(&mut self) {
        let Some(mut excess) = self.size.checked_sub(self.cap).filter(|e| *e > 0) else {
            return;
        };
        self.truncated = true;
        while excess > 0 {
            let Some(front) = self.chunks.front() else {
                break;
            };
            let live = front.units - self.head_units;
            if live <= excess {
                self.chunks.pop_front();
                self.head_bytes = 0;
                self.head_units = 0;
                self.size -= live;
                excess -= live;
                continue;
            }
            // Cut inside the front chunk at a character boundary: one unit more than asked
            // when the cut would fall inside a surrogate pair (TS `cut++`).
            let mut units = 0;
            let mut bytes = 0;
            for c in front
                .text
                .get(self.head_bytes..)
                .unwrap_or_default()
                .chars()
            {
                if units >= excess {
                    break;
                }
                units += c.len_utf16();
                bytes += c.len_utf8();
            }
            self.head_bytes += bytes;
            self.head_units += units;
            self.size -= units;
            excess = 0;
        }
        self.compact_front();
    }

    /// Drops the consumed prefix of the front chunk once it is large enough to matter.
    fn compact_front(&mut self) {
        let head_bytes = self.head_bytes;
        let head_units = self.head_units;
        if let Some(front) = self.chunks.front_mut()
            && head_bytes >= COMPACT_MIN_BYTES
            && head_bytes * 2 >= front.text.len()
        {
            front.text.drain(..head_bytes);
            front.units -= head_units;
            self.head_bytes = 0;
            self.head_units = 0;
        }
    }
}
