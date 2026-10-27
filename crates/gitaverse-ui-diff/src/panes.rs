//! What the merge tool shows, as pure functions (rust-coding-standards.md §15.1): its panes,
//! the texts of its header and checkboxes, and the conflict numbering of `MergeTool.tsx`.

use gitaverse_ui_model::demo::short_sha;
use gitaverse_ui_model::merge::ConflictSide;
use gitaverse_ui_model::{ConflictChoice, ConflictId, MergeBlock, MergeChoices};

/// Our side of the scripted rebase (TS `OURS`).
pub const OURS: &str = "main";
/// Their side of the scripted rebase (TS `THEIRS`).
pub const THEIRS: &str = "fix/crlf-diff";
/// The abbreviated SHA of our side's tip, as the prototype wrote it.
pub const OURS_SHA: &str = "41c08e2";
/// The conflicted file of the scripted rebase.
pub const MERGE_PATH: &str = "src/diff/eol.ts";
/// The note of the output pane.
pub const OUTPUT_NOTE: &str = "editable · ticks above choose what lands here";

/// A pane of the merge tool (TS `Side`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pane {
    /// `cur`: the current side (ours).
    Current,
    /// `base`: the common ancestor.
    Base,
    /// `inc`: the incoming side (theirs).
    Incoming,
}

impl Pane {
    /// The TS side name, used in element ids.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "cur",
            Self::Base => "base",
            Self::Incoming => "inc",
        }
    }

    /// The pane title.
    pub fn title(self) -> &'static str {
        match self {
            Self::Current => "Current",
            Self::Base => "Base",
            Self::Incoming => "Incoming",
        }
    }

    /// The muted text after the title: the branch or merge base and its SHA.
    pub fn sub(self) -> String {
        match self {
            Self::Current => format!("{OURS} · {OURS_SHA}"),
            Self::Base => format!("merge-base · {}", short_sha("c12")),
            Self::Incoming => format!("{THEIRS} · {}", short_sha("c26")),
        }
    }

    /// The side a pane's checkboxes choose; the base pane has none.
    pub fn side(self) -> Option<ConflictSide> {
        match self {
            Self::Current => Some(ConflictSide::Current),
            Self::Base => None,
            Self::Incoming => Some(ConflictSide::Incoming),
        }
    }

    /// The lines of a conflict block on this pane's side.
    pub fn lines(self, block: &MergeBlock) -> &[String] {
        match block {
            MergeBlock::Context { ctx } => ctx,
            MergeBlock::Conflict { base, cur, inc, .. } => match self {
                Self::Current => cur,
                Self::Base => base,
                Self::Incoming => inc,
            },
        }
    }
}

/// The panes shown, left to right (TS `panes`): the base only with `show_base`.
pub fn panes(show_base: bool) -> Vec<Pane> {
    if show_base {
        vec![Pane::Current, Pane::Base, Pane::Incoming]
    } else {
        vec![Pane::Current, Pane::Incoming]
    }
}

/// The header status (TS `${unresolved} of 2 conflicts unresolved` or `All conflicts
/// resolved`).
pub fn status_label(unresolved: usize, total: usize) -> String {
    if unresolved == 0 {
        "All conflicts resolved".to_owned()
    } else {
        format!("{unresolved} of {total} conflicts unresolved")
    }
}

/// The label of the take-all button and of a pane's checkboxes for `side`.
pub fn take_label(side: ConflictSide) -> String {
    match side {
        ConflictSide::Current => format!("Take {OURS}"),
        ConflictSide::Incoming => format!("Take {THEIRS}"),
    }
}

/// A checkbox's label (TS `Take main · conflict 1 of 2`).
pub fn conflict_label(side: ConflictSide, number: usize, total: usize) -> String {
    format!("{} · conflict {number} of {total}", take_label(side))
}

/// The number of conflict blocks.
pub fn conflict_count(blocks: &[MergeBlock]) -> usize {
    blocks
        .iter()
        .filter(|b| matches!(b, MergeBlock::Conflict { .. }))
        .count()
}

/// Whether `side` of conflict `id` is ticked.
pub fn is_taken(choices: &MergeChoices, id: ConflictId, side: ConflictSide) -> bool {
    let m = choices.get(&id).copied().unwrap_or_default();
    match side {
        ConflictSide::Current => m.c,
        ConflictSide::Incoming => m.i,
    }
}

/// `choices` with `side` of conflict `id` flipped (TS `toggle`).
pub fn toggled(choices: &MergeChoices, id: ConflictId, side: ConflictSide) -> MergeChoices {
    let mut next = choices.clone();
    let m: &mut ConflictChoice = next.entry(id).or_default();
    match side {
        ConflictSide::Current => m.c = !m.c,
        ConflictSide::Incoming => m.i = !m.i,
    }
    next
}

/// The element id of a checkbox (`merge-check-cur-h1`).
pub fn check_id(side: ConflictSide, id: ConflictId) -> String {
    let side = match side {
        ConflictSide::Current => "cur",
        ConflictSide::Incoming => "inc",
    };
    let id = match id {
        ConflictId::H1 => "h1",
        ConflictId::H2 => "h2",
    };
    format!("merge-check-{side}-{id}")
}

#[cfg(test)]
mod tests;
