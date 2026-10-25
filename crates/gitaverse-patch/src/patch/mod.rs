//! Patch algebra (TS module M-08): hunk and line selections of a `FileDiff` turned into unified
//! patches for `git apply`, patch reversal, hunk splitting and header recomputation. Port of
//! `packages/domain/src/patch`.
//!
//! Contract notes (kept from the TypeScript module):
//!
//! 1. Direction: [`PatchAlgebra::build`] returns patches in the diff's own direction. `Stage`
//!    patches are for `git apply --cached`; `Unstage` for `git apply --cached --reverse`;
//!    `Discard` and `Revert` for `git apply --reverse` (worktree; `Revert` may add
//!    `--index`/`--cached`/`--3way`). The real side (old for `Stage`, new otherwise) is never
//!    altered; unselected lines are context or dropped accordingly. `reverse(build(...))` gives
//!    the same change for plain `git apply`.
//! 2. `DiffLine.text` holds the line without its LF but WITH the CR of a CRLF line; patches are
//!    written byte for byte and split on LF only.
//! 3. File-level changes (mode change, creation, deletion, rename, copy) belong to a whole-file
//!    selection. A partial selection patches the content of the file on the real side, except
//!    when that file does not exist there (creation/rename/copy staged, deletion reverted): then
//!    the creation/deletion/rename/copy header is kept, without a mode change. Reverting or
//!    unstaging a whole copy is `Unsupported`; so is `reverse()` of a copy or binary patch.
//! 4. Hunks that touch on the real side (e.g. both halves of `split_hunk`) are merged by
//!    `build`, so a selection inside a split hunk keeps the neighbouring context `git apply`
//!    needs. `split_hunk(h, at)` clamps `at` to `h.lines.len()`.
//! 5. Patches keep all context of the source hunks; zero-context diffs (`-U0`) need
//!    `git apply --unidiff-zero`, which is the caller's choice.

mod build;
mod hunk_ops;
mod parse_patch;
mod quote;
mod render;
mod reverse;
mod types;

#[cfg(test)]
mod build_tests;
#[cfg(test)]
pub(crate) mod fixtures;
#[cfg(test)]
mod props;

use gitaverse_domain::{FileDiff, Hunk};
use gitaverse_kernel::Result;

pub use parse_patch::{RawFileSection, RawHunk, RawPatch, parse_patch, render_raw_patch};
pub use types::{HunkSelection, PATCH_MODES, PatchMode, SelectedHunk};

/// Pure hunk/line selection algebra: turns selections of a `FileDiff` into unified patches that
/// `git apply` accepts (stage, unstage, discard, revert), reverses patches, splits hunks and
/// recomputes their headers. Every function is total and synchronous; nothing performs I/O.
///
/// Port of the TypeScript `PatchAlgebra` object; the operations are associated functions.
#[derive(Debug, Clone, Copy)]
pub struct PatchAlgebra;

impl PatchAlgebra {
    /// The patch applying the selected hunks/lines of `file` for `mode` (see [`PatchMode`] for
    /// the `git apply` flags each mode is meant for).
    ///
    /// The patch keeps every context line of the source hunks, recomputes all hunk headers,
    /// writes line text byte for byte (CRLF survives) and keeps `\ No newline at end of file`
    /// valid. A file without hunks (pure mode change, rename or empty new file) is selected with
    /// no hunks.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when the selection names another file, a missing or duplicate hunk or
    /// a line outside its hunk, selects no change, or the hunks overlap; `Unsupported` for
    /// binary, truncated, type-changed or unmerged files, line-level selections in submodule
    /// diffs, and reverting a whole copy.
    pub fn build(file: &FileDiff, sel: &HunkSelection, mode: PatchMode) -> Result<String> {
        build::build(file, sel, mode)
    }

    /// The patch that undoes `patch`.
    ///
    /// # Errors
    ///
    /// `ParseError` for malformed hunks; `Unsupported` for binary patches and copies.
    pub fn reverse(patch: &str) -> Result<String> {
        reverse::reverse(patch)
    }

    /// A file diff as git patch text (a binary file renders as `Binary files ... differ`).
    pub fn render_file_diff(f: &FileDiff) -> String {
        render::render_file_diff(f)
    }

    /// Two consecutive hunks: `h.lines` before and from `at` (clamped to the hunk length).
    pub fn split_hunk(h: &Hunk, at: usize) -> (Hunk, Hunk) {
        hunk_ops::split_hunk(h, at)
    }

    /// The hunk keeping only the selected change lines of `h` for `mode`. Both header positions
    /// are kept, as if `h` were the only hunk of its file.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`patch.lineOutOfRange`) when a position is not a line of `h`.
    pub fn select_lines(h: &Hunk, lines: &[usize], mode: PatchMode) -> Result<Hunk> {
        hunk_ops::select_lines(h, lines, mode)
    }

    /// `h` with counts and line numbers recomputed from its body.
    pub fn recount(h: &Hunk) -> Hunk {
        hunk_ops::recount(h)
    }
}
