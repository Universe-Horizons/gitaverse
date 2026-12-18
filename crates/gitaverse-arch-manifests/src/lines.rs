//! Byte offsets to line numbers, and line spans for evidence.

use gitaverse_arch_model::LineSpan;

/// The start of every line of a text, to turn a byte offset into a 1-based line.
pub(crate) struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    /// Indexes `text`: a line starts at offset 0 and after every `\n`.
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, b)| *b == b'\n')
                .map(|(i, _)| i + 1),
        );
        Self { starts }
    }

    /// The 1-based line of the byte at `offset` (an offset past the end is on the last line).
    pub(crate) fn line_of(&self, offset: usize) -> u32 {
        let line = self.starts.partition_point(|start| *start <= offset);
        u32::try_from(line).unwrap_or(u32::MAX).max(1)
    }
}

/// The lines `first..=last` (1-based) as a span; `None` when `first` is 0 (no place in the file).
pub(crate) fn span(first: u32, last: u32) -> Option<LineSpan> {
    (first > 0).then(|| LineSpan {
        start: first,
        lines: last.max(first) - first + 1,
    })
}

/// The number of the last line of `text` that holds something (at least 1): an error reported
/// past the end of a text is moved to it.
pub(crate) fn last_line(text: &str) -> u32 {
    u32::try_from(text.lines().count())
        .unwrap_or(u32::MAX)
        .max(1)
}

#[cfg(test)]
#[path = "lines_tests.rs"]
mod tests;
