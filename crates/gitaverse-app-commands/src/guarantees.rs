//! What undo restores per command kind (implementation-plan §5; port of
//! `commands/guarantees.ts`): refs and HEAD always (with compare-and-swap), the index when it
//! was mergeable at snapshot time, and worktree files only when they were captured in a backup.

use serde::Serialize;

use crate::types::COMMAND_KINDS;

/// When the index is restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IndexGuarantee {
    /// When it was mergeable at snapshot time (TS `'ifMergeable'`).
    IfMergeable,
}

/// What undo does with worktree files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WorktreeGuarantee {
    /// Discarded worktree data comes back from the backup commit, nothing else.
    BackupOnly,
    /// Worktree files are not restored.
    None,
}

/// The guarantee of one command kind (TS `UndoGuarantee`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct UndoGuarantee {
    /// Refs are restored (always `true`).
    pub refs: bool,
    /// HEAD is restored (always `true`).
    pub head: bool,
    /// The index.
    pub index: IndexGuarantee,
    /// Worktree files.
    pub worktree: WorktreeGuarantee,
}

/// Kinds that discard worktree data and therefore back dirty paths up before running.
const DISCARDING: [&str; 10] = [
    "discard",
    "clean",
    "revertHunkFromCommit",
    "restoreFromCommit",
    "branch.checkout",
    "stash.apply",
    "stash.pop",
    "stash.drop",
    "stash.applyPaths",
    "reset",
];

/// The undo guarantee of `kind`, or `None` for a kind outside [`COMMAND_KINDS`]. The
/// model-based property test checks undo/redo sequences against `observable_state` using exactly
/// these columns (TS `undoGuarantees[kind]`).
pub fn undo_guarantee(kind: &str) -> Option<UndoGuarantee> {
    COMMAND_KINDS.contains(&kind).then(|| UndoGuarantee {
        refs: true,
        head: true,
        index: IndexGuarantee::IfMergeable,
        worktree: if DISCARDING.contains(&kind) {
            WorktreeGuarantee::BackupOnly
        } else {
            WorktreeGuarantee::None
        },
    })
}

/// Undo guarantees of every command kind, in [`COMMAND_KINDS`] order (TS `undoGuarantees`).
pub fn undo_guarantees() -> Vec<(&'static str, UndoGuarantee)> {
    COMMAND_KINDS
        .iter()
        .filter_map(|k| undo_guarantee(k).map(|g| (*k, g)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_one_row_per_command_kind_with_the_plan_columns() {
        let rows = undo_guarantees();
        let mut kinds: Vec<&str> = rows.iter().map(|(k, _)| *k).collect();
        kinds.sort_unstable();
        let mut expected = COMMAND_KINDS.to_vec();
        expected.sort_unstable();
        assert_eq!(kinds, expected);
        for (_, g) in &rows {
            assert!(g.refs && g.head);
            assert_eq!(g.index, IndexGuarantee::IfMergeable);
        }
        let worktree = |k: &str| undo_guarantee(k).unwrap().worktree;
        assert_eq!(worktree("discard"), WorktreeGuarantee::BackupOnly);
        assert_eq!(worktree("reset"), WorktreeGuarantee::BackupOnly);
        assert_eq!(worktree("stash.pop"), WorktreeGuarantee::BackupOnly);
        assert_eq!(worktree("commit"), WorktreeGuarantee::None);
        assert_eq!(worktree("branch.create"), WorktreeGuarantee::None);
        assert_eq!(undo_guarantee("fetch"), None);
        // The discarding set only names known kinds.
        assert!(DISCARDING.iter().all(|k| COMMAND_KINDS.contains(k)));
        assert_eq!(
            serde_json::to_value(undo_guarantee("reset").unwrap()).unwrap(),
            serde_json::json!({"refs": true, "head": true, "index": "ifMergeable", "worktree": "backupOnly"})
        );
    }
}
