//! The 3-pane merge tool: the port of `apps/desktop/src/model/merge.ts`.
//!
//! Which side or sides of each conflict land in the output, how many conflicts are left, and
//! the merged file with conflict markers where nothing was chosen.

use crate::state::{ConflictChoice, MergeChoices};
use crate::types::{ConflictId, MergeBlock};

/// No side chosen for either conflict (TS `NO_CHOICES`).
pub fn no_choices() -> MergeChoices {
    [
        (ConflictId::H1, ConflictChoice::default()),
        (ConflictId::H2, ConflictChoice::default()),
    ]
    .into_iter()
    .collect()
}

/// A side of a conflict (TS `'c' | 'i'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictSide {
    /// `c`: current (ours).
    Current,
    /// `i`: incoming (theirs).
    Incoming,
}

/// The same side for every conflict (TS `takeAll`).
pub fn take_all(side: ConflictSide) -> MergeChoices {
    let choice = ConflictChoice {
        c: side == ConflictSide::Current,
        i: side == ConflictSide::Incoming,
    };
    [(ConflictId::H1, choice), (ConflictId::H2, choice)]
        .into_iter()
        .collect()
}

/// True for a conflict block (TS `isConflict`).
pub fn is_conflict(b: &MergeBlock) -> bool {
    matches!(b, MergeBlock::Conflict { .. })
}

/// The choice of one conflict (nothing chosen when absent).
pub fn choice_of(choices: &MergeChoices, id: ConflictId) -> ConflictChoice {
    choices.get(&id).copied().unwrap_or_default()
}

/// True when a side is chosen for both conflicts (the check of TS `markResolved`).
pub fn all_resolved(choices: &MergeChoices) -> bool {
    [ConflictId::H1, ConflictId::H2].into_iter().all(|id| {
        let m = choice_of(choices, id);
        m.c || m.i
    })
}

/// The number of conflicts with no side chosen (TS `unresolvedCount`).
pub fn unresolved_count(blocks: &[MergeBlock], choices: &MergeChoices) -> usize {
    blocks
        .iter()
        .filter(|b| match b {
            MergeBlock::Conflict { id, .. } => {
                let m = choice_of(choices, *id);
                !m.c && !m.i
            }
            MergeBlock::Context { .. } => false,
        })
        .count()
}

/// What a line of the merged file is (TS `OutputKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputKind {
    /// `context`: both sides agree.
    Context,
    /// `taken`: a chosen side.
    Taken,
    /// `marker`: a conflict marker.
    Marker,
    /// `conflict`: a line inside an unresolved conflict.
    Conflict,
}

/// A line of the merged file (TS `OutputLine`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutputLine {
    /// Line number in the result, `None` inside an unresolved conflict.
    pub n: Option<usize>,
    /// Text.
    pub t: String,
    /// Kind.
    pub kind: OutputKind,
}

/// The merged file: context, chosen sides, and conflict markers where nothing was chosen (TS
/// `mergeOutput`); `ours` and `theirs` name the sides in the markers.
pub fn merge_output(
    blocks: &[MergeBlock],
    choices: &MergeChoices,
    ours: &str,
    theirs: &str,
) -> Vec<OutputLine> {
    let mut out = Vec::new();
    let mut n = 1;
    let mut numbered = |out: &mut Vec<OutputLine>, t: &str, kind: OutputKind| {
        out.push(OutputLine {
            n: Some(n),
            t: t.to_owned(),
            kind,
        });
        n += 1;
    };
    let unnumbered = |out: &mut Vec<OutputLine>, t: &str, kind: OutputKind| {
        out.push(OutputLine {
            n: None,
            t: t.to_owned(),
            kind,
        });
    };
    for b in blocks {
        match b {
            MergeBlock::Context { ctx } => {
                for t in ctx {
                    numbered(&mut out, t, OutputKind::Context);
                }
            }
            MergeBlock::Conflict { id, cur, inc, .. } => {
                let m = choice_of(choices, *id);
                if !m.c && !m.i {
                    unnumbered(&mut out, &format!("<<<<<<< {ours}"), OutputKind::Marker);
                    for t in cur {
                        unnumbered(&mut out, t, OutputKind::Conflict);
                    }
                    unnumbered(&mut out, "=======", OutputKind::Marker);
                    for t in inc {
                        unnumbered(&mut out, t, OutputKind::Conflict);
                    }
                    unnumbered(&mut out, &format!(">>>>>>> {theirs}"), OutputKind::Marker);
                    continue;
                }
                if m.c {
                    for t in cur {
                        numbered(&mut out, t, OutputKind::Taken);
                    }
                }
                if m.i {
                    for t in inc {
                        numbered(&mut out, t, OutputKind::Taken);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
