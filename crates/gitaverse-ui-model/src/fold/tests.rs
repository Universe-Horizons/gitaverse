#![allow(
    clippy::assert_is_empty,
    clippy::unnecessary_wraps,
    reason = "tests: expected names read as `Some(...)`, emptiness as a plain assertion"
)]

use super::*;
use crate::demo;

fn name(subject: &str) -> Option<(String, Option<u64>)> {
    merged_branch_name(subject).map(|m| (m.branch, m.pr))
}

fn plain(branch: &str) -> Option<(String, Option<u64>)> {
    Some((branch.to_owned(), None))
}

#[test]
fn git_merge_messages_name_their_branch() {
    assert_eq!(name("Merge branch 'feature/x'"), plain("feature/x"));
    assert_eq!(
        name("Merge branch 'feature/x' into main"),
        plain("feature/x")
    );
    assert_eq!(
        name("Merge branch 'fix/eol' of https://github.com/acme/app"),
        plain("fix/eol")
    );
    assert_eq!(
        name("Merge branch 'fix/eol' of github.com:acme/app into develop"),
        plain("fix/eol")
    );
    assert_eq!(
        name("Merge remote-tracking branch 'origin/feature/y'"),
        plain("feature/y")
    );
    assert_eq!(
        name("Merge remote-tracking branch 'origin/hotfix' into main"),
        plain("hotfix")
    );
}

#[test]
fn hosting_merge_messages_name_their_branch_and_pull_request() {
    assert_eq!(
        name("Merge pull request #42 from acme/feature/oauth-login"),
        Some(("feature/oauth-login".to_owned(), Some(42)))
    );
    assert_eq!(
        name("Merge branch 'feature/z' into 'main'"),
        plain("feature/z")
    );
    assert_eq!(
        name("Merged in bugfix/crash (pull request #7)"),
        Some(("bugfix/crash".to_owned(), Some(7)))
    );
}

#[test]
fn other_subjects_name_no_branch() {
    for s in [
        "",
        "Merge",
        "Merge branch ''",
        "Merge branch 'unterminated",
        "Merge branch feature/x",
        "Merge tag 'v1.0'",
        "Merge pull request from acme/x",
        "Merge pull request #12",
        "Merged in x",
        "Merged in x (pull request #)",
        "Fix the build",
        "merge branch 'lower-case'",
    ] {
        assert_eq!(merged_branch_name(s), None, "{s:?}");
    }
}

#[test]
fn only_the_first_line_is_read() {
    assert_eq!(name("Merge branch 'a'\n\nMerge branch 'b'"), plain("a"));
}

#[test]
fn labels_show_the_pull_request_first_and_fall_back() {
    assert_eq!(
        merged_label("Merge pull request #42 from acme/feature/x"),
        "#42 feature/x"
    );
    assert_eq!(merged_label("Merged in y (pull request #3)"), "#3 y");
    assert_eq!(merged_label("Merge branch 'z' into main"), "z");
    assert_eq!(merged_label("Integrate the parser"), UNKNOWN_MERGED);
}

fn fold(n: usize) -> Fold {
    Fold {
        merge: "m".to_owned(),
        name: "feature/x".to_owned(),
        commits: (0..n)
            .map(|i| Commit {
                id: format!("f{i}"),
                ..Commit::default()
            })
            .collect(),
    }
}

#[test]
fn the_chip_counts_commits_and_shows_sizes_when_known() {
    assert_eq!(chip_label(&fold(1), None), "feature/x · 1 commit");
    let churn = Churn {
        add: 1900,
        del: 14,
        files: 3,
    };
    assert_eq!(
        chip_label(&fold(3), Some(churn)),
        "feature/x · 3 commits · +1.9k −14"
    );
    assert_eq!(fold_a11y(&fold(3)), "merged feature/x, 3 commits");
}

