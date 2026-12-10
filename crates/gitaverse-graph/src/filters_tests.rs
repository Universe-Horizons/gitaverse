//! Port of `filters.test.ts`.

use gitaverse_domain::{HeadKind, HeadState, Ref, RefName, RefObjectType};

use super::*;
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

fn head_ref(mut x: Ref) -> Ref {
    x.is_head = true;
    x
}

fn refs() -> Vec<Ref> {
    let mut v1 = plain_ref("refs/tags/v1", "T1obj");
    v1.object_type = RefObjectType::Tag;
    v1.peeled = Some(oid_for("T1"));
    let mut tree = plain_ref("refs/tags/tree-tag", "TREE");
    tree.object_type = RefObjectType::Tree;
    vec![
        with_upstream(
            plain_ref("refs/heads/main", "M"),
            "refs/remotes/origin/main",
        ),
        head_ref(with_upstream(
            plain_ref("refs/heads/feature", "F"),
            "refs/remotes/origin/feature",
        )),
        plain_ref("refs/heads/old", "O"),
        plain_ref("refs/remotes/origin/main", "OM"),
        plain_ref("refs/remotes/origin/feature", "OF"),
        plain_ref("refs/remotes/origin/HEAD", "OM"),
        plain_ref("refs/remotes/fork/x", "X"),
        v1,
        plain_ref("refs/tags/light", "M"),
        tree,
        plain_ref("refs/stash", "S"),
        plain_ref("refs/notes/commits", "N"),
        plain_ref("refs/gitaverse/undo", "U"),
    ]
}

fn branch_head(name: &str, oid: &str) -> HeadState {
    HeadState {
        kind: HeadKind::Branch,
        ref_name: Some(r(name)),
        oid: Some(oid_for(oid)),
    }
}

fn head() -> HeadState {
    branch_head("refs/heads/feature", "F")
}

fn detached(oid: &str) -> HeadState {
    HeadState {
        kind: HeadKind::Detached,
        ref_name: None,
        oid: Some(oid_for(oid)),
    }
}

fn tips_with(f: &GraphFilters, h: &HeadState) -> Vec<String> {
    resolve_graph_query(f, &refs(), h, GraphOrder::Topo, None)
        .include
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn tips(f: &GraphFilters) -> Vec<String> {
    tips_with(f, &head())
}

fn o(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| oid_for(n).to_string()).collect()
}

fn filters(hidden: &[&str], soloed: &[&str]) -> GraphFilters {
    GraphFilters {
        hidden: hidden.iter().map(|s| r(s)).collect(),
        soloed: soloed.iter().map(|s| r(s)).collect(),
        ..GraphFilters::default()
    }
}

#[test]
fn walks_head_and_every_branch_remote_branch_and_tag_by_default() {
    let q = resolve_graph_query(
        &GraphFilters::default(),
        &refs(),
        &head(),
        GraphOrder::Topo,
        None,
    );
    let include: Vec<String> = q.include.iter().map(ToString::to_string).collect();
    assert_eq!(include, o(&["F", "M", "O", "OM", "OF", "X", "T1"]));
    assert_eq!(
        q,
        GraphQuery {
            include: q.include.clone(),
            exclude: Vec::new(),
            order: GraphOrder::Topo,
            limit: None,
            first_parent: false,
            authors: Vec::new(),
        }
    );
}

#[test]
fn passes_order_limit_first_parent_and_authors_through() {
    let q = resolve_graph_query(
        &GraphFilters {
            first_parent: true,
            authors: vec!["ada".into(), "  ".into(), "bob@x".into()],
            ..GraphFilters::default()
        },
        &refs(),
        &head(),
        GraphOrder::Date,
        Some(2000),
    );
    assert_eq!(q.order, GraphOrder::Date);
    assert_eq!(q.limit, Some(2000));
    assert!(q.first_parent);
    assert_eq!(q.authors, ["ada", "bob@x"]);
    let plain = resolve_graph_query(
        &GraphFilters {
            authors: vec![" ".into()],
            first_parent: false,
            ..GraphFilters::default()
        },
        &refs(),
        &head(),
        GraphOrder::Topo,
        None,
    );
    let json = serde_json::to_value(&plain).unwrap();
    // The set of keys (TS: no `authors`, `firstParent` or `limit`); their order follows the
    // struct since serde_json `preserve_order`.
    let mut keys: Vec<&String> = json.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["exclude", "include", "order"]);
}

