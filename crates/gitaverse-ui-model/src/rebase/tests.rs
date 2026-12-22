//! `apps/desktop/src/model/model.test.ts`, `describe('rebase planning')`.

use super::*;
use crate::demo::make_commits;

fn todo(id: &str, action: RebaseAction, msg: &str) -> TodoItem {
    TodoItem {
        id: id.to_owned(),
        action,
        msg: msg.to_owned(),
    }
}

fn planned(id: &str, action: RebaseAction, msg: &str, n: Option<usize>) -> PlannedCommit {
    PlannedCommit {
        id: id.to_owned(),
        action,
        msg: msg.to_owned(),
        n,
    }
}

#[test]
fn folds_squash_fixup_and_removes_drops() {
    let list = [
        todo("a", RebaseAction::Pick, "A"),
        todo("b", RebaseAction::Squash, "B"),
        todo("c", RebaseAction::Fixup, "C"),
        todo("d", RebaseAction::Drop, "D"),
        todo("e", RebaseAction::Reword, "E2"),
    ];
    assert_eq!(
        plan_rebase(&list),
        [
            planned("a", RebaseAction::Pick, "A + B", Some(3)),
            planned("e", RebaseAction::Reword, "E2", None),
        ]
    );
}

#[test]
fn keeps_a_leading_squash_as_its_own_commit() {
    assert_eq!(
        plan_rebase(&[todo("x", RebaseAction::Squash, "X")]),
        [planned("x", RebaseAction::Squash, "X", None)]
    );
}

#[test]
fn moves_items_and_ignores_out_of_range_moves() {
    assert_eq!(move_item(&[1, 2, 3], 0, 2), [2, 3, 1]);
    assert_eq!(move_item(&[1, 2, 3], 2, 0), [3, 1, 2]);
    assert_eq!(move_item(&[1, 2, 3], 0, 5), [1, 2, 3]);
    assert_eq!(move_item(&[1, 2, 3], 1, 1), [1, 2, 3]);
}

#[test]
fn replays_a_lane_onto_another_commit_at_the_end_of_the_timeline() {
    let commits = make_commits();
    let lane: Vec<Commit> = lane_commits(&commits, 5).into_iter().cloned().collect();
    let out = replay_lane(&commits, 5, "c24", &lane, 7_000);
    let moved = lane_commits(&out, 5);
    assert_eq!(out.len(), commits.len());
    assert_eq!(
        moved.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["c15", "c21", "c26"]
    );
    assert_eq!(moved[0].parents, ["c24"]);
    assert_eq!(moved[1].parents, ["c15"]);
    assert_eq!(
        moved.iter().map(|c| c.col).collect::<Vec<_>>(),
        [27, 28, 29]
    );
    // Committed now, authored when they were.
    assert!(moved.iter().all(|c| c.committed_at() == 7_000));
    assert_eq!(
        moved.iter().map(|c| c.ts).collect::<Vec<_>>(),
        lane.iter().map(|c| c.ts).collect::<Vec<_>>()
    );
}

#[test]
fn action_names_and_keys() {
    for a in REBASE_ACTIONS {
        assert_eq!(RebaseAction::from_name(a.as_str()), Some(a));
    }
    assert_eq!(action_for_key("s"), Some(RebaseAction::Squash));
    assert_eq!(action_for_key("x"), None);
}
