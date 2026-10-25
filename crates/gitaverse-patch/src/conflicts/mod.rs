//! Conflict model (TS module M-30, features F-091 to F-093): parser for git conflict markers in
//! the merge, diff3 and zdiff3 styles, a chunk model (ours/base/theirs/result), quick-resolve
//! operations, result assembly with validation, and side labels from marker and branch names.
//! Port of `packages/domain/src/conflicts`. Pure and synchronous: no I/O, no panics.
//!
//! Contract notes (kept from the TypeScript module):
//!
//! 1. `parse_conflicts(text, style, opts)`: `opts.marker_size` sets the marker size (git's
//!    `conflict-marker-size` attribute; default 7). `style` is a dialect, not a guess: `Merge`
//!    reads `|||||||` lines as content, `Diff3`/`Zdiff3` require a base section in every region,
//!    and `None` accepts both per region. `Zdiff3` cannot be told from `Diff3` by the text, so a
//!    parsed file reports `Zdiff3` only when the caller says so.
//! 2. `Resolve` operations take the file first and return `Result<ConflictFile>` (an index can be
//!    out of range).
//! 3. `render_conflicts(f)` renders resolved chunks as their result and unresolved ones with
//!    their original markers; for an untouched parse it is the identity. `assemble_result(f)`
//!    additionally requires every chunk resolved and no open/close marker in any resolution
//!    (`ErrorCode::Conflict`).
//! 4. `has_markers(text, size)` reports open or close marker lines of exactly the marker size,
//!    recognised as the parser does; lone `=======`/`|||||||` lines are ordinary content.
//! 5. Side texts keep their line endings (CRLF stays CRLF); git always ends a side with a line
//!    ending inside a region, so `take_ours` on every chunk equals the ours file whenever that
//!    file ends with a newline.
//! 6. Error details carry line numbers, chunk indices and counts only, never file content.

mod labels;
mod markers;
mod parse;
mod render;
mod resolve;
mod types;

#[cfg(test)]
pub(crate) mod fixtures;
#[cfg(test)]
mod props;

pub use labels::{
    SideLabel, SideLabelHints, SideLabelKind, SideLabels, parse_side_label, side_labels,
};
pub use markers::{DEFAULT_MARKER_SIZE, MAX_MARKER_SIZE, has_markers};
pub use parse::parse_conflicts;
pub use render::{assemble_result, render_conflicts};
pub use resolve::Resolve;
pub use types::{
    BothOrder, CONFLICT_STYLES, ChunkResolution, ChunkSelector, ConflictChunk, ConflictFile,
    ConflictLabels, ConflictMarkers, ConflictSegment, ConflictSide, ConflictStyle, ContextSegment,
    LinePick, ParseConflictsOptions,
};
