//! Port of `ref-decorator.test.ts`.

use gitaverse_domain::{HeadKind, HeadState, Ref, RefName, RefObjectType};

use super::*;
use crate::filters::GraphFilters;
use crate::test_fixtures::oid_for;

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

fn with_upstream(mut x: Ref, upstream: &str) -> Ref {
    x.upstream = Some(r(upstream));
    x
}

fn head() -> HeadState {
    HeadState {
        kind: HeadKind::Branch,
        ref_name: Some(r("refs/heads/main")),
        oid: Some(oid_for("A")),
    }
}

fn detached(oid: &str) -> HeadState {
    HeadState {
        kind: HeadKind::Detached,
        ref_name: None,
        oid: Some(oid_for(oid)),
    }
}

fn hidden(names: &[&str]) -> GraphFilters {
    GraphFilters {
        hidden: names.iter().map(|s| r(s)).collect(),
        ..GraphFilters::default()
    }
}

fn plain() -> RefDecorator {
    RefDecorator::new(Vec::new())
}

fn at<'a>(labels: &'a RowLabels, name: &str) -> &'a [RowLabel] {
    labels.get(&oid_for(name)).map_or(&[], Vec::as_slice)
}

fn names(labels: &[RowLabel]) -> Vec<&str> {
    labels.iter().map(|l| l.name.as_str()).collect()
}

fn grouped(label: &RowLabel) -> Vec<&str> {
    label.grouped.iter().map(RefName::as_str).collect()
}

#[test]
fn labels_refs_by_commit_ordered_head_branch_branches_remotes_tags() {
    let mut main = plain_ref("refs/heads/main", "A");
    main.is_head = true;
    let refs = vec![
        plain_ref("refs/tags/v2", "A"),
        plain_ref("refs/remotes/upstream/zeta", "A"),
        plain_ref("refs/heads/zz", "A"),
        main,
        plain_ref("refs/heads/aa", "A"),
        plain_ref("refs/tags/v1", "A"),
    ];
    let labels = plain().decorate(&refs, &head(), &RefVisibility::all());
    let got: Vec<(RowLabelKind, &str, bool)> = at(&labels, "A")
        .iter()
        .map(|l| (l.kind, l.name.as_str(), l.is_head))
        .collect();
    assert_eq!(
        got,
        [
            (RowLabelKind::Branch, "main", true),
            (RowLabelKind::Branch, "aa", false),
            (RowLabelKind::Branch, "zz", false),
            (RowLabelKind::RemoteBranch, "upstream/zeta", false),
            (RowLabelKind::Tag, "v1", false),
            (RowLabelKind::Tag, "v2", false),
        ]
    );
}

#[test]
fn folds_a_same_commit_upstream_or_same_named_remote_into_the_local_branch() {
    let refs = vec![
        with_upstream(
            plain_ref("refs/heads/main", "A"),
            "refs/remotes/origin/trunk",
        ),
        plain_ref("refs/remotes/origin/trunk", "A"),
        plain_ref("refs/remotes/fork/main", "A"),
        plain_ref("refs/heads/dev", "B"),
        plain_ref("refs/remotes/origin/dev", "C"), // different commit: own label
        plain_ref("refs/remotes/origin/feature/x", "A"), // no matching local branch
    ];
    let labels = plain().decorate(&refs, &head(), &RefVisibility::all());
    let at_a = at(&labels, "A");
    assert_eq!(names(at_a), ["main", "origin/feature/x"]);
    assert_eq!(
        grouped(&at_a[0]),
        ["refs/remotes/fork/main", "refs/remotes/origin/trunk"]
    );
    assert_eq!(names(at(&labels, "C")), ["origin/dev"]);
}

