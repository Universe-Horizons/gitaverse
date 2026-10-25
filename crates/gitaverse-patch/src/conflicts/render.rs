//! Rendering and assembling the merge result. Port of `conflicts/render.ts`.

use gitaverse_kernel::{ErrorCode, Result};

use super::markers::has_markers;
use super::types::{ConflictChunk, ConflictFile, ConflictSegment};
use crate::errors::{make_error, num};

/// Appends the original marked-up text of a chunk (markers and sides, verbatim).
fn push_chunk_markers(out: &mut String, c: &ConflictChunk) {
    out.push_str(&c.markers.open);
    out.push_str(&c.ours);
    // `markers.base` and `base` are present together (diff3 regions) or both absent.
    if let Some(marker) = &c.markers.base {
        out.push_str(marker);
    }
    if let Some(base) = &c.base {
        out.push_str(base);
    }
    out.push_str(&c.markers.separator);
    out.push_str(&c.theirs);
    out.push_str(&c.markers.close);
}

/// Renders the file: context verbatim, resolved chunks as their `result`, unresolved chunks with
/// their original markers. This is the live "output" view of a partly resolved file; for a file
/// fresh from `parse_conflicts` it returns the parsed text unchanged (render after parse is the
/// identity).
pub fn render_conflicts(f: &ConflictFile) -> String {
    let mut out = String::new();
    for s in f.segments() {
        match s {
            ConflictSegment::Context(c) => out.push_str(&c.text),
            ConflictSegment::Conflict(c) => match &c.result {
                Some(result) => out.push_str(result),
                None => push_chunk_markers(&mut out, c),
            },
        }
    }
    out
}

/// Builds the merge result of a fully resolved file and validates it.
///
/// Context is copied verbatim (it cannot hold an open marker: the parser would have started a
/// region); every resolved chunk contributes its `result`, which must not contain an open or
/// close marker of the file's marker size (see [`has_markers`]). Sides of a parsed region never
/// hold one, so only free text (`Resolve::custom`) can fail this check, e.g. markers left in the
/// editable output pane. Nested virtual-base markers (size + 2) in a base side are content.
///
/// # Errors
///
/// `Conflict` when a chunk is unresolved (details: `unresolved` count and the 1-based `line` of
/// the first one) or when a resolution still contains markers (details: `chunk` index and
/// `line`).
pub fn assemble_result(f: &ConflictFile) -> Result<String> {
    let mut unresolved = 0;
    let mut first: Option<&ConflictChunk> = None;
    let mut marked: Option<&ConflictChunk> = None;
    for c in f.chunks() {
        match &c.result {
            None => {
                unresolved += 1;
                first = first.or(Some(c));
            }
            Some(result) => {
                if marked.is_none() && has_markers(result, f.marker_size()) {
                    marked = Some(c);
                }
            }
        }
    }
    if let Some(first) = first {
        return Err(make_error(
            ErrorCode::Conflict,
            "conflicts.assemble.unresolved",
            "{unresolved} conflict(s) are not resolved; the first starts on line {line}.",
            vec![
                num("unresolved", unresolved),
                num("line", first.start_line + 1),
            ],
        ));
    }
    if let Some(marked) = marked {
        return Err(make_error(
            ErrorCode::Conflict,
            "conflicts.assemble.markersLeft",
            "The resolution of the conflict on line {line} still contains conflict markers.",
            vec![
                num("chunk", marked.index),
                num("line", marked.start_line + 1),
            ],
        ));
    }
    Ok(render_conflicts(f))
}
