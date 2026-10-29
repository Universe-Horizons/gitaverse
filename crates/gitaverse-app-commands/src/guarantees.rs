//! What undo restores per command kind (implementation-plan §5; port of
//! `commands/guarantees.ts`, extended to every registered kind): refs and HEAD always (with
//! compare-and-swap), the index when it was mergeable at snapshot time, and worktree files only
//! when they were captured in a backup, or, for the commands that move HEAD's branch, as
//! `reset --keep` and `checkout` leave them.
//!
//! The columns mirror `observable_state` (refs, HEAD, index, tracked worktree files).
//! Configuration that an undo also puts back (remotes, gitflow keys, hooks) is described in the
//! plan's table, not here. Undo never touches a remote: a command that changed one is not
//! undoable.
//!
//! A command that stopped on conflicts (pull, merge, rebase, cherry-pick) leaves an operation in
//! progress with an unmerged index. The pipeline refuses its undo while the operation is in
//! progress (`OperationInProgress`); aborting it (the rewrite undo service does that first)
//! puts the index and the files back, and the entry's undo then restores the rest, so the
//! columns hold for the state after the abort. `gitflow.finish` never stops part-way: it
//! aborts and rolls back itself.

use serde::Serialize;

use crate::registry::CommandRegistry;
use crate::types::COMMAND_KINDS;

/// When the index is restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IndexGuarantee {
    /// Read back as it was before the command when it was mergeable at snapshot time (TS
    /// `'ifMergeable'`).
    IfMergeable,
    /// The paths the command changed go back to the restored commit (`reset --keep`, a
    /// checkout); other staged changes stay.
    KeepLocal,
    /// Not restored: the command does not change the index, or it is not undoable.
    None,
}

/// What undo does with worktree files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WorktreeGuarantee {
    /// Discarded worktree data comes back from the backup commit, nothing else.
    BackupOnly,
    /// Tracked files the command changed go back to the restored commit or index; uncommitted
    /// changes elsewhere are kept, and an undo that would overwrite one refuses (`reset --keep`,
    /// a checkout).
    KeepLocal,
    /// Worktree files are not restored.
    None,
}

/// The guarantee of one command kind (TS `UndoGuarantee`, plus `undoable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct UndoGuarantee {
    /// The command is journaled and can be undone and redone; `false` for commands whose effect
    /// no local undo can take back (a push, a maintenance run) or that are undone through
    /// another entry (conflict resolution and sequencer steps, through the operation's entry).
    pub undoable: bool,
    /// Every ref the command changed is restored with compare-and-swap (`true` exactly when
    /// undoable).
    pub refs: bool,
    /// HEAD is restored (`true` exactly when undoable).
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

/// Kinds of [`COMMAND_KINDS`] that are not journaled (their handlers answer
/// `undoable() == false`): `worktree prune` drops administrative data of missing worktrees and
/// `submodule update` changes the submodules' own repositories.
const LOCAL_NOT_UNDOABLE: [&str; 2] = ["worktree.prune", "submodule.update"];

const fn row(index: IndexGuarantee, worktree: WorktreeGuarantee) -> UndoGuarantee {
    UndoGuarantee {
        undoable: true,
        refs: true,
        head: true,
        index,
        worktree,
    }
}

/// Refs and HEAD only: the command changes neither the index nor files.
const REFS: UndoGuarantee = row(IndexGuarantee::None, WorktreeGuarantee::None);
/// The commands that move HEAD's branch (merge, rebase, cherry-pick, gitflow finish): the
/// branch goes back with `reset --keep`, the staged index of the time before is read back.
const MOVING: UndoGuarantee = row(IndexGuarantee::IfMergeable, WorktreeGuarantee::KeepLocal);
/// `reset --keep` alone, or a checkout: index and files of the changed paths follow.
const KEEP_LOCAL: UndoGuarantee = row(IndexGuarantee::KeepLocal, WorktreeGuarantee::KeepLocal);
/// Not journaled: undo restores nothing.
const NOT_UNDOABLE: UndoGuarantee = UndoGuarantee {
    undoable: false,
    refs: false,
    head: false,
    index: IndexGuarantee::None,
    worktree: WorktreeGuarantee::None,
};

