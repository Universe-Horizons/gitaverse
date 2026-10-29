//! Port of `synthetic-rows.test.ts`.

use gitaverse_domain::{
    ConflictKind, HeadKind, HeadState, RefName, RepoPath, RepoRelativePath,
    RepositoryOperationState, StashRef, StatusCode, StatusEntry, StatusModes, UntrackedMode,
    WorkingTreeStatus, Worktree,
};

use super::*;
use crate::test_fixtures::oid_for;

use StatusCode::{
    Added as A, Deleted as D, Ignored as I, Modified as M, Renamed as R, Unmerged as U,
    Unmodified as N, Untracked as Q,
};

fn entry(path: &str, index: StatusCode, worktree: StatusCode) -> StatusEntry {
    StatusEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        orig_path: None,
        index,
        worktree,
        submodule: None,
        modes: StatusModes {
            head: "100644".into(),
            index: "100644".into(),
            worktree: "100644".into(),
        },
        conflict: None,
        path_lossy: false,
    }
}

fn conflicted(mut e: StatusEntry, kind: ConflictKind) -> StatusEntry {
    e.conflict = Some(kind);
    e
}

fn main_ref() -> RefName {
    RefName::parse("refs/heads/main").unwrap()
}

fn status(entries: Vec<StatusEntry>) -> WorkingTreeStatus {
    WorkingTreeStatus {
        head: HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(main_ref()),
            oid: Some(oid_for("H")),
        },
        upstream: None,
        entries,
        stash_count: None,
        operation: RepositoryOperationState::None,
        untracked_mode: UntrackedMode::Normal,
        truncated: false,
    }
}

fn worktree(path: &str) -> Worktree {
    Worktree {
        path: RepoPath::parse(path).unwrap(),
        head: None,
        branch: None,
        is_bare: false,
        is_detached: false,
        locked: None,
        prunable: None,
        is_main: false,
    }
}

fn wt<'a>(worktree: &'a Worktree, status: Option<&'a WorkingTreeStatus>) -> WorktreeStatus<'a> {
    WorktreeStatus { worktree, status }
}

fn wips(rows: &[SyntheticRow]) -> Vec<&WipRow> {
    rows.iter()
        .map(|r| match r {
            SyntheticRow::Wip(w) => w,
            SyntheticRow::Stash(_) => panic!("not a WIP row"),
        })
        .collect()
}

fn ids(rows: &[SyntheticRow]) -> Vec<&str> {
    rows.iter()
        .map(|r| match r {
            SyntheticRow::Wip(w) => w.id.as_str(),
            SyntheticRow::Stash(s) => s.id.as_str(),
        })
        .collect()
}

#[test]
fn one_row_per_worktree_with_changes_main_first_then_by_path() {
    let b = worktree("/z/wt b");
    let u = worktree("/a/wt ü");
    let mut main = worktree("/repo");
    main.is_main = true;
    main.head = Some(oid_for("H"));
    main.branch = Some(main_ref());
    let (sb, su, sm) = (
        status(vec![entry("x", N, M)]),
        status(vec![entry("y", A, N)]),
        status(vec![entry("z", M, M)]),
    );
    let rows = SyntheticRows::wip(&[wt(&b, Some(&sb)), wt(&u, Some(&su)), wt(&main, Some(&sm))]);
    assert_eq!(ids(&rows), ["wip:/repo", "wip:/a/wt ü", "wip:/z/wt b"]);
    let m = wips(&rows)[0];
    assert!(m.is_main);
    assert_eq!(m.parent, Some(oid_for("H")));
    assert_eq!(m.branch, Some(main_ref()));
    assert_eq!(
        m.counts,
        Some(WipCounts {
            staged: 1,
            unstaged: 1,
            untracked: 0,
            conflicted: 0
        })
    );
    assert_eq!(
        serde_json::to_value(&rows[0]).unwrap()["kind"],
        serde_json::json!("wip")
    );
}

#[test]
fn counts_staged_unstaged_untracked_and_conflicted_entries_ignores_ignored_files() {
    let mut w = worktree("C:\\Users\\dev\\repo");
    w.is_main = true;
    let s = status(vec![
        entry("a", M, N),
        entry("b", N, D),
        entry("c", R, M),
        entry("new file.txt", Q, Q),
        entry("build/out", I, I),
        conflicted(entry("conf", U, U), ConflictKind::BothModified),
        conflicted(entry("conf2", A, A), ConflictKind::BothAdded),
        entry("conf3", D, U),
    ]);
    let rows = SyntheticRows::wip(&[wt(&w, Some(&s))]);
    let row = wips(&rows)[0];
    assert_eq!(
        row.counts,
        Some(WipCounts {
            staged: 2,
            unstaged: 2,
            untracked: 1,
            conflicted: 3
        })
    );
    assert_eq!(row.worktree_path.as_str(), "C:\\Users\\dev\\repo");
}

#[test]
fn a_single_change_of_any_kind_is_enough_for_a_row() {
    let trees = [
        worktree("/only-unstaged"),
        worktree("/only-untracked"),
        worktree("/only-conflicted"),
    ];
    let statuses = [
        status(vec![entry("x", N, M)]),
        status(vec![entry("q", Q, Q)]),
        status(vec![entry("c", U, U)]),
    ];
    let input: Vec<WorktreeStatus<'_>> = trees
        .iter()
        .zip(&statuses)
        .map(|(t, s)| wt(t, Some(s)))
        .collect();
    let rows = SyntheticRows::wip(&input);
    assert_eq!(
        ids(&rows),
        [
            "wip:/only-conflicted",
            "wip:/only-unstaged",
            "wip:/only-untracked"
        ]
    );
}

