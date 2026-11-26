#![allow(
    clippy::assert_is_empty,
    clippy::unnecessary_wraps,
    reason = "tests: expected names read as `Some(...)`, emptiness as a plain assertion"
)]

use super::*;
use crate::demo;

fn name(subject: &str) -> Option<(String, Option<u64>)> {
    merged_branch_name(subject).map(|m| (m.name.unwrap_or_default(), m.pr))
}

fn plain(branch: &str) -> Option<(String, Option<u64>)> {
    Some((branch.to_owned(), None))
}

fn pr(branch: &str, n: u64) -> Option<(String, Option<u64>)> {
    Some((branch.to_owned(), Some(n)))
}

fn label(subject: &str) -> Option<String> {
    merged_branch_name(subject).map(|m| m.label())
}

fn labels(subject: &str) -> Vec<String> {
    merged_names(subject)
        .iter()
        .map(MergedName::label)
        .collect()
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
    assert_eq!(name("Merge remote branch 'origin/x'"), plain("x"));
    assert_eq!(
        labels("Merge branches 'a', 'b' and 'c' into main"),
        ["a", "b", "c"]
    );
    assert_eq!(labels("Merge branches 'a', 'b', and 'c'"), ["a", "b", "c"]);
    assert_eq!(
        labels("Merge remote-tracking branches 'origin/a' and 'origin/b'"),
        ["a", "b"]
    );
    let tag = merged_branch_name("Merge tag 'v1.2' into main");
    assert_eq!(
        tag.as_ref().map(|m| (m.kind, m.name.as_deref())),
        Some((MergedRef::Tag, Some("v1.2")))
    );
    assert_eq!(
        label("Merge tag 'v1.2' into main").as_deref(),
        Some("tag v1.2")
    );
}

#[test]
fn hosting_merge_messages_name_their_branch_and_pull_request() {
    // GitHub.
    assert_eq!(
        name("Merge pull request #42 from acme/feature/oauth-login"),
        pr("feature/oauth-login", 42)
    );
    assert_eq!(
        name("Merge pull request #43 from acme:feature/x"),
        pr("feature/x", 43)
    );
    // GitLab.
    assert_eq!(
        name("Merge branch 'feature/z' into 'main'"),
        plain("feature/z")
    );
    // Bitbucket Cloud.
    assert_eq!(
        name("Merged in bugfix/crash (pull request #7)"),
        pr("bugfix/crash", 7)
    );
    // Bitbucket Server / Data Center.
    assert_eq!(
        name("Merge pull request #12 in PROJ/repo from feature/x to main"),
        pr("feature/x", 12)
    );
    assert_eq!(
        name("Merge pull request #13 in PROJ/repo from ~USER/repo:feature/y to main"),
        pr("feature/y", 13)
    );
    // Gitea / Forgejo.
    assert_eq!(
        name("Merge pull request 'Add dark mode' (#7) from feature/gitea into main"),
        pr("feature/gitea", 7)
    );
    assert_eq!(
        name("Merge pull request 'Fix' (#8) from owner:feature/x into main"),
        pr("feature/x", 8)
    );
    // A title with apostrophes ends at the last `' (#`.
    assert_eq!(
        name("Merge pull request 'Don't crash' (#7) from fix/crash into main"),
        pr("fix/crash", 7)
    );
    assert_eq!(
        name("Merge pull request 'It's the 'new' (#2) look' (#9) from owner:ui/look into main"),
        pr("ui/look", 9)
    );
    // Azure DevOps.
    let azure = merged_branch_name("Merged PR 45: Add Azure pipeline");
    assert_eq!(
        azure
            .as_ref()
            .map(|m| (m.name.clone(), m.pr, m.title.as_deref())),
        Some((None, Some(45), Some("Add Azure pipeline")))
    );
    assert_eq!(
        label("Merged PR 45: Add Azure pipeline").as_deref(),
        Some("#45 Add Azure pipeline")
    );
    // Gerrit.
    assert_eq!(label("Merge \"Add x\"").as_deref(), Some("\"Add x\""));
}

#[test]
fn a_squash_style_suffix_gives_the_pull_request() {
    assert_eq!(label("Add login (#123)").as_deref(), Some("#123 Add login"));
    assert_eq!(label("Merge branch 'x' (#12)").as_deref(), Some("#12 x"));
    // A pull request number already read is kept.
    assert_eq!(
        label("Merge pull request #4 from a/b (#9)").as_deref(),
        Some("#4 b")
    );
    assert_eq!(label("Add login (#12a)"), None);
}

#[test]
fn hand_written_merge_subjects_name_a_single_token() {
    assert_eq!(name("Merge feature/x into main"), plain("feature/x"));
    assert_eq!(name("Merge feature/x"), plain("feature/x"));
    assert_eq!(name("Merge the parser work"), None);
    assert_eq!(name("Merge commit 'abc'"), None);
    assert_eq!(name("Merge branch"), None);
}