#[test]
fn hides_refs_remotes_and_tags() {
    assert_eq!(
        tips(&filters(&["refs/heads/old", "refs/tags/v1"], &[])),
        o(&["F", "M", "OM", "OF", "X"])
    );
    assert_eq!(
        tips(&GraphFilters {
            hide_remotes: true,
            ..GraphFilters::default()
        }),
        o(&["F", "M", "O", "T1"])
    );
    assert_eq!(
        tips(&GraphFilters {
            hide_tags: true,
            ..GraphFilters::default()
        }),
        o(&["F", "M", "O", "OM", "OF", "X"])
    );
    // Hiding the checked-out branch still walks HEAD.
    assert_eq!(
        tips(&GraphFilters {
            hide_remotes: true,
            hide_tags: true,
            ..filters(&["refs/heads/feature"], &[])
        }),
        o(&["F", "M", "O"])
    );
}

#[test]
fn solo_shows_only_the_soloed_refs_overriding_hide_rules() {
    assert_eq!(tips(&filters(&[], &["refs/heads/main"])), o(&["M"]));
    assert_eq!(
        tips(&GraphFilters {
            hide_remotes: true,
            ..filters(
                &["refs/remotes/fork/x"],
                &["refs/remotes/fork/x", "refs/heads/feature"]
            )
        }),
        o(&["F", "X"])
    );
    // solo wins over Focus HEAD
    assert_eq!(
        tips(&GraphFilters {
            focus_head: true,
            ..filters(&[], &["refs/heads/old"])
        }),
        o(&["O"])
    );
    // soloing something that does not exist gives an empty walk (never "HEAD")
    assert_eq!(
        tips(&filters(&[], &["refs/heads/gone"])),
        Vec::<String>::new()
    );
}

#[test]
fn focus_head_keeps_head_the_target_branch_and_their_upstreams() {
    let focus_head = GraphFilters {
        focus_head: true,
        ..GraphFilters::default()
    };
    assert_eq!(tips(&focus_head), o(&["F", "M", "OM", "OF"]));
    // hide still applies inside the Focus HEAD set
    assert_eq!(
        tips(&GraphFilters {
            focus_head: true,
            ..filters(&["refs/remotes/origin/main"], &[])
        }),
        o(&["F", "M", "OF"])
    );
    // detached HEAD: only the target branch and its upstream, plus the HEAD commit
    assert_eq!(tips_with(&focus_head, &detached("D")), o(&["D", "M", "OM"]));
    // no conventional target branch: only the HEAD side
    let no_main: Vec<Ref> = refs()
        .into_iter()
        .filter(|x| x.name != "refs/heads/main")
        .collect();
    let q = resolve_graph_query(&focus_head, &no_main, &head(), GraphOrder::Topo, None);
    let include: Vec<String> = q.include.iter().map(ToString::to_string).collect();
    assert_eq!(include, o(&["F", "OF"]));
    assert_eq!(
        TARGET_BRANCH_CANDIDATES,
        [
            "refs/heads/main",
            "refs/heads/master",
            "refs/heads/trunk",
            "refs/heads/develop"
        ]
    );
    for c in TARGET_BRANCH_CANDIDATES {
        assert!(RefName::parse(c).is_ok());
    }
}

#[test]
fn falls_back_to_master_when_there_is_no_main() {
    let repo_refs = vec![
        plain_ref("refs/heads/master", "MA"),
        head_ref(plain_ref("refs/heads/topic", "TO")),
    ];
    let q = resolve_graph_query(
        &GraphFilters {
            focus_head: true,
            ..GraphFilters::default()
        },
        &repo_refs,
        &branch_head("refs/heads/topic", "TO"),
        GraphOrder::Topo,
        None,
    );
    let include: Vec<String> = q.include.iter().map(ToString::to_string).collect();
    assert_eq!(include, o(&["TO", "MA"]));
}

