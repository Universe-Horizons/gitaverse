//! Rows that are not commits of the walk: WIP rows per worktree and stash rows. Port of
//! `graph/synthetic-rows.ts`.

use gitaverse_domain::{
    Oid, RefName, RepoPath, RepositoryOperationState, StashRef, StatusCode, WorkingTreeStatus,
    Worktree,
};
use serde::{Deserialize, Serialize};

use crate::typed::js_cmp;

/// Change counts of a WIP row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WipCounts {
    /// Entries with index changes.
    pub staged: u32,
    /// Entries with worktree changes.
    pub unstaged: u32,
    /// Untracked entries.
    pub untracked: u32,
    /// Unmerged entries.
    pub conflicted: u32,
}

/// The kind of an operation in progress in a worktree (TS `RepositoryOperationState['kind']`
/// without `none`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    /// A merge.
    Merge,
    /// A rebase.
    Rebase,
    /// A cherry-pick.
    CherryPick,
    /// A revert.
    Revert,
    /// A bisect session.
    Bisect,
}

impl OperationKind {
    /// The kind of `state`, `None` when nothing is in progress.
    pub fn of(state: &RepositoryOperationState) -> Option<Self> {
        match state {
            RepositoryOperationState::None => None,
            RepositoryOperationState::Merge { .. } => Some(Self::Merge),
            RepositoryOperationState::Rebase { .. } => Some(Self::Rebase),
            RepositoryOperationState::CherryPick { .. } => Some(Self::CherryPick),
            RepositoryOperationState::Revert { .. } => Some(Self::Revert),
            RepositoryOperationState::Bisect => Some(Self::Bisect),
        }
    }

    /// The TS name (`merge`, `rebase`, `cherryPick`, `revert`, `bisect`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherryPick",
            Self::Revert => "revert",
            Self::Bisect => "bisect",
        }
    }
}

/// A working-directory row (F-002): one per worktree with uncommitted work, drawn on top of the
/// graph above the worktree's HEAD commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipRow {
    /// Stable id: `wip:<worktree path>`.
    pub id: String,
    /// The worktree.
    pub worktree_path: RepoPath,
    /// The main worktree.
    pub is_main: bool,
    /// The commit the row hangs off (the worktree's HEAD); absent on an unborn branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Oid>,
    /// The checked-out branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<RefName>,
    /// Absent while the worktree's status is not known yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<WipCounts>,
    /// Merge, rebase, ... in progress in this worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<OperationKind>,
}

/// A stash row (F-011), drawn as a node off its base commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StashRow {
    /// Stable id: `stash:<stash commit oid>` (the index shifts when stashes are pushed).
    pub id: String,
    /// Position in the stash list.
    pub index: u32,
    /// The stash commit.
    pub oid: Oid,
    /// The commit the stash was taken on.
    pub parent: Oid,
    /// The stash message.
    pub message: String,
    /// Unix seconds.
    pub time: i64,
}

/// A row that is not a commit of the walk.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SyntheticRow {
    /// A working-directory row.
    Wip(WipRow),
    /// A stash row.
    Stash(StashRow),
}

/// A worktree and, once known, its status: the input of [`SyntheticRows::wip`].
#[derive(Debug, Clone, Copy)]
pub struct WorktreeStatus<'a> {
    /// The worktree.
    pub worktree: &'a Worktree,
    /// Its status, `None` while it is not known yet.
    pub status: Option<&'a WorkingTreeStatus>,
}

fn counts_of(status: &WorkingTreeStatus) -> WipCounts {
    let mut c = WipCounts::default();
    for e in &status.entries {
        if e.conflict.is_some()
            || e.index == StatusCode::Unmerged
            || e.worktree == StatusCode::Unmerged
        {
            c.conflicted += 1;
        } else if e.index == StatusCode::Untracked {
            c.untracked += 1;
        } else if e.index != StatusCode::Ignored {
            if e.index != StatusCode::Unmodified {
                c.staged += 1;
            }
            if e.worktree != StatusCode::Unmodified {
                c.unstaged += 1;
            }
        }
    }
    c
}

fn has_work(c: WipCounts) -> bool {
    c.staged + c.unstaged + c.untracked + c.conflicted > 0
}

/// Builders of the synthetic rows.
#[derive(Debug, Clone, Copy)]
pub struct SyntheticRows;

impl SyntheticRows {
    /// WIP rows: one per non-bare worktree that has changes or an operation in progress, plus
    /// one per worktree whose status is still unknown (`counts` absent), so the row does not pop
    /// in late. The main worktree comes first, then the others by path. Ignored files never
    /// count.
    pub fn wip(worktrees: &[WorktreeStatus<'_>]) -> Vec<SyntheticRow> {
        let mut rows: Vec<WipRow> = Vec::new();
        for WorktreeStatus { worktree, status } in worktrees {
            if worktree.is_bare {
                continue;
            }
            let mut row = WipRow {
                id: format!("wip:{}", worktree.path),
                worktree_path: worktree.path.clone(),
                is_main: worktree.is_main,
                parent: worktree.head.clone(),
                branch: worktree.branch.clone(),
                counts: None,
                operation: None,
            };
            let Some(status) = status else {
                rows.push(row);
                continue;
            };
            let counts = counts_of(status);
            let operation = OperationKind::of(&status.operation);
            if !has_work(counts) && operation.is_none() {
                continue;
            }
            if let Some(oid) = &status.head.oid {
                row.parent = Some(oid.clone());
            }
            row.counts = Some(counts);
            row.operation = operation;
            rows.push(row);
        }
        rows.sort_by(|a, b| {
            b.is_main
                .cmp(&a.is_main)
                .then_with(|| js_cmp(a.worktree_path.as_str(), b.worktree_path.as_str()))
        });
        rows.into_iter().map(SyntheticRow::Wip).collect()
    }

    /// Stash rows, newest (`stash@{0}`) first, each hanging off its base commit.
    pub fn stashes(stashes: &[StashRef]) -> Vec<SyntheticRow> {
        let mut sorted: Vec<&StashRef> = stashes.iter().collect();
        sorted.sort_by_key(|s| s.index);
        sorted
            .into_iter()
            .map(|s| {
                SyntheticRow::Stash(StashRow {
                    id: format!("stash:{}", s.oid),
                    index: s.index,
                    oid: s.oid.clone(),
                    parent: s.base_oid.clone(),
                    message: s.message.clone(),
                    time: s.time,
                })
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "synthetic_rows_tests.rs"]
mod tests;
