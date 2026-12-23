use super::super::tests::{Repo, id};
use super::*;

/// `main` 0 1 4 7, `develop` 2 5 on 1 (HEAD), a topic 3 6 on 1; a stash on 5.
fn repo() -> Repo {
    Repo {
        parents: vec![
            vec![],
            vec![0],
            vec![1],
            vec![1],
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        ],
        tips: vec![7, 5, 6],
        head: 1,
        stashes: vec![5],
        hidden: Vec::new(),
    }
}

use Node::{Commit as C, Wip};

#[test]
fn down_and_up_follow_the_rows() {
    let h = repo().load_all().history();
    // The stash above 5 is stepped over.
    let rows = [Wip, C(7), C(6), C(5), C(4), C(3), C(2), C(1), C(0)];
    for pair in rows.windows(2) {
        assert_eq!(h.below(pair[0]), Some(pair[1]));
        assert_eq!(h.above(pair[1]), Some(pair[0]));
    }
    assert_eq!(h.above(Wip), None);
    assert_eq!(h.below(C(0)), None);
    assert_eq!((h.newest(), h.oldest()), (Some(C(7)), Some(C(0))));
}

#[test]
fn older_and_newer_stay_on_the_branch() {
    let h = repo().load_all().history();
    assert_eq!(h.older(C(7)), Some(C(4)));
    assert_eq!(h.newer(C(4)), Some(C(7)));
    assert_eq!(h.newer(C(7)), None, "main is not checked out");
    assert_eq!(h.older(C(2)), None, "develop ends where it left main");
    // The working changes stand above HEAD's newest commit.
    assert_eq!(h.newer(C(5)), Some(Wip));
    assert_eq!(h.older(Wip), Some(C(5)));
    assert_eq!(h.newer(Wip), None);
}

#[test]
fn the_ends_of_a_branch() {
    let h = repo().load_all().history();
    assert_eq!(h.newest_of(C(1)), Some(C(7)));
    assert_eq!(h.oldest_of(C(7)), Some(C(0)));
    assert_eq!(h.oldest_of(Wip), Some(C(2)));
    assert_eq!(h.newest_of(Wip), None);
}

#[test]
fn left_and_right_go_to_the_commit_nearest_in_time() {
    let h = repo().load_all().history();
    // Columns: main, develop, topic.
    assert_eq!(h.beside(C(4), true), Some(C(5)));
    assert_eq!(h.beside(C(5), true), Some(C(6)));
    assert_eq!(h.beside(C(6), true), None);
    assert_eq!(h.beside(C(6), false), Some(C(5)));
    assert_eq!(h.beside(C(2), false), Some(C(1)));
    assert_eq!(h.beside(C(0), false), None);
    assert_eq!(h.beside(Wip, false), Some(C(7)));
    // Nothing stands beside the first commit: the lane that comes closest, not the next column.
    assert_eq!(h.beside(C(0), true), Some(C(2)));
}

#[test]
fn a_hidden_branch_is_stepped_over_and_left() {
    let mut repo = repo();
    repo.hidden = vec![2];
    let loaded = repo.load_all();
    let h = loaded.history();
    assert_eq!(h.below(C(7)), Some(C(5)));
    assert_eq!(h.above(C(2)), Some(C(4)));
    // From a commit on it: the rows around it, and the lanes from the edge.
    assert_eq!(h.below(C(3)), Some(C(2)));
    assert_eq!(h.above(C(3)), Some(C(4)));
    assert_eq!(h.beside(C(3), true), Some(C(4)));
    assert_eq!(h.beside(C(3), false), Some(C(2)));
    assert_eq!(h.older(C(6)), Some(C(3)));
}

#[test]
fn without_heads_lane_there_are_no_working_changes_to_go_to() {
    let mut repo = repo();
    repo.hidden = vec![1];
    let h = repo.load_all().history();
    assert_eq!(h.above(C(7)), None);
    assert_eq!(h.newer(C(5)), None);
    assert_eq!(h.below(Wip), Some(C(7)));
    assert_eq!(h.older(Wip), None);
}

#[test]
fn a_new_branch_goes_back_to_heads_commit() {
    let mut repo = repo();
    // A branch made on main's commit 4, checked out.
    repo.tips.push(4);
    repo.head = 3;
    let h = repo.load_all().history();
    assert_eq!(h.older(Wip), Some(C(4)));
    assert_eq!(h.newer(C(7)), None);
    assert_eq!(h.oldest_of(Wip), Some(C(4)));
    // Its lane has only the working changes.
    assert_eq!(h.beside(C(7), true), Some(Wip));
    assert_eq!(h.position(&id(4)), Some(4));
}
