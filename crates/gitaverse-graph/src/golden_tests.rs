//! ASCII golden renderings of the lane layout (F-001, F-002, F-004, F-011, F-014, F-016). Port of
//! `graph.golden.test.ts`; reads the goldens the TypeScript suite recorded, kept in
//! `tests/golden/graph/*.txt` of this crate.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_domain::{
    HeadKind, HeadState, Ref, RefName, RefObjectType, RepoPath, RepoRelativePath,
    RepositoryOperationState, StashRef, StatusCode, StatusEntry, StatusModes, UntrackedMode,
    WorkingTreeStatus, Worktree,
};
use gitaverse_kernel::CallOptions;

use crate::test_fixtures::{TestCommit, commits_of, frozen_clock, oid_for, store_of};
use crate::{
    Decoration, DecorationProvider, GraphStoreView, LaneLayout, LaneLayoutOptions, RefDecorator,
    RefVisibility, RowLabels, SyntheticRow, SyntheticRows, WorktreeStatus, render_ascii,
};

fn golden(name: &str) -> PathBuf {
    gitaverse_test_support::golden::golden_dir(env!("CARGO_MANIFEST_DIR"), "graph")
        .join(format!("{name}.txt"))
}

fn render(
    commits: &[TestCommit],
    opts: LaneLayoutOptions,
    labels: Option<&RowLabels>,
    synthetic: &[SyntheticRow],
) -> String {
    let store = store_of(commits);
    let mut layout = LaneLayout::new(opts, frozen_clock());
    let rows =
        smol::block_on(layout.extend(&store, 0, store.len(), &CallOptions::default())).unwrap();
    render_ascii(&store, &rows, labels, synthetic).unwrap()
}

fn assert_golden(actual: &str, name: &str) {
    let path = golden(name);
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    assert!(
        actual == expected,
        "golden {name} differs\n--- expected\n{expected}--- actual\n{actual}"
    );
}

fn plain() -> LaneLayoutOptions {
    LaneLayoutOptions::default()
}

fn compact() -> LaneLayoutOptions {
    LaneLayoutOptions {
        compact: true,
        ..LaneLayoutOptions::default()
    }
}

fn pinned(compact: bool, tip: &str) -> LaneLayoutOptions {
    LaneLayoutOptions {
        compact,
        pinned_branch_tip: Some(oid_for(tip)),
        max_lanes: None,
    }
}

fn linear() -> Vec<TestCommit> {
    commits_of("d: c\nc: b\nb: a\na:")
}

fn merge() -> Vec<TestCommit> {
    commits_of("m: c f\nf: e\nc: b\ne: b\nb: a\na:")
}

fn octopus() -> Vec<TestCommit> {
    commits_of("o: a1 b1 c1 d1\nd1: base\nc1: base\nb1: base\na1: base\nbase:")
}

fn criss_cross() -> Vec<TestCommit> {
    commits_of("top: m1 m2\nm2: b a\nm1: a b\nb: root\na: root\nroot:")
}

fn orphan() -> Vec<TestCommit> {
    commits_of("gh2: gh1\nm2: m1\ngh1:\nm1: m0\nm0:")
}

/// A long-lived branch forked early; another branch merged back; main pinned.
fn branchy() -> Vec<TestCommit> {
    commits_of(
        "
        f3: f2
        m4: m3 g2
        g2: g1
        f2: f1
        m3: m2
        g1: m2
        f1: m1
        m2: m1
        m1: m0
        m0:
        ",
    )
}

/// The y line ends (orphan root) while z, right of it, continues: a gap only compact closes.
fn gaps() -> Vec<TestCommit> {
    commits_of("x2: x1\ny2: y1\nz2: z1\ny1:\nx1: x0\nz1: x0\nx0:")
}