/// The kinds registered outside the Round 1 pipeline (remote, rewrite, working files,
/// maintenance), with their guarantees. Each module's tests check its handlers against this
/// table with [`undo_guarantee_gaps`].
const MODULE_GUARANTEES: [(&str, UndoGuarantee); 25] = [
    // Remote management: config and the remote's tracking refs and upstreams.
    ("remote.add", REFS),
    ("remote.remove", REFS),
    ("remote.rename", REFS),
    ("remote.setUrl", REFS),
    // The remote-tracking refs and tags the fetch moved; the remote is never touched.
    ("fetch", REFS),
    // The branch with `reset --keep`, and the remote-tracking refs the pull fetched.
    ("pull", KEEP_LOCAL),
    // A push changes the remote, which no local undo takes back (that would need a force push).
    ("push", NOT_UNDOABLE),
    ("push.tags", NOT_UNDOABLE),
    ("push.delete", NOT_UNDOABLE),
    ("merge", MOVING),
    ("merge.fastForward", MOVING),
    ("merge.squash", MOVING),
    ("rebase", MOVING),
    ("cherryPick", MOVING),
    // Steps of the operation in progress: the operation's own entry is what undo reverts.
    ("rewrite.continue", NOT_UNDOABLE),
    ("rewrite.skip", NOT_UNDOABLE),
    ("rewrite.abort", NOT_UNDOABLE),
    // The unmerged index cannot be snapshotted; aborting the operation discards them.
    ("conflict.takeSide", NOT_UNDOABLE),
    ("conflict.resolve", NOT_UNDOABLE),
    ("conflict.markResolved", NOT_UNDOABLE),
    // Config and the branches it created.
    ("gitflow.init", REFS),
    // The branch is deleted and the old one checked out again.
    ("gitflow.start", KEEP_LOCAL),
    ("gitflow.finish", MOVING),
    // The file from the backup commit (or deleted, when the save created it); the index when
    // the save staged it.
    (
        "file.write",
        row(IndexGuarantee::IfMergeable, WorktreeGuarantee::BackupOnly),
    ),
    // `gc`, `commit-graph` and LFS pruning drop unreachable data and caches: nothing to undo.
    ("maintenance.run", NOT_UNDOABLE),
];

fn local_guarantee(kind: &str) -> UndoGuarantee {
    if LOCAL_NOT_UNDOABLE.contains(&kind) {
        return NOT_UNDOABLE;
    }
    row(
        IndexGuarantee::IfMergeable,
        if DISCARDING.contains(&kind) {
            WorktreeGuarantee::BackupOnly
        } else {
            WorktreeGuarantee::None
        },
    )
}

/// The undo guarantee of `kind`, or `None` for a kind without a row. The model-based property
/// test checks undo/redo sequences against `observable_state` using exactly these columns (TS
/// `undoGuarantees[kind]`).
pub fn undo_guarantee(kind: &str) -> Option<UndoGuarantee> {
    if COMMAND_KINDS.contains(&kind) {
        return Some(local_guarantee(kind));
    }
    MODULE_GUARANTEES
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, g)| *g)
}

/// Undo guarantees of every command kind: [`COMMAND_KINDS`] in order, then the kinds of the
/// later modules (TS `undoGuarantees`).
pub fn undo_guarantees() -> Vec<(&'static str, UndoGuarantee)> {
    COMMAND_KINDS
        .iter()
        .map(|k| (*k, local_guarantee(k)))
        .chain(MODULE_GUARANTEES.iter().copied())
        .collect()
}

