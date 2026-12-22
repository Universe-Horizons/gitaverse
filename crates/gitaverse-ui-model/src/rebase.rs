//! Interactive-rebase planning and commit replay on the view model: the port of
//! `apps/desktop/src/model/rebase.ts`.

use std::collections::HashSet;

use crate::graph::{lane_commits, max_col};
use crate::state::{RebaseAction, TodoItem};
use crate::types::Commit;

/// Every action, in the order the dialog lists them (TS `REBASE_ACTIONS`).
pub const REBASE_ACTIONS: [RebaseAction; 6] = [
    RebaseAction::Pick,
    RebaseAction::Reword,
    RebaseAction::Squash,
    RebaseAction::Fixup,
    RebaseAction::Edit,
    RebaseAction::Drop,
];

impl RebaseAction {
    /// The TS name (`pick`, `reword`, ...), as the dialog shows it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Reword => "reword",
            Self::Squash => "squash",
            Self::Fixup => "fixup",
            Self::Edit => "edit",
            Self::Drop => "drop",
        }
    }

    /// The action of a TS name; `None` for anything else.
    pub fn from_name(name: &str) -> Option<Self> {
        REBASE_ACTIONS.into_iter().find(|a| a.as_str() == name)
    }
}

/// The action a key sets in the interactive-rebase dialog: `p`, `r`, `s`, `f`, `e`, `d` (TS
/// `ACTION_KEYS`; the key is matched in lower case).
pub fn action_for_key(key: &str) -> Option<RebaseAction> {
    match key {
        "p" => Some(RebaseAction::Pick),
        "r" => Some(RebaseAction::Reword),
        "s" => Some(RebaseAction::Squash),
        "f" => Some(RebaseAction::Fixup),
        "e" => Some(RebaseAction::Edit),
        "d" => Some(RebaseAction::Drop),
        _ => None,
    }
}

/// A commit of the rebase result (TS `PlannedCommit`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlannedCommit {
    /// The todo item's commit.
    pub id: String,
    /// Its action.
    pub action: RebaseAction,
    /// Resulting message.
    pub msg: String,
    /// How many todo items were folded into this commit (squash/fixup); `None` for one.
    pub n: Option<usize>,
}

/// The commits a todo list produces (TS `planRebase`): drops removed, squash and fixup folded
/// into the previous commit (a squash joins the messages with ` + `).
pub fn plan_rebase(todo: &[TodoItem]) -> Vec<PlannedCommit> {
    let mut out: Vec<PlannedCommit> = Vec::new();
    for r in todo {
        if r.action == RebaseAction::Drop {
            continue;
        }
        if matches!(r.action, RebaseAction::Squash | RebaseAction::Fixup)
            && let Some(prev) = out.last_mut()
        {
            if r.action == RebaseAction::Squash {
                prev.msg = format!("{} + {}", prev.msg, r.msg);
            }
            prev.n = Some(prev.n.unwrap_or(1) + 1);
            continue;
        }
        out.push(PlannedCommit {
            id: r.id.clone(),
            action: r.action,
            msg: r.msg.clone(),
            n: None,
        });
    }
    out
}

/// `list` with the item at `from` moved to `to`; an unchanged copy when either is out of range
/// (TS `moveItem`).
pub fn move_item<T: Clone>(list: &[T], from: usize, to: usize) -> Vec<T> {
    let mut next = list.to_vec();
    if from == to || from >= list.len() || to >= list.len() {
        return next;
    }
    let m = next.remove(from);
    next.insert(to, m);
    next
}

/// Replaces the commits of `lane` with `items`, chained onto `onto_id` and appended at the end
/// of the timeline: rebased commits are new commits, committed at `now_ms`, by the same authors
/// at the same author times (TS `replayLane`).
pub fn replay_lane(
    commits: &[Commit],
    lane: usize,
    onto_id: &str,
    items: &[Commit],
    now_ms: i64,
) -> Vec<Commit> {
    let mut col = max_col(commits);
    let mut prev = onto_id.to_owned();
    let ids: HashSet<&str> = lane_commits(commits, lane)
        .into_iter()
        .map(|c| c.id.as_str())
        .collect();
    let mut out: Vec<Commit> = commits
        .iter()
        .filter(|c| !ids.contains(c.id.as_str()))
        .cloned()
        .collect();
    for c in items {
        col += 1;
        let n = Commit {
            parents: vec![prev.clone()],
            col: u32::try_from(col).unwrap_or(u32::MAX),
            lane,
            committed: Some(now_ms),
            ..c.clone()
        };
        prev.clone_from(&n.id);
        out.push(n);
    }
    out
}

#[cfg(test)]
mod tests;
