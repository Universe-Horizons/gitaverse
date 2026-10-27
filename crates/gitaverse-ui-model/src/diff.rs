//! Diff view models: the port of `apps/desktop/src/model/diff.ts`.
//!
//! Word-level highlights for paired deletion and addition runs, coloured segments, and the
//! rows of the side-by-side (split) view.

use std::collections::BTreeMap;

use crate::demo::{Range, segments, word_diff};
use crate::types::{DiffLine, LineKind, Segment};

/// Highlight background of changed words on an added line (a theme token, as TS wrote it).
pub const ADD_HL: &str = "var(--addHl)";
/// Highlight background of changed words on a deleted line.
pub const DEL_HL: &str = "var(--delHl)";

/// For each line index of a hunk, the changed byte range to highlight (TS `wordHighlights`).
/// Each run of deletions is paired line by line with the run of additions that follows it.
#[expect(clippy::many_single_char_names, reason = "the loop indexes of TS")]
pub fn word_highlights(lines: &[DiffLine]) -> BTreeMap<usize, Range> {
    let mut out = BTreeMap::new();
    let kind = |i: usize| lines.get(i).map(|l| l.kind);
    let mut i = 0;
    while i < lines.len() {
        if kind(i) != Some(LineKind::Del) {
            i += 1;
            continue;
        }
        let mut j = i;
        while kind(j) == Some(LineKind::Del) {
            j += 1;
        }
        let mut k = j;
        while kind(k) == Some(LineKind::Add) {
            k += 1;
        }
        for m in 0..(j - i).min(k - j) {
            if let (Some(del), Some(add)) = (lines.get(i + m), lines.get(j + m)) {
                let (a, b) = word_diff(&del.text, &add.text);
                out.insert(i + m, a);
                out.insert(j + m, b);
            }
        }
        i = k.max(i + 1);
    }
    out
}

/// The coloured segments of a diff line, with its highlighted range on the highlight colour
/// of its kind (TS `lineSegments`).
pub fn line_segments(line: &DiffLine, hl: Option<Range>) -> Vec<Segment> {
    let bg = if line.kind == LineKind::Add {
        ADD_HL
    } else {
        DEL_HL
    };
    segments(&line.text, hl.map(|h| h.0), hl.map(|h| h.1), bg)
}

/// The theme token a TS colour string names: `var(--kw)` → `kw`; `None` for a literal colour
/// such as `transparent` or `#E69F00`.
pub fn css_var_name(colour: &str) -> Option<&str> {
    colour.strip_prefix("var(--")?.strip_suffix(')')
}

/// A row of the side-by-side view: line indexes into the hunk, `None` for an empty cell (TS
/// `SplitRow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SplitRow {
    /// Old side.
    pub left: Option<usize>,
    /// New side.
    pub right: Option<usize>,
}

/// Side-by-side pairing (TS `splitRows`): context lines appear on both sides; a deletion run
/// sits next to the addition run that follows it.
pub fn split_rows(lines: &[DiffLine]) -> Vec<SplitRow> {
    let mut rows = Vec::new();
    let kind = |i: usize| lines.get(i).map(|l| l.kind);
    let mut i = 0;
    while i < lines.len() {
        if kind(i) == Some(LineKind::Context) {
            rows.push(SplitRow {
                left: Some(i),
                right: Some(i),
            });
            i += 1;
            continue;
        }
        let mut j = i;
        while kind(j) == Some(LineKind::Del) {
            j += 1;
        }
        let mut k = j;
        while kind(k) == Some(LineKind::Add) {
            k += 1;
        }
        for m in 0..(j - i).max(k - j) {
            rows.push(SplitRow {
                left: (i + m < j).then_some(i + m),
                right: (j + m < k).then_some(j + m),
            });
        }
        i = k.max(i + 1);
    }
    rows
}

#[cfg(test)]
mod tests;
