//! What the diff view shows, as pure functions of the state (rust-coding-standards.md §15.1):
//! the hunks of the selected file, the header and note texts, and the flat list of rows (hunk
//! headers, unified lines or side-by-side rows) that the view virtualises.
//!
//! The inline computations of `DiffView.tsx` live here so they are tested without a window.

use std::borrow::Cow;
use std::collections::BTreeSet;

use gitaverse_ui_model::demo::{diff_for, short_sha};
use gitaverse_ui_model::diff::{line_segments, split_rows, word_highlights};
use gitaverse_ui_model::{
    AppState, DiffLine, DiffMode, FileArea, FileSource, Hunk, LineKind, Segment, SelectedFile,
    Selection,
};
use gitaverse_ui_theme::widgets::key_label;

/// The diff the view shows for `f` (TS `hunks`): the core's diff for a real repository (while
/// it reloads, the previous diff of the same file and side; empty while another file's diff
/// loads or on error), the demo's sample diff otherwise.
pub fn hunks_of<'a>(s: &'a AppState, f: &SelectedFile) -> Cow<'a, [Hunk]> {
    if s.repo.is_some() {
        s.diff
            .as_ref()
            .and_then(|d| d.data.as_ref())
            .map_or(Cow::Borrowed(&[][..]), |data| {
                Cow::Borrowed(&data.hunks[..])
            })
    } else {
        Cow::Owned(diff_for(&f.p, f.s))
    }
}

/// The note shown instead of (or above) the hunks of a real repository (TS `diffNote`):
/// `Loading…` (unless the previous diff of the same file stays shown while it reloads), the
/// load error, the core's note (binary, untracked, too large) or `No changes to show`; `None`
/// for the demo and for a diff with hunks.
pub fn diff_note(s: &AppState, hunk_count: usize) -> Option<String> {
    s.repo.as_ref()?;
    let Some(d) = s.diff.as_ref() else {
        return (hunk_count == 0).then(|| "No changes to show".to_owned());
    };
    // A reload of the diff on screen keeps showing it (and its note) until the new one arrives.
    if d.loading && d.data.is_none() {
        return Some("Loading…".to_owned());
    }
    if let Some(error) = &d.error {
        return Some(error.clone());
    }
    if let Some(note) = d.data.as_ref().and_then(|data| data.note.clone()) {
        return Some(note);
    }
    (hunk_count == 0).then(|| "No changes to show".to_owned())
}

/// Whether the note offers "Show full diff": a loaded diff of a real repository that the core
/// cut at the size cap, not yet reloaded whole.
pub fn offers_full_diff(s: &AppState) -> bool {
    s.repo.is_some()
        && s.diff.as_ref().is_some_and(|d| {
            !d.loading && !d.full && d.data.as_ref().is_some_and(|data| data.truncated)
        })
}

/// The label of the button that reloads a cut diff whole.
pub const SHOW_FULL_DIFF: &str = "Show full diff";

/// The muted text after the path in the pane header: which comparison the diff shows.
pub fn compare_label(s: &AppState, f: &SelectedFile) -> String {
    match f.src {
        FileSource::Wip if s.repo.is_some() => {
            if f.area == Some(FileArea::Staged) {
                "staged · index vs HEAD".to_owned()
            } else {
                "unstaged · working copy vs index".to_owned()
            }
        }
        FileSource::Wip => "working copy vs HEAD".to_owned(),
        FileSource::Commit => match &s.sel {
            Selection::Commit(id) => format!("in {}", short_sha(id)),
            Selection::Wip => String::new(),
        },
    }
}

/// The floating bar's count (TS `{lineSel} lines selected`).
pub fn lines_selected_label(n: usize) -> String {
    format!("{n} lines selected")
}

/// The accessible name of the code region (TS `aria-label`).
pub fn region_label(path: &str) -> String {
    format!("Changes in {path}")
}

/// The toast of the History chip (TS text, a placeholder of the prototype).
pub fn history_toast(path: &str) -> String {
    format!("File history for {path} — 14 commits, follows renames")
}

/// The toast of the external diff tool chip.
pub const MELD_TOAST: &str = "Opened in Meld";