#[test]
fn labels_a_detached_head_and_peels_annotated_tags() {
    let mut tag = plain_ref("refs/tags/release", "tagobj");
    tag.object_type = RefObjectType::Tag;
    tag.peeled = Some(oid_for("D"));
    let refs = vec![tag, plain_ref("refs/heads/main", "A")];
    let labels = plain().decorate(&refs, &detached("D"), &RefVisibility::all());
    let got: Vec<(RowLabelKind, &str, bool, Option<&str>)> = at(&labels, "D")
        .iter()
        .map(|l| {
            (
                l.kind,
                l.name.as_str(),
                l.is_head,
                l.ref_name.as_ref().map(RefName::as_str),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (RowLabelKind::Head, "HEAD", true, None),
            (
                RowLabelKind::Tag,
                "release",
                false,
                Some("refs/tags/release")
            ),
        ]
    );
    assert!(!at(&labels, "A")[0].is_head);
    assert!(!labels.contains_key(&oid_for("tagobj")));
}

#[test]
fn skips_stash_notes_internal_and_hidden_refs_and_remote_head_symrefs() {
    let refs = vec![
        plain_ref("refs/stash", "S"),
        plain_ref("refs/notes/commits", "N"),
        plain_ref("refs/gitaverse/undo", "U"),
        plain_ref("refs/bisect/bad", "B"),
        plain_ref("refs/remotes/origin/HEAD", "A"),
        plain_ref("refs/heads/secret", "A"),
        plain_ref("refs/heads/main", "A"),
    ];
    let visibility = RefVisibility::from_filters(&hidden(&["refs/heads/secret"]), &refs, &head());
    let labels = plain().decorate(&refs, &head(), &visibility);
    assert_eq!(labels.keys().collect::<Vec<_>>(), [&oid_for("A")]);
    assert_eq!(names(at(&labels, "A")), ["main"]);
}

#[test]
fn a_remote_branch_is_not_folded_into_a_hidden_local_branch() {
    let refs = vec![
        with_upstream(
            plain_ref("refs/heads/main", "A"),
            "refs/remotes/origin/main",
        ),
        plain_ref("refs/remotes/origin/main", "A"),
    ];
    let visibility = RefVisibility::from_filters(&hidden(&["refs/heads/main"]), &refs, &head());
    let labels = plain().decorate(&refs, &head(), &visibility);
    let got: Vec<(&str, Vec<&str>)> = at(&labels, "A")
        .iter()
        .map(|l| (l.name.as_str(), grouped(l)))
        .collect();
    assert_eq!(got, [("origin/main", Vec::<&str>::new())]);
}

struct Worktrees;

impl DecorationProvider for Worktrees {
    fn decorations_for(&self, x: &Ref) -> Vec<Decoration> {
        x.worktree_path
            .iter()
            .map(|p| Decoration::new("worktree").with_text(p.clone()))
            .collect()
    }
}

struct Prs;

impl DecorationProvider for Prs {
    fn decorations_for(&self, x: &Ref) -> Vec<Decoration> {
        if x.name != "refs/heads/feature" {
            return Vec::new();
        }
        vec![
            Decoration::new("pr")
                .with_text("#7")
                .with_data("state", DecorationValue::Text("open".into()))
                .with_data("draft", DecorationValue::Bool(false)),
            Decoration::new("ci").with_data("status", DecorationValue::Text("green".into())),
        ]
    }
}

#[test]
fn collects_decorations_from_every_provider_in_order_plug_in_point() {
    let mut feature = plain_ref("refs/heads/feature", "F");
    feature.worktree_path = Some("/wt/feature dir".into());
    let refs = vec![feature, plain_ref("refs/heads/main", "A")];
    let decorator = RefDecorator::new(vec![Arc::new(Worktrees), Arc::new(Prs)]);
    let labels = decorator.decorate(&refs, &head(), &RefVisibility::all());
    assert_eq!(
        serde_json::to_value(&at(&labels, "F")[0].decorations).unwrap(),
        serde_json::json!([
            { "kind": "worktree", "text": "/wt/feature dir" },
            { "kind": "pr", "text": "#7", "data": { "state": "open", "draft": false } },
            { "kind": "ci", "data": { "status": "green" } },
        ])
    );
    assert_eq!(at(&labels, "A")[0].decorations.len(), 0);
    assert!(format!("{decorator:?}").contains("providers"));
}

#[test]
fn hides_the_detached_head_label_when_a_solo_list_excludes_head() {
    let refs = vec![plain_ref("refs/heads/main", "A")];
    let solo = GraphFilters {
        soloed: vec![r("refs/heads/main")],
        ..GraphFilters::default()
    };
    let vis = RefVisibility::from_filters(&solo, &refs, &detached("D"));
    let labels = plain().decorate(&refs, &detached("D"), &vis);
    assert!(!labels.contains_key(&oid_for("D")));
    assert_eq!(at(&labels, "A").len(), 1);
}

#[test]
fn handles_a_remote_ref_without_a_branch_part() {
    let refs = vec![
        plain_ref("refs/heads/foo", "A"),
        plain_ref("refs/remotes/foo", "A"),
    ];
    let labels = plain().decorate(&refs, &head(), &RefVisibility::all());
    let got: Vec<(&str, Vec<&str>)> = at(&labels, "A")
        .iter()
        .map(|l| (l.name.as_str(), grouped(l)))
        .collect();
    assert_eq!(got, [("foo", vec!["refs/remotes/foo"])]);
}

#[test]
fn marks_the_branch_head_points_at_even_without_the_is_head_flag() {
    let labels = plain().decorate(
        &[plain_ref("refs/heads/main", "A")],
        &head(),
        &RefVisibility::all(),
    );
    assert!(at(&labels, "A")[0].is_head);
}

#[test]
fn row_labels_serialise_to_the_ts_shape() {
    let labels = plain().decorate(
        &[plain_ref("refs/heads/main", "A")],
        &head(),
        &RefVisibility::all(),
    );
    assert_eq!(
        serde_json::to_value(&at(&labels, "A")[0]).unwrap(),
        serde_json::json!({
            "kind": "branch", "ref": "refs/heads/main", "name": "main", "isHead": true,
            "grouped": [], "decorations": []
        })
    );
}
