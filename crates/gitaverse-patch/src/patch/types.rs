//! Patch modes and hunk selections. Port of `patch/types.ts`.

use gitaverse_domain::RepoRelativePath;
use serde::{Deserialize, Serialize};

/// What a generated patch is for. It decides which side of the diff is real (what the patch is
/// applied to) and therefore how unselected lines are treated:
///
/// | mode      | diff the hunks come from   | apply the result with          | real side |
/// |-----------|----------------------------|--------------------------------|-----------|
/// | `Stage`   | index -> worktree          | `git apply --cached`           | old       |
/// | `Unstage` | HEAD -> index (`--cached`) | `git apply --cached --reverse` | new       |
/// | `Discard` | index -> worktree          | `git apply --reverse`          | new       |
/// | `Revert`  | parent -> commit           | `git apply --reverse` (worktree, or with `--index`/`--cached`) | new |
///
/// On the old (real) side of a `Stage` patch an unselected deletion stays as context and an
/// unselected addition is dropped; on the new (real) side of the other modes an unselected
/// addition stays as context and an unselected deletion is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PatchMode {
    /// Index -> worktree hunks, applied with `git apply --cached`.
    Stage,
    /// HEAD -> index hunks, applied with `git apply --cached --reverse`.
    Unstage,
    /// Index -> worktree hunks, applied with `git apply --reverse`.
    Discard,
    /// Parent -> commit hunks, applied with `git apply --reverse`.
    Revert,
}

/// Every [`PatchMode`] (TS `patchModes`).
pub const PATCH_MODES: [PatchMode; 4] = [
    PatchMode::Stage,
    PatchMode::Unstage,
    PatchMode::Discard,
    PatchMode::Revert,
];

impl PatchMode {
    /// True for `Stage`: the old side is real and the patch is applied forwards.
    pub const fn is_forward(self) -> bool {
        matches!(self, Self::Stage)
    }
}

/// One hunk of a [`HunkSelection`]: `index` is its position in `FileDiff.hunks`; `lines` are
/// positions in `Hunk.lines` (context positions are allowed and ignored). Without `lines` the
/// hunk is selected whole.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SelectedHunk {
    /// Position of the hunk in the file diff.
    pub index: usize,
    /// Selected line positions; `None` selects every change line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<usize>>,
}

impl SelectedHunk {
    /// The whole hunk `index`.
    pub fn whole(index: usize) -> Self {
        Self { index, lines: None }
    }

    /// The lines `lines` of hunk `index`.
    pub fn with_lines(index: usize, lines: impl Into<Vec<usize>>) -> Self {
        Self {
            index,
            lines: Some(lines.into()),
        }
    }
}

/// A selection of hunks, and optionally of lines inside them, of one file diff. Hunks not listed
/// are not selected.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HunkSelection {
    /// The file the selection belongs to (must equal `FileDiff.path`).
    pub path: RepoRelativePath,
    /// The selected hunks.
    pub hunks: Vec<SelectedHunk>,
}