#[test]
fn a_folded_commit_is_merged_into_its_merges_lane_and_commit() {
    let merge = "1a2b3c4d5e6f1a2b3c4d5e6f1a2b3c4d5e6f1a2b";
    assert_eq!(
        merged_into_label(merge, "main"),
        "Merged into main · 1a2b3c4"
    );
    assert_eq!(merged_into_label(merge, ""), "Merged into 1a2b3c4");
}

#[test]
fn the_size_is_the_merges_or_the_sum_of_known_sizes() {
    let one = Churn {
        add: 2,
        del: 1,
        files: 1,
    };
    let merge = Churn {
        add: 9,
        del: 9,
        files: 9,
    };
    let f = fold(3);
    assert_eq!(fold_churn(&f, Some(merge), |_| None), Some(merge));
    assert_eq!(
        fold_churn(&f, None, |_| Some(one)),
        Some(Churn {
            add: 6,
            del: 3,
            files: 3
        })
    );
    assert_eq!(
        fold_churn(&f, None, |c| (c.id != "f1").then_some(one)),
        None
    );
}

/// A commit at column `col` on lane `lane`.
fn c(id: &str, col: u32, lane: usize, parents: &[&str], msg: &str) -> Commit {
    Commit {
        id: id.to_owned(),
        lane,
        col,
        parents: parents.iter().map(|p| (*p).to_owned()).collect(),
        msg: msg.to_owned(),
        ts: i64::from(col) * 1000,
        ..Commit::default()
    }
}

fn lane(name: &str, kind: LaneKind) -> Lane {
    Lane {
        name: name.to_owned(),
        kind: Some(kind),
        ..Lane::default()
    }
}

/// main (lane 0) with two merges of deleted branches and a tagged leftover:
///
/// ```text
/// lane 0  m0 ─────────── m3 ──────────── m6 ── m8
/// lane 1      a1 ─ a2 ─╯   b4 ─ b5 ─╯        t7 (tag only)
/// ```
fn history() -> (Vec<Commit>, Vec<Lane>) {
    let commits = vec![
        c("m0", 0, 0, &[], "init"),
        c("a1", 1, 1, &["m0"], "a one"),
        c("a2", 2, 1, &["a1"], "a two"),
        c("m3", 3, 0, &["m0", "a2"], "Merge branch 'feature/a'"),
        c("b4", 4, 1, &["m3"], "b one"),
        c("b5", 5, 1, &["b4"], "b two"),
        c(
            "m6",
            6,
            0,
            &["m3", "b5"],
            "Merge pull request #9 from me/fix/b",
        ),
        c("t7", 7, 2, &["m6"], "tagged"),
        c("m8", 8, 0, &["m6"], "after"),
    ];
    let lanes = vec![
        lane("main", LaneKind::Local),
        lane("merged branches", LaneKind::Merged),
        lane("merged branches 2", LaneKind::Merged),
    ];
    (commits, lanes)
}

fn ids(commits: &[Commit]) -> Vec<&str> {
    commits.iter().map(|c| c.id.as_str()).collect()
}

