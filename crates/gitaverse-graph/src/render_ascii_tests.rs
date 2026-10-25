//! Port of `render-ascii.test.ts`.

use gitaverse_domain::{RefName, RepoPath};

use super::*;
use crate::ref_decorator::Decoration;
use crate::synthetic_rows::{StashRow, WipCounts};
use crate::test_fixtures::{commits_of, frozen_clock, oid_for, store_of};
use crate::{
    CommitGraphStore, LaneLayout, LaneLayoutOptions, OperationKind, OwnedLaneRows, RowLabels,
};
use gitaverse_kernel::CallOptions;

fn setup(spec: &str) -> (CommitGraphStore, OwnedLaneRows) {
    let store = store_of(&commits_of(spec));
    let mut layout = LaneLayout::new(LaneLayoutOptions::default(), frozen_clock());
    let rows = smol::block_on(layout.extend(&store, 0, store.len(), &CallOptions::default()))
        .unwrap()
        .to_owned_rows();
    (store, rows)
}

fn is_short_oid(s: &str) -> bool {
    s.len() == 7
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[test]
fn renders_an_empty_graph_as_a_single_newline() {
    let (store, rows) = setup("");
    assert_eq!(
        render_ascii(&store, &rows.as_rows(), None, &[]).unwrap(),
        "\n"
    );
}

#[test]
fn renders_a_detached_head_plain_badges_and_only_the_laid_out_rows() {
    let (store, owned) = setup("b: a\na:");
    let rows = owned.as_rows();
    let mut labels = RowLabels::new();
    labels.insert(
        oid_for("b"),
        vec![
            RowLabel {
                kind: RowLabelKind::Head,
                ref_name: None,
                name: "HEAD".into(),
                is_head: true,
                grouped: Vec::new(),
                decorations: vec![Decoration::new("ci")],
            },
            RowLabel {
                kind: RowLabelKind::RemoteBranch,
                ref_name: Some(RefName::parse("refs/remotes/origin/x").unwrap()),
                name: "origin/x".into(),
                is_head: false,
                grouped: Vec::new(),
                decorations: Vec::new(),
            },
        ],
    );
    let out = render_ascii(&store, &rows, Some(&labels), &[]).unwrap();
    let first = out.lines().next().unwrap();
    let rest = first.strip_prefix("*  ").unwrap();
    assert!(is_short_oid(&rest[..7]));
    assert_eq!(&rest[7..], " b (HEAD [ci], origin/x)");
    // Rows beyond the layout are not drawn; their lines continue (":").
    let first_only = LaneRows {
        lane: &rows.lane[..1],
        color: &rows.color[..1],
        ..rows
    };
    let text = render_ascii(&store, &first_only, None, &[]).unwrap();
    let lines: Vec<&str> = text.trim_end().lines().collect();
    assert_eq!(lines.len(), 3);
    let only = lines[0].strip_prefix("*  ").unwrap();
    assert!(is_short_oid(&only[..7]));
    assert_eq!(&only[7..], " b");
    assert_eq!(&lines[1..], ["|", ":"]);
}

#[test]
fn draws_wip_rows_without_a_loaded_parent_operations_and_two_stashes_on_one_commit() {
    let (store, owned) = setup("b: a\na:");
    let synthetic = vec![
        SyntheticRow::Wip(WipRow {
            id: "wip:/w".into(),
            worktree_path: RepoPath::parse("/w").unwrap(),
            is_main: false,
            parent: None,
            branch: None,
            counts: Some(WipCounts {
                staged: 0,
                unstaged: 0,
                untracked: 0,
                conflicted: 2,
            }),
            operation: Some(OperationKind::Rebase),
        }),
        SyntheticRow::Wip(WipRow {
            id: "wip:/v".into(),
            worktree_path: RepoPath::parse("/v").unwrap(),
            is_main: false,
            parent: Some(oid_for("elsewhere")),
            branch: None,
            counts: None,
            operation: None,
        }),
        SyntheticRow::Stash(StashRow {
            id: "s0".into(),
            index: 0,
            oid: oid_for("s0"),
            parent: oid_for("a"),
            message: "one".into(),
            time: 0,
        }),
        SyntheticRow::Stash(StashRow {
            id: "s1".into(),
            index: 1,
            oid: oid_for("s1"),
            parent: oid_for("a"),
            message: "two".into(),
            time: 0,
        }),
    ];
    let text = render_ascii(&store, &owned.as_rows(), None, &synthetic).unwrap();
    let lines: Vec<&str> = text.trim_end().lines().collect();
    assert_eq!(
        lines[0],
        "+  WIP /w (0 staged, 0 unstaged, 0 untracked, 2 conflicted) [rebase]"
    );
    assert_eq!(lines[1], "+  WIP /v (status pending)");
    assert_eq!(
        &lines[lines.len() - 2..],
        [" s  stash@{0}: one", " s  stash@{1}: two"]
    );
}