#[test]
fn other_subjects_name_no_branch() {
    for s in [
        "",
        "Merge",
        "Merge branch ''",
        "Merge branch 'unterminated",
        "Merge branch feature/x",
        "Merge pull request from acme/x",
        "Merge pull request #12",
        "Merged in x",
        "Merged in x (pull request #)",
        "Merged PR x: y",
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
fn an_octopus_parent_takes_its_own_name_and_falls_back_to_the_first() {
    let s = "Merge branches 'a' and 'b'";
    let at = |p| merged_name_for_parent(s, p).map(|m| m.label());
    assert_eq!(at(1).as_deref(), Some("a"));
    assert_eq!(at(2).as_deref(), Some("b"));
    assert_eq!(at(3).as_deref(), Some("a"));
    assert_eq!(merged_name_for_parent("Fix", 1), None);
}

#[test]
fn labels_show_the_pull_request_first_and_fall_back() {
    assert_eq!(
        label("Merge pull request #42 from acme/feature/x").as_deref(),
        Some("#42 feature/x")
    );
    assert_eq!(
        label("Merged in y (pull request #3)").as_deref(),
        Some("#3 y")
    );
    assert_eq!(label("Merge branch 'z' into main").as_deref(), Some("z"));
    assert_eq!(label("Merge tag 'v1.2'").as_deref(), Some("tag v1.2"));
    assert_eq!(
        label("Merged PR 45: Add Azure pipeline").as_deref(),
        Some("#45 Add Azure pipeline")
    );
    let bare = MergedName {
        name: None,
        kind: MergedRef::Branch,
        pr: Some(45),
        title: None,
    };
    assert_eq!(bare.label(), "#45");
    assert_eq!(label("Integrate the parser"), None);
}

#[test]
fn stash_messages_name_their_branch() {
    assert_eq!(
        stash_branch("WIP on feature/x: 1a2b3c4 msg"),
        Some("feature/x")
    );
    assert_eq!(stash_branch("On x: try this"), Some("x"));
    assert_eq!(stash_branch("WIP on (no branch): 1a2b3c4 msg"), None);
    assert_eq!(stash_branch("something else"), None);
}

#[test]
fn shared_names_are_summarised() {
    let n = |v: &[&str]| summarise_names(&v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    assert_eq!(n(&[]), "");
    assert_eq!(n(&["a"]), "a");
    assert_eq!(n(&["a", "b"]), "a, b");
    assert_eq!(n(&["a", "b", "c", "d"]), "a, b +2");
}

fn fold(n: usize) -> Fold {
    Fold {
        merge: "m".to_owned(),
        name: "feature/x".to_owned(),
        named: true,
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
        Commit {
            tags: vec!["v1".to_owned()],
            ..c("t7", 7, 2, &["m6"], "tagged")
        },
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
    name_merged_lanes(&commits, &mut lanes, &ChainHints::default());
    assert_eq!(lanes[0].name, "main");
    assert_eq!(lanes[0].note, None);
    assert_eq!(lanes[1].name, "feature/a, #9 fix/b");
    assert_eq!(lanes[1].names, ["feature/a", "#9 fix/b"]);
    assert_eq!(lanes[1].note.as_deref(), Some("merged · 2 branches"));
    // Each name with its own chain's newest commit, and each commit with its chain's name.
    assert_eq!(lanes[1].tips, ["a2", "b5"]);
    let chain = |id: &str| lanes[1].chain_of.get(id).copied();
    assert_eq!(
        ["a1", "a2", "b4", "b5", "m3"].map(chain),
        [Some(0), Some(0), Some(1), Some(1), None]
    );
    // The history's leftover is kept by a tag.
    assert_eq!(lanes[2].name, "tag v1");
    assert_eq!(lanes[2].note.as_deref(), Some("tagged, not on a branch"));
    // A row of one name keeps its tip but needs no per-commit names.
    assert_eq!(lanes[2].tips, ["t7"]);
    assert!(lanes[2].chain_of.is_empty());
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
    name_merged_lanes(&commits, &mut lanes, &ChainHints::default());
    assert_eq!(lanes[1].name, "b0, b1 +2");
    assert_eq!(lanes[1].names, ["b0", "b1", "b2", "b3"]);
}

/// main with one merge of `merged` (two commits) and a leftover chain `loose`.
fn unnamed_history(subject: &str) -> (Vec<Commit>, Vec<Lane>) {
    let merge = "2e0d2041111111111111111111111111111111aa";
    let commits = vec![
        c("m0", 0, 0, &[], "init"),
        c("x1", 1, 1, &["m0"], "x one"),
        c("x2", 2, 1, &["x1"], "x two"),
        c(merge, 3, 0, &["m0", "x2"], subject),
        c(
            "a10148a222222222222222222222222222222222",
            4,
            2,
            &["m0"],
            "loose",
        ),
    ];
    let lanes = vec![
        lane("main", LaneKind::Local),
        lane("merged branches", LaneKind::Merged),
        lane("merged branches 2", LaneKind::Merged),
    ];
    (commits, lanes)
}

#[test]
fn an_unknown_merge_is_named_after_its_target() {
    let (commits, lanes) = unnamed_history("Integrate the parser work");
    let mut shown = lanes.clone();
    name_merged_lanes(&commits, &mut shown, &ChainHints::default());
    assert_eq!(shown[1].name, "merged into main · 2e0d204");
    assert_eq!(shown[1].note.as_deref(), Some("merged"));
    let (mut commits, mut lanes) = (commits, lanes);
    let folded = fold_merged(&mut commits, &mut lanes);
    let f = &folded.folds[0];
    assert_eq!(f.name, "merged into main");
    assert!(!f.named);
    assert_eq!(chip_label(f, None), "merged into main · 2 commits");
    assert_eq!(
        fold_a11y(f),
        "merged into main, branch name unknown, 2 commits"
    );
}

#[test]
fn work_no_ref_names_is_not_on_a_branch() {
    let (commits, mut lanes) = unnamed_history("Merge branch 'x'");
    // On one row with the merged work, the second line counts both.
    let mut shared = lanes.clone();
    let mut on_one_row = commits.clone();
    on_one_row[4].lane = 1;
    name_merged_lanes(&on_one_row, &mut shared, &ChainHints::default());
    assert_eq!(shared[1].names, ["x", "not on a branch · a10148a"]);
    assert_eq!(
        shared[1].note.as_deref(),
        Some("1 merged · 1 not on a branch")
    );
    name_merged_lanes(&commits, &mut lanes, &ChainHints::default());
    assert_eq!(lanes[1].name, "x");
    assert_eq!(lanes[2].name, "not on a branch · a10148a");
    assert_eq!(lanes[2].note.as_deref(), Some("not on a branch"));
}

#[test]
fn a_stash_names_the_work_it_keeps() {
    let (commits, mut lanes) = unnamed_history("Merge branch 'x'");
    let hints = ChainHints {
        stash_branches: [("a10148a222222222222222222222222222222222", "feature/x")]
            .into_iter()
            .collect(),
    };
    name_merged_lanes(&commits, &mut lanes, &hints);
    assert_eq!(lanes[2].name, "feature/x");
    assert_eq!(lanes[2].note.as_deref(), Some("kept by a stash"));
}

#[test]
fn an_octopus_merge_names_each_chain_by_its_parent() {
    let commits = vec![
        c("m0", 0, 0, &[], "init"),
        c("a1", 1, 1, &["m0"], "a one"),
        c("b2", 2, 2, &["m0"], "b one"),
        c(
            "m3",
            3,
            0,
            &["m0", "a1", "b2"],
            "Merge branches 'a' and 'b'",
        ),
    ];
    let lanes = vec![
        lane("main", LaneKind::Local),
        lane("merged branches", LaneKind::Merged),
        lane("merged branches 2", LaneKind::Merged),
    ];
    let mut shown = lanes.clone();
    name_merged_lanes(&commits, &mut shown, &ChainHints::default());
    assert_eq!(shown[1].name, "a");
    assert_eq!(shown[2].name, "b");
    let (mut commits, mut lanes) = (commits, lanes);
    let folded = fold_merged(&mut commits, &mut lanes);
    assert_eq!(folded.folds.len(), 1);
    assert_eq!(folded.folds[0].name, "a, b");
    assert!(folded.folds[0].named);
}

#[test]
fn no_label_says_deleted_branch() {
    let histories = [
        history(),
        unnamed_history("Integrate the parser work"),
        unnamed_history("Merge branch 'x'"),
        unnamed_history("Merged PR 45: Add Azure pipeline"),
        unnamed_history("Merge pull request 'T' (#7) from x into main"),
    ];
    for (commits, lanes) in histories {
        let mut shown = lanes.clone();
        name_merged_lanes(&commits, &mut shown, &ChainHints::default());
        for l in &shown {
            assert!(!l.name.contains("deleted"), "{}", l.name);
            assert!(l.names.iter().all(|n| !n.contains("deleted")));
            assert!(!l.note.clone().unwrap_or_default().contains("deleted"));
        }
        let (mut commits, mut lanes) = (commits, lanes);
        for f in fold_merged(&mut commits, &mut lanes).folds {
            assert!(!f.name.contains("deleted"));
            assert!(!chip_label(&f, None).contains("deleted"));
            assert!(!fold_a11y(&f).contains("deleted"));
            assert!(!f.name.contains("merged branch"));
        }
    }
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