#[test]
fn uses_the_is_head_flag_when_the_head_state_has_no_ref() {
    let focus_head = GraphFilters {
        focus_head: true,
        ..GraphFilters::default()
    };
    let no_ref = HeadState {
        kind: HeadKind::Branch,
        ref_name: None,
        oid: Some(oid_for("F")),
    };
    let q = resolve_graph_query(&focus_head, &refs(), &no_ref, GraphOrder::Topo, None);
    let include: Vec<String> = q.include.iter().map(ToString::to_string).collect();
    assert_eq!(include, o(&["F", "M", "OM", "OF"]));
    let without_head: Vec<Ref> = refs().into_iter().filter(|x| !x.is_head).collect();
    let bare = HeadState {
        kind: HeadKind::Branch,
        ref_name: None,
        oid: None,
    };
    let none = resolve_graph_query(&focus_head, &without_head, &bare, GraphOrder::Topo, None);
    let include: Vec<String> = none.include.iter().map(ToString::to_string).collect();
    assert_eq!(include, o(&["M", "OM"]));
}

#[test]
fn an_unborn_head_contributes_nothing_an_empty_repository_has_no_tips() {
    let unborn = HeadState {
        kind: HeadKind::Unborn,
        ref_name: Some(r("refs/heads/main")),
        oid: None,
    };
    let q = resolve_graph_query(
        &GraphFilters::default(),
        &[],
        &unborn,
        GraphOrder::Topo,
        None,
    );
    assert_eq!(q.include.len(), 0);
}

#[test]
fn ref_target_peels_annotated_tags() {
    let mut tag = plain_ref("refs/tags/a", "obj");
    tag.peeled = Some(oid_for("c"));
    assert_eq!(ref_target(&tag), &oid_for("c"));
    assert_eq!(ref_target(&plain_ref("refs/heads/a", "c")), &oid_for("c"));
}

#[test]
fn all_shows_every_label_ref_and_nothing_else() {
    let v = RefVisibility::all();
    assert!(v.include_head());
    let visible: Vec<String> = refs()
        .iter()
        .filter(|x| v.is_visible(x))
        .map(|x| x.name.to_string())
        .collect();
    assert_eq!(
        visible,
        [
            "refs/heads/main",
            "refs/heads/feature",
            "refs/heads/old",
            "refs/remotes/origin/main",
            "refs/remotes/origin/feature",
            "refs/remotes/fork/x",
            "refs/tags/v1",
            "refs/tags/light",
            "refs/tags/tree-tag",
        ]
    );
}

#[test]
fn include_head_follows_the_solo_list() {
    let refs = refs();
    assert!(
        !RefVisibility::from_filters(&filters(&[], &["refs/heads/main"]), &refs, &head())
            .include_head()
    );
    assert!(
        RefVisibility::from_filters(&filters(&[], &["refs/heads/feature"]), &refs, &head())
            .include_head()
    );
    assert!(
        !RefVisibility::from_filters(&filters(&[], &["refs/heads/main"]), &refs, &detached("D"))
            .include_head()
    );
}

#[test]
fn graph_filters_serialise_to_the_ts_shape() {
    let f = filters(&["refs/heads/a"], &[]);
    assert_eq!(
        serde_json::to_value(&f).unwrap(),
        serde_json::json!({ "hidden": ["refs/heads/a"], "soloed": [] })
    );
    let back: GraphFilters = serde_json::from_value(serde_json::json!({
        "hidden": [], "soloed": [], "hideRemotes": true, "authors": ["x"], "firstParent": true
    }))
    .unwrap();
    assert!(back.hide_remotes && back.first_parent && !back.focus_head);
    assert_eq!(back.authors, ["x"]);
}

#[test]
fn graph_filters_read_the_old_smart_key_and_write_focus_head() {
    let old: GraphFilters = serde_json::from_value(serde_json::json!({
        "hidden": [], "soloed": [], "smart": true
    }))
    .unwrap();
    assert!(old.focus_head);
    assert_eq!(
        serde_json::to_value(&old).unwrap(),
        serde_json::json!({ "hidden": [], "soloed": [], "focusHead": true })
    );
}