#[test]
fn skips_clean_worktrees_and_bare_ones_keeps_unknown_status_and_in_progress_operations() {
    let clean = worktree("/clean");
    let ignored = worktree("/ignored-only");
    let mut bare = worktree("/bare");
    bare.is_bare = true;
    let mut unknown = worktree("/unknown");
    unknown.head = Some(oid_for("U"));
    let merging = worktree("/merging");
    let unborn = worktree("/unborn");
    let s_clean = status(Vec::new());
    let s_ignored = status(vec![entry("x", I, I)]);
    let mut s_merging = status(Vec::new());
    s_merging.operation = RepositoryOperationState::Merge {
        heads: vec![oid_for("X")],
    };
    let mut s_unborn = status(vec![entry("a", A, N)]);
    s_unborn.head = HeadState {
        kind: HeadKind::Unborn,
        ref_name: Some(main_ref()),
        oid: None,
    };
    let rows = SyntheticRows::wip(&[
        wt(&clean, Some(&s_clean)),
        wt(&ignored, Some(&s_ignored)),
        wt(&bare, None),
        wt(&unknown, None),
        wt(&merging, Some(&s_merging)),
        wt(&unborn, Some(&s_unborn)),
    ]);
    assert_eq!(ids(&rows), ["wip:/merging", "wip:/unborn", "wip:/unknown"]);
    let w = wips(&rows);
    assert_eq!(w[0].operation, Some(OperationKind::Merge));
    assert_eq!(w[0].counts, Some(WipCounts::default()));
    assert_eq!(w[1].parent, None);
    assert_eq!(w[2].counts, None);
    assert_eq!(w[2].parent, Some(oid_for("U")));
    assert_eq!(SyntheticRows::wip(&[]).len(), 0);
}

#[test]
fn takes_the_parent_from_the_status_head_falling_back_to_the_worktree_head() {
    let mut a = worktree("/a");
    a.head = Some(oid_for("old"));
    let mut b = worktree("/b");
    b.head = Some(oid_for("wt"));
    let sa = status(vec![entry("x", M, N)]);
    let mut sb = status(vec![entry("x", M, N)]);
    sb.head = HeadState {
        kind: HeadKind::Detached,
        ref_name: None,
        oid: None,
    };
    let rows = SyntheticRows::wip(&[wt(&a, Some(&sa)), wt(&b, Some(&sb))]);
    let parents: Vec<_> = wips(&rows).iter().map(|r| r.parent.clone()).collect();
    assert_eq!(parents, [Some(oid_for("H")), Some(oid_for("wt"))]);
}

#[test]
fn maps_stashes_to_rows_off_their_base_commit_newest_first() {
    let rows = SyntheticRows::stashes(&[
        StashRef {
            index: 2,
            oid: oid_for("s2"),
            base_oid: oid_for("b2"),
            index_oid: oid_for("i2"),
            untracked_oid: None,
            message: "two".into(),
            time: 3,
        },
        StashRef {
            index: 0,
            oid: oid_for("s0"),
            base_oid: oid_for("b0"),
            index_oid: oid_for("i0"),
            untracked_oid: Some(oid_for("u0")),
            message: "On main: zero".into(),
            time: 9,
        },
    ]);
    assert_eq!(
        rows,
        [
            SyntheticRow::Stash(StashRow {
                id: format!("stash:{}", oid_for("s0")),
                index: 0,
                oid: oid_for("s0"),
                parent: oid_for("b0"),
                message: "On main: zero".into(),
                time: 9,
            }),
            SyntheticRow::Stash(StashRow {
                id: format!("stash:{}", oid_for("s2")),
                index: 2,
                oid: oid_for("s2"),
                parent: oid_for("b2"),
                message: "two".into(),
                time: 3,
            }),
        ]
    );
    assert_eq!(
        serde_json::to_value(&rows[1]).unwrap(),
        serde_json::json!({
            "kind": "stash", "id": format!("stash:{}", oid_for("s2")), "index": 2,
            "oid": oid_for("s2").as_str(), "parent": oid_for("b2").as_str(),
            "message": "two", "time": 3
        })
    );
    assert_eq!(SyntheticRows::stashes(&[]).len(), 0);
}

#[test]
fn operation_kinds_name_the_ts_strings() {
    let names: Vec<&str> = [
        OperationKind::Merge,
        OperationKind::Rebase,
        OperationKind::CherryPick,
        OperationKind::Revert,
        OperationKind::Bisect,
    ]
    .iter()
    .map(|k| k.as_str())
    .collect();
    assert_eq!(names, ["merge", "rebase", "cherryPick", "revert", "bisect"]);
    assert_eq!(
        serde_json::to_value(OperationKind::CherryPick).unwrap(),
        serde_json::json!("cherryPick")
    );
    assert_eq!(
        OperationKind::of(&RepositoryOperationState::Bisect),
        Some(OperationKind::Bisect)
    );
}
