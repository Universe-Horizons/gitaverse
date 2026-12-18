//! Small text helpers shared by the detectors: line numbers from byte offsets, blanking, and
//! evidence.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Evidence, LineSpan, guard_matched};

/// The line starts of a text, for turning byte offsets into 1-based line numbers.
#[derive(Debug, Clone)]
pub(crate) struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    /// The line starts of `text`.
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|&(_, b)| b == b'\n')
                .map(|(i, _)| i + 1),
        );
        Self { starts }
    }

    /// The 1-based line of the byte at `offset`.
    pub(crate) fn line_of(&self, offset: usize) -> u32 {
        let line = self.starts.partition_point(|&s| s <= offset).max(1);
        u32::try_from(line).unwrap_or(u32::MAX)
    }

    /// The lines from the byte at `from` to the byte before `to` (one line when `to <= from`).
    pub(crate) fn span(&self, from: usize, to: usize) -> LineSpan {
        let start = self.line_of(from);
        let end = self.line_of(to.saturating_sub(1).max(from));
        LineSpan {
            start,
            lines: end.saturating_sub(start).saturating_add(1),
        }
    }

    /// The single line of the byte at `offset`.
    pub(crate) fn at(&self, offset: usize) -> LineSpan {
        LineSpan {
            start: self.line_of(offset),
            lines: 1,
        }
    }
}

/// Replaces every byte of `bytes[from..to]` but line breaks with a space.
pub(crate) fn blank(bytes: &mut [u8], from: usize, to: usize) {
    let to = to.min(bytes.len());
    for b in bytes.iter_mut().take(to).skip(from) {
        if *b != b'\n' && *b != b'\r' {
            *b = b' ';
        }
    }
}

/// Bytes back into text. Blanking replaces whole characters, so this never loses anything; the
/// lossy path only guards against a defect.
pub(crate) fn into_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// An [`Evidence`] whose `matched` goes through [`guard_matched`].
pub(crate) fn evidence(
    path: &str,
    lines: Option<LineSpan>,
    matched: &str,
    detector: &str,
    confidence: Confidence,
) -> Evidence {
    Evidence {
        path: Arc::from(path),
        lines,
        matched: guard_matched(matched),
        detector: Arc::from(detector),
        confidence,
    }
}

/// The directory of a repository-relative path (`""` at the root).
pub(crate) fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// The file name of a repository-relative path.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, f)| f)
}

/// The extension of a path's file name (`sql` for `db/schema.sql`), as written.
pub(crate) fn extension(path: &str) -> Option<&str> {
    file_name(path).rsplit_once('.').map(|(_, e)| e)
}

/// Whether `b` may continue an identifier (ASCII letters, digits, `_`, `$`, and any byte of a
/// non-ASCII character).
pub(crate) fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// A configuration variable's name: `[A-Za-z_][A-Za-z0-9_]*`.
pub(crate) fn is_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
