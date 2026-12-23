use std::collections::HashSet;

use gitaverse_ui_model::graph::head_of;
use gitaverse_ui_model::initial_state;

use super::*;

fn demo() -> Vec<Commit> {
    initial_state(false).commits.into_vec()
}

/// A linear history of `n` commits over `lanes` lanes, with a merge every 50 commits that
/// reaches back up to 900 commits (long lines).
pub(crate) fn synthetic(n: usize, lanes: usize) -> Vec<Commit> {
    let mut out: Vec<Commit> = Vec::with_capacity(n);
    for i in 0..n {
        let lane = i % lanes;
        let mut parents = Vec::new();
        if i >= lanes {
            parents.push(format!("s{}", i - lanes));
        }
        if i % 50 == 49 && i > 900 {
            parents.push(format!("s{}", i - 900 + (i % 7)));
        }
        out.push(Commit {
            id: format!("s{i}"),
            lane,
            parents,
            msg: format!("Commit {i}"),
            author: "ana".to_owned(),
            seq: u32::try_from(i).unwrap(),
            ts: 1_700_000_000_000 + i64::try_from(i).unwrap() * 3_600_000,
            ..Commit::default()
        });
    }
    out
}

#[test]
fn the_lineage_is_everything_before_and_after_a_commit() {
    let commits = demo();
    let index = GraphIndex::new(&commits, &[]);
    let lineage = |id: &str| -> HashSet<String> {
        let mask = index.lineage(index.position(id).unwrap());
        commits
            .iter()
            .zip(mask)
            .filter(|(_, inside)| *inside)
            .map(|(c, _)| c.id.clone())
            .collect()
    };
    let l = lineage("c6");
    for id in ["c0", "c5", "c6", "c22", "c13"] {
        assert!(l.contains(id), "{id}");
    }
    // c7 (minimap) branches off c6 but is neither an ancestor nor a descendant of c9 (oauth).
    let oauth = lineage("c9");
    assert!(oauth.contains("c25") && oauth.contains("c5"));
    assert!(!oauth.contains("c7"));
    // Whoever is in the lineage of a commit has that commit in its own.
    for c in &commits {
        for other in lineage(&c.id) {
            assert!(lineage(&other).contains(&c.id), "{} and {other}", c.id);
        }
    }
    assert!(!index.lineage(commits.len()).contains(&true));
}

#[test]
fn the_newest_commit_of_a_lane_is_the_last_one_in_time() {
    let commits = demo();
    let index = GraphIndex::new(&commits, &[]);
    for lane in 0..9 {
        assert_eq!(
            index.newest_of(lane).map(|pos| &commits[pos]),
            head_of(&commits, lane)
        );
    }
}

#[test]
fn a_fold_is_found_at_its_merge() {
    let s = initial_state(false);
    let index = GraphIndex::new(&s.commits, &s.folds);
    for (k, f) in s.folds.iter().enumerate() {
        let pos = index.position(&f.merge).unwrap();
        assert_eq!(index.fold_at(pos), Some(k));
    }
    assert_eq!(index.position("nope"), None);
}