/// The hint under the empty state, its keys as this platform writes them.
pub fn empty_hint() -> String {
    let branch = key_label("Ctrl+G");
    format!("J / K commits · H / L lanes · {branch} go to branch")
}

/// The empty state's message.
pub const EMPTY_TEXT: &str = "Select a file to see its changes";

/// The key of a diff line in `AppState::sel_lines` (TS `${hi}:${i}`).
pub fn line_key(hi: usize, i: usize) -> String {
    format!("{hi}:{i}")
}

/// One side of a side-by-side row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitCell {
    /// The line's kind.
    pub kind: LineKind,
    /// The number shown in the gutter: the old number on the left, the new one on the right.
    pub number: Option<u32>,
    /// The coloured runs of the text.
    pub segs: Vec<Segment>,
    /// The accessible description of the line.
    pub label: String,
}

/// A row of the diff list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffRow {
    /// A hunk header (`.hunk-head`) with its buttons.
    HunkHead {
        /// Hunk index.
        hi: usize,
        /// The `@@ … @@` header.
        header: String,
        /// Whether the hunk shows as staged (the button reads `Unstage hunk`).
        staged: bool,
    },
    /// A line of the unified view (`.dl`).
    Line {
        /// Hunk index.
        hi: usize,
        /// Line index in the hunk.
        i: usize,
        /// The line.
        line: DiffLine,
        /// The coloured runs of its text, word highlights included.
        segs: Vec<Segment>,
        /// Whether clicking selects it (a change of a working-copy file).
        selectable: bool,
        /// Whether it is selected.
        selected: bool,
    },
    /// A row of the side-by-side view (`.split-row`).
    Split {
        /// Hunk index.
        hi: usize,
        /// Row index in the hunk.
        row: usize,
        /// The old side, `None` for an empty cell.
        left: Option<SplitCell>,
        /// The new side, `None` for an empty cell.
        right: Option<SplitCell>,
        /// A context row (both sides on the code background).
        ctx: bool,
    },
}

impl DiffRow {
    /// True for a line or side-by-side row (not a hunk header).
    pub fn is_line(&self) -> bool {
        !matches!(self, Self::HunkHead { .. })
    }

    /// A stable element id for the row, from its hunk and position.
    pub fn id(&self) -> String {
        match self {
            Self::HunkHead { hi, .. } => format!("hunk-{hi}"),
            Self::Line { hi, i, .. } => format!("diff-line-{hi}:{i}"),
            Self::Split { hi, row, .. } => format!("split-row-{hi}:{row}"),
        }
    }

    /// The accessible name: the hunk header, or the line's kind, numbers and text.
    pub fn label(&self) -> String {
        match self {
            Self::HunkHead { header, .. } => format!("Hunk {header}"),
            Self::Line { line, .. } => line_label(line),
            Self::Split { left, right, .. } => {
                let side = |c: &Option<SplitCell>| {
                    c.as_ref()
                        .map_or_else(|| "empty".to_owned(), |c| c.label.clone())
                };
                format!("Old: {}; new: {}", side(left), side(right))
            }
        }
    }
}

/// The accessible name of a diff line: its kind, line numbers and text (ADR-0004 decision 9).
pub fn line_label(line: &DiffLine) -> String {
    let n = |v: Option<u32>| v.map_or_else(String::new, |v| v.to_string());
    match line.kind {
        LineKind::Add => format!("Added line {}: {}", n(line.new), line.text),
        LineKind::Del => format!("Deleted line {}: {}", n(line.old), line.text),
        LineKind::Context if line.old == line.new => {
            format!("Unchanged line {}: {}", n(line.old), line.text)
        }
        LineKind::Context => format!(
            "Unchanged line {} (now {}): {}",
            n(line.old),
            n(line.new),
            line.text
        ),
    }
}

/// What the rows depend on besides the hunks.
#[derive(Debug, Clone, Copy)]
pub struct RowOptions<'a> {
    /// Unified or split.
    pub mode: DiffMode,
    /// A working-copy file: hunk buttons and line selection.
    pub is_wip: bool,
    /// The selected line keys.
    pub sel_lines: &'a BTreeSet<String>,
}