#[test]
fn folding_removes_merged_chains_and_compacts_the_columns() {
    let (mut commits, mut lanes) = history();
    let folded = fold_merged(&mut commits, &mut lanes);
    assert_eq!(ids(&commits), ["m0", "m3", "m6", "t7", "m8"]);
    assert_eq!(
        commits.iter().map(|c| c.col).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
    // The lane of the folded chains is gone; the tag-only chain keeps its lane, moved up.
    assert_eq!(folded.lane_map, [Some(0), None, Some(1)]);
    assert_eq!(lanes.len(), 2);
    assert_eq!(commits[3].lane, 1);
    assert_eq!(folded.folds.len(), 2);
    let a = &folded.folds[0];
    assert_eq!(a.merge, "m3");
    assert_eq!(a.name, "feature/a");
    assert_eq!(ids(&a.commits), ["a2", "a1"]);
    assert!(a.commits.iter().all(|c| c.col == 1 && c.lane == 0));
    let b = &folded.folds[1];
    assert_eq!((b.merge.as_str(), b.name.as_str()), ("m6", "#9 fix/b"));
    assert_eq!(ids(&b.commits), ["b5", "b4"]);
    assert!(b.commits.iter().all(|c| c.col == 2));
}

#[test]
fn a_history_without_merged_lanes_is_left_alone() {
    let (mut commits, mut lanes) = history();
    for l in &mut lanes {
        l.kind = Some(LaneKind::Local);
    }
    let before = commits.clone();
    let folded = fold_merged(&mut commits, &mut lanes);
    assert!(folded.folds.is_empty());
    assert_eq!(folded.lane_map, [Some(0), Some(1), Some(2)]);
    assert_eq!(commits, before);
}

#[test]
fn a_branch_merged_into_a_deleted_branch_folds_into_the_outer_merge() {
    // x1 ─ x2 (merged into y by y3), y3 merged into main by m4; both deleted.
    let commits = vec![
        c("m0", 0, 0, &[], "init"),
        c("x1", 1, 1, &["m0"], "x one"),
        c("y2", 2, 1, &["m0"], "y one"),
        c("y3", 3, 1, &["y2", "x1"], "Merge branch 'x' into y"),
        c("m4", 4, 0, &["m0", "y3"], "Merge branch 'y'"),
    ];
    let (mut commits, mut lanes) = (
        commits,
        vec![
            lane("main", LaneKind::Local),
            lane("merged", LaneKind::Merged),
        ],
    );
    let folded = fold_merged(&mut commits, &mut lanes);
    assert_eq!(ids(&commits), ["m0", "m4"]);
    assert_eq!(folded.folds.len(), 1);
    assert_eq!(folded.folds[0].name, "y");
    assert_eq!(ids(&folded.folds[0].commits), ["y3", "y2", "x1"]);
}

#[test]
fn shown_merged_lanes_are_named_after_their_branches() {
    let (commits, mut lanes) = history();
    name_merged_lanes(&commits, &mut lanes);
    assert_eq!(lanes[0].name, "main");
    assert_eq!(lanes[1].name, "feature/a, #9 fix/b");
    assert_eq!(lanes[2].name, DELETED_BRANCH);
}

#[test]
fn many_branches_on_one_lane_are_summarised() {
    let mut commits = vec![c("m0", 0, 0, &[], "init")];
    for k in 0..4_u32 {
        let base = 1 + k * 2;
        let (f, m) = (format!("f{k}"), format!("m{}", base + 1));
        let prev = if k == 0 {
            "m0".to_owned()
        } else {
            format!("m{}", base - 1)
        };
        commits.push(c(&f, base, 1, &[&prev], "work"));
        commits.push(c(
            &m,
            base + 1,
            0,
            &[&prev, &f],
            &format!("Merge branch 'b{k}'"),
        ));
    }
    let mut lanes = vec![
        lane("main", LaneKind::Local),
        lane("merged", LaneKind::Merged),
    ];
    name_merged_lanes(&commits, &mut lanes);
    assert_eq!(lanes[1].name, "b0, b1 +2");
}

#[test]
fn the_demo_unfolds_and_folds_back_to_the_same_history() {
    let (commits, lanes) = (demo::make_commits(), demo::lanes());
    let folds = demo::folds();
    let (mut all, mut all_lanes) = unfold_merged(&commits, &lanes, &folds);
    assert_eq!(all.len(), commits.len() + 3);
    assert_eq!(all_lanes.len(), lanes.len() + 1);
    let merged = all_lanes.last().map(|l| (l.name.clone(), l.kind));
    assert_eq!(
        merged,
        Some(("feature/word-diff".to_owned(), Some(LaneKind::Merged)))
    );
    // In time order between c8 and the merge c11.
    let at = |id: &str| all.iter().position(|c| c.id == id).unwrap_or(usize::MAX);
    assert!(at("c8") < at("w1") && at("w1") < at("w2") && at("w3") < at("c11"));
    let folded = fold_merged(&mut all, &mut all_lanes);
    assert_eq!(all, commits);
    assert_eq!(all_lanes, lanes);
    assert_eq!(folded.folds, folds);
}