fn r(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

fn plain_ref(name: &str, target: &str) -> Ref {
    Ref {
        name: r(name),
        oid: oid_for(target),
        object_type: RefObjectType::Commit,
        peeled: None,
        is_head: false,
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    }
}

#[test]
fn linear_history() {
    assert_golden(&render(&linear(), plain(), None, &[]), "linear");
}

#[test]
fn merge_of_a_feature_branch() {
    assert_golden(&render(&merge(), plain(), None, &[]), "merge");
}

#[test]
fn octopus_merge() {
    assert_golden(&render(&octopus(), plain(), None, &[]), "octopus");
}

#[test]
fn criss_cross_merges() {
    assert_golden(&render(&criss_cross(), plain(), None, &[]), "criss-cross");
}

#[test]
fn orphan_branches_two_roots() {
    assert_golden(&render(&orphan(), plain(), None, &[]), "orphan");
}

#[test]
fn branchy_history_non_compact() {
    assert_golden(&render(&branchy(), plain(), None, &[]), "branchy");
}

#[test]
fn branchy_history_compact() {
    assert_golden(&render(&branchy(), compact(), None, &[]), "branchy-compact");
}

#[test]
fn branchy_history_with_the_g_branch_pinned_left() {
    assert_golden(
        &render(&branchy(), pinned(false, "g2"), None, &[]),
        "branchy-pinned",
    );
}

#[test]
fn pinned_and_compact_together() {
    assert_golden(
        &render(&gaps(), pinned(true, "z2"), None, &[]),
        "branchy-pinned-compact",
    );
}

#[test]
fn a_gap_left_by_a_finished_line_non_compact() {
    assert_golden(&render(&gaps(), plain(), None, &[]), "gaps");
}

#[test]
fn a_gap_left_by_a_finished_line_compact() {
    assert_golden(&render(&gaps(), compact(), None, &[]), "gaps-compact");
}

#[test]
fn orphan_branches_compact() {
    assert_golden(&render(&orphan(), compact(), None, &[]), "orphan-compact");
}

#[test]
fn partial_load_lines_to_parents_that_are_not_loaded() {
    assert_golden(&render(&merge()[..3], plain(), None, &[]), "partial");
}

struct FeaturePr;

impl DecorationProvider for FeaturePr {
    fn decorations_for(&self, x: &Ref) -> Vec<Decoration> {
        if x.name == "refs/heads/feature" {
            vec![Decoration::new("pr").with_text("#42")]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn ref_labels_with_grouping_and_decorations() {
    let mut main = plain_ref("refs/heads/main", "m");
    main.is_head = true;
    main.upstream = Some(r("refs/remotes/origin/main"));
    let mut v1 = plain_ref("refs/tags/v1.0", "b");
    v1.object_type = RefObjectType::Tag;
    v1.oid = oid_for("tag-object");
    v1.peeled = Some(oid_for("b"));
    let refs = vec![
        main,
        plain_ref("refs/remotes/origin/main", "m"),
        plain_ref("refs/heads/feature", "f"),
        plain_ref("refs/remotes/origin/feature", "e"),
        v1,
        plain_ref("refs/tags/v0.9", "a"),
    ];
    let head = HeadState {
        kind: HeadKind::Branch,
        ref_name: Some(r("refs/heads/main")),
        oid: Some(oid_for("m")),
    };
    let decorator = RefDecorator::new(vec![Arc::new(FeaturePr)]);
    let labels = decorator.decorate(&refs, &head, &RefVisibility::all());
    assert_golden(&render(&merge(), plain(), Some(&labels), &[]), "labels");
}

fn status_entry(path: &str, code: StatusCode, head_mode: &str) -> StatusEntry {
    StatusEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        orig_path: None,
        index: code,
        worktree: code,
        submodule: None,
        modes: StatusModes {
            head: head_mode.into(),
            index: head_mode.into(),
            worktree: "100644".into(),
        },
        conflict: None,
        path_lossy: false,
    }
}

#[test]
fn wip_rows_per_worktree_and_stash_rows() {
    let status = WorkingTreeStatus {
        head: HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(r("refs/heads/main")),
            oid: Some(oid_for("m")),
        },
        upstream: None,
        entries: vec![
            status_entry("a.txt", StatusCode::Modified, "100644"),
            status_entry("new file.txt", StatusCode::Untracked, "000000"),
        ],
        stash_count: None,
        operation: RepositoryOperationState::None,
        untracked_mode: UntrackedMode::Normal,
        truncated: false,
    };
    let main = Worktree {
        path: RepoPath::parse("/repo").unwrap(),
        head: Some(oid_for("m")),
        branch: Some(r("refs/heads/main")),
        is_bare: false,
        is_detached: false,
        locked: None,
        prunable: None,
        is_main: true,
    };
    let feature = Worktree {
        path: RepoPath::parse("/repo-wt/feature work").unwrap(),
        head: Some(oid_for("f")),
        branch: Some(r("refs/heads/feature")),
        is_main: false,
        ..main.clone()
    };
    let wip = SyntheticRows::wip(&[
        WorktreeStatus {
            worktree: &main,
            status: Some(&status),
        },
        WorktreeStatus {
            worktree: &feature,
            status: None,
        },
    ]);
    let stash = |index: u32, oid: &str, base: &str, message: &str, time: i64| StashRef {
        index,
        oid: oid_for(oid),
        base_oid: oid_for(base),
        index_oid: oid_for(&format!("{oid}i")),
        untracked_oid: None,
        message: message.into(),
        time,
    };
    let stashes = SyntheticRows::stashes(&[
        stash(1, "s1", "b", "On main: older", 1),
        stash(0, "s0", "c", "WIP on main: c", 2),
        stash(2, "s2", "not-loaded", "On old: ancient", 0),
    ]);
    let synthetic: Vec<SyntheticRow> = wip.into_iter().chain(stashes).collect();
    assert_golden(
        &render(&merge(), plain(), None, &synthetic),
        "wip-and-stash",
    );
}