/// The rows of the diff list: per hunk its header, then its unified lines or side-by-side rows
/// (the body of TS `DiffView`). `staged(hi)` says whether hunk `hi` shows as staged.
pub fn diff_rows(
    hunks: &[Hunk],
    o: RowOptions<'_>,
    staged: impl Fn(usize) -> bool,
) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for (hi, hk) in hunks.iter().enumerate() {
        rows.push(DiffRow::HunkHead {
            hi,
            header: hk.h.clone(),
            staged: staged(hi),
        });
        let hl = word_highlights(&hk.lines);
        let segs = |i: usize| -> Vec<Segment> {
            hk.lines
                .get(i)
                .map(|l| line_segments(l, hl.get(&i).copied()))
                .unwrap_or_default()
        };
        match o.mode {
            DiffMode::Unified => {
                for (i, line) in hk.lines.iter().enumerate() {
                    let selectable = o.is_wip && line.kind != LineKind::Context;
                    rows.push(DiffRow::Line {
                        hi,
                        i,
                        line: line.clone(),
                        segs: segs(i),
                        selectable,
                        selected: o.sel_lines.contains(&line_key(hi, i)),
                    });
                }
            }
            DiffMode::Split => {
                for (row, rw) in split_rows(&hk.lines).into_iter().enumerate() {
                    let cell = |ix: Option<usize>, old_side: bool| {
                        let ix = ix?;
                        let line = hk.lines.get(ix)?;
                        Some(SplitCell {
                            kind: line.kind,
                            number: if old_side { line.old } else { line.new },
                            segs: segs(ix),
                            label: line_label(line),
                        })
                    };
                    let left = cell(rw.left, true);
                    let ctx = left.as_ref().is_some_and(|c| c.kind == LineKind::Context);
                    rows.push(DiffRow::Split {
                        hi,
                        row,
                        left,
                        right: cell(rw.right, false),
                        ctx,
                    });
                }
            }
        }
    }
    rows
}

/// Whether hunk `hi` of the selected file shows as staged (TS `isStaged`): the staged side of
/// a real repository, or the demo's per-hunk flags.
pub fn hunk_is_staged(s: &AppState, f: &SelectedFile, hi: usize) -> bool {
    if s.repo.is_some() {
        f.area == Some(FileArea::Staged)
    } else {
        s.hunk_staged
            .get(&f.p)
            .and_then(|m| m.get(&hi))
            .copied()
            .unwrap_or(false)
    }
}

/// The hunk buttons a working-copy hunk offers: `(discard, stage label)`. The staged side of a
/// real repository cannot discard; commit files offer none (`None`).
pub fn hunk_buttons(s: &AppState, f: &SelectedFile, staged: bool) -> Option<(bool, &'static str)> {
    if f.src != FileSource::Wip {
        return None;
    }
    let discard = !(s.repo.is_some() && f.area == Some(FileArea::Staged));
    Some((discard, if staged { "Unstage hunk" } else { "Stage hunk" }))
}

/// The number of characters of the longest unified line (for the horizontal scroll width).
pub fn longest_line(rows: &[DiffRow]) -> usize {
    rows.iter()
        .filter_map(|r| match r {
            DiffRow::Line { line, .. } => Some(line.text.chars().count()),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// The index of the row the virtual list measures for its width: the first line row (a hunk
/// header is only as wide as the viewport).
pub fn measure_row(rows: &[DiffRow]) -> usize {
    rows.iter().position(DiffRow::is_line).unwrap_or(0)
}

/// The next row the keyboard cursor moves to from `from` by `delta` rows, clamped to the list;
/// `None` for an empty list. Without a cursor, moving down starts at the first row and moving
/// up at the last.
pub fn step_cursor(from: Option<usize>, delta: isize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    let Some(from) = from else {
        return Some(if delta >= 0 { 0 } else { last });
    };
    let from = from.min(last);
    Some(if delta >= 0 {
        from.saturating_add(delta.unsigned_abs()).min(last)
    } else {
        from.saturating_sub(delta.unsigned_abs())
    })
}

#[cfg(test)]
mod tests;
