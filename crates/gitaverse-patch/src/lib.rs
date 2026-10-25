//! Gitaverse patch algebra and conflict model (layer L1).
//!
//! Port of `packages/domain/src/patch` and `packages/domain/src/conflicts` (`@gitaverse/domain`),
//! see `docs/management/rust-port-plan.md`. Rules: `docs/documentation/rust-coding-standards.md`.
//! Deviations from TypeScript are listed in this crate's `PARITY.md`. Everything here is pure and
//! synchronous: no I/O, no panics for expected failures.
//!
//! # Patch (TS module M-08)
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `PatchAlgebra.build(file, sel, mode)` | [`PatchAlgebra::build`] |
//! | `PatchAlgebra.reverse(patch)` | [`PatchAlgebra::reverse`] |
//! | `PatchAlgebra.renderFileDiff(f)` | [`PatchAlgebra::render_file_diff`] |
//! | `PatchAlgebra.splitHunk(h, at)` | [`PatchAlgebra::split_hunk`] |
//! | `PatchAlgebra.selectLines(h, lines, mode)` | [`PatchAlgebra::select_lines`] |
//! | `PatchAlgebra.recount(h)` | [`PatchAlgebra::recount`] |
//! | `PatchMode`, `patchModes`, `HunkSelection` | [`PatchMode`], [`PATCH_MODES`], [`HunkSelection`] with [`SelectedHunk`] entries |
//! | `parsePatch`, `renderRawPatch` (internal in TS) | [`parse_patch`], [`render_raw_patch`] (public here: the real-git tests use them) |
//!
//! # Conflicts (TS module M-30)
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `parseConflicts(text, style?, opts?)` | [`parse_conflicts`] with [`ParseConflictsOptions`] |
//! | `renderConflicts(f)`, `assembleResult(f)` | [`render_conflicts`], [`assemble_result`] |
//! | `hasMarkers(text, size?)` | [`has_markers`] (pass [`DEFAULT_MARKER_SIZE`]) |
//! | `Resolve.takeOurs` and the other operations | [`Resolve::take_ours`] and the other associated functions, with a [`ChunkSelector`] |
//! | `parseSideLabel(raw, paths?)`, `sideLabels(f, hints?)` | [`parse_side_label`], [`side_labels`] |

mod conflicts;
mod errors;
mod patch;

pub use conflicts::{
    BothOrder, CONFLICT_STYLES, ChunkResolution, ChunkSelector, ConflictChunk, ConflictFile,
    ConflictLabels, ConflictMarkers, ConflictSegment, ConflictSide, ConflictStyle, ContextSegment,
    DEFAULT_MARKER_SIZE, LinePick, MAX_MARKER_SIZE, ParseConflictsOptions, Resolve, SideLabel,
    SideLabelHints, SideLabelKind, SideLabels, assemble_result, has_markers, parse_conflicts,
    parse_side_label, render_conflicts, side_labels,
};
pub use patch::{
    HunkSelection, PATCH_MODES, PatchAlgebra, PatchMode, RawFileSection, RawHunk, RawPatch,
    SelectedHunk, parse_patch, render_raw_patch,
};