/// The registered kinds of `registry` that have no row, or whose row disagrees with the
/// handler about being undoable, one line each (empty when every handler is covered).
/// rust-coding-standards.md §13.4: every handler has its row.
pub fn undo_guarantee_gaps(registry: &CommandRegistry) -> Vec<String> {
    registry
        .list()
        .into_iter()
        .filter_map(|d| match undo_guarantee(&d.command_type) {
            None => Some(format!("{}: no undo guarantee row", d.command_type)),
            Some(g) if g.undoable != d.undoable => Some(format!(
                "{}: the row says undoable = {}, the handler {}",
                d.command_type, g.undoable, d.undoable
            )),
            Some(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use gitaverse_domain::ChangeArea;
    use gitaverse_kernel::{BoxFuture, Message, Result};
    use gitaverse_ports::Pathspec;

    use super::*;
    use crate::handler::{CommandContext, CommandHandler, RefsTouched};
    use crate::types::{CancellationClass, CommandCategory, Warning};

    #[test]
    fn has_one_row_per_command_kind_with_the_plan_columns() {
        let rows = undo_guarantees();
        let kinds: BTreeSet<&str> = rows.iter().map(|(k, _)| *k).collect();
        assert_eq!(kinds.len(), rows.len(), "one row per kind");
        assert_eq!(rows.len(), COMMAND_KINDS.len() + MODULE_GUARANTEES.len());
        assert!(COMMAND_KINDS.iter().all(|k| kinds.contains(k)));
        for (kind, g) in &rows {
            // Refs and HEAD are restored exactly when the command is undoable, and a command
            // that is not undoable promises nothing else either.
            assert_eq!(g.refs, g.undoable, "{kind}");
            assert_eq!(g.head, g.undoable, "{kind}");
            if !g.undoable {
                assert_eq!(*g, NOT_UNDOABLE, "{kind}");
            }
        }
        let g = |k: &str| undo_guarantee(k).unwrap();
        for k in COMMAND_KINDS {
            if !LOCAL_NOT_UNDOABLE.contains(&k) {
                assert_eq!(g(k).index, IndexGuarantee::IfMergeable, "{k}");
            }
        }
        assert_eq!(g("discard").worktree, WorktreeGuarantee::BackupOnly);
        assert_eq!(g("reset").worktree, WorktreeGuarantee::BackupOnly);
        assert_eq!(g("stash.pop").worktree, WorktreeGuarantee::BackupOnly);
        assert_eq!(g("commit").worktree, WorktreeGuarantee::None);
        assert_eq!(g("branch.create").worktree, WorktreeGuarantee::None);
        assert!(!g("worktree.prune").undoable && !g("submodule.update").undoable);
        assert_eq!(undo_guarantee("no.such.kind"), None);
        // The discarding set only names known kinds.
        assert!(DISCARDING.iter().all(|k| COMMAND_KINDS.contains(k)));
        assert!(LOCAL_NOT_UNDOABLE.iter().all(|k| COMMAND_KINDS.contains(k)));
        assert_eq!(
            serde_json::to_value(g("reset")).unwrap(),
            serde_json::json!({
                "undoable": true, "refs": true, "head": true,
                "index": "ifMergeable", "worktree": "backupOnly"
            })
        );
    }

    #[test]
    fn remote_and_rewrite_rows_never_promise_to_undo_a_push_or_a_conflict_step() {
        let g = |k: &str| undo_guarantee(k).unwrap();
        for k in ["push", "push.tags", "push.delete", "maintenance.run"] {
            assert_eq!(g(k), NOT_UNDOABLE, "{k}");
        }
        for k in [
            "rewrite.continue",
            "rewrite.skip",
            "rewrite.abort",
            "conflict.takeSide",
            "conflict.resolve",
            "conflict.markResolved",
        ] {
            assert_eq!(g(k), NOT_UNDOABLE, "{k}");
        }
        assert_eq!(g("fetch"), REFS);
        assert_eq!(g("remote.remove"), REFS);
        assert_eq!(g("pull").worktree, WorktreeGuarantee::KeepLocal);
        assert_eq!(g("rebase").worktree, WorktreeGuarantee::KeepLocal);
        assert_eq!(g("merge").index, IndexGuarantee::IfMergeable);
        assert_eq!(g("file.write").worktree, WorktreeGuarantee::BackupOnly);
        assert_eq!(
            serde_json::to_value(g("push")).unwrap(),
            serde_json::json!({
                "undoable": false, "refs": false, "head": false,
                "index": "none", "worktree": "none"
            })
        );
    }

    struct Probe {
        kind: &'static str,
        undoable: bool,
    }

    impl CommandHandler for Probe {
        type Params = ();
        type Output = ();

        fn command_type(&self) -> &str {
            self.kind
        }
        fn category(&self) -> CommandCategory {
            CommandCategory::Local
        }
        fn undoable(&self) -> bool {
            self.undoable
        }
        fn cancellable(&self) -> CancellationClass {
            CancellationClass::QueuedOnly
        }
        fn describe(&self, _p: &()) -> Message {
            Message::new("probe", "probe")
        }
        fn touches(&self, _p: &()) -> Vec<ChangeArea> {
            Vec::new()
        }
        fn refs_touched(&self, _p: &()) -> RefsTouched {
            RefsTouched::Names(Vec::new())
        }
        fn discards_worktree(&self, _p: &()) -> Option<Vec<Pathspec>> {
            None
        }
        fn preconditions<'a>(
            &'a self,
            _ctx: &'a CommandContext,
            _p: &'a (),
        ) -> BoxFuture<'a, Result<Vec<Warning>>> {
            Box::pin(std::future::ready(Ok(Vec::new())))
        }
        fn execute<'a>(
            &'a self,
            _ctx: &'a CommandContext,
            _p: &'a (),
        ) -> BoxFuture<'a, Result<()>> {
            Box::pin(std::future::ready(Ok(())))
        }
    }

    #[test]
    fn gaps_name_registered_kinds_without_a_row_or_with_another_undoability() {
        let registry = CommandRegistry::new();
        for (kind, undoable) in [("fetch", true), ("push", false), ("commit", true)] {
            registry
                .register(Arc::new(Probe { kind, undoable }))
                .unwrap()
                .detach();
        }
        assert_eq!(undo_guarantee_gaps(&registry), Vec::<String>::new());
        for (kind, undoable) in [("new.kind", true), ("maintenance.run", true)] {
            registry
                .register(Arc::new(Probe { kind, undoable }))
                .unwrap()
                .detach();
        }
        assert_eq!(
            undo_guarantee_gaps(&registry),
            [
                "maintenance.run: the row says undoable = false, the handler true",
                "new.kind: no undo guarantee row",
            ]
        );
    }
}
