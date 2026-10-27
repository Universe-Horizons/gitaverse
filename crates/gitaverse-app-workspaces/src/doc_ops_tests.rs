//! Port of `workspaces/doc-ops.test.ts`.

use proptest::prelude::*;

use super::*;

fn src() -> SyncedSpec {
    SyncedSpec {
        kind: WorkspaceKind::Folder,
        source: "/src".to_owned(),
        name: "src".to_owned(),
    }
}

fn entries(paths: &[&str]) -> Vec<SyncEntry> {
    paths.iter().map(|p| SyncEntry::at(*p)).collect()
}

fn manual(name: &str) -> NewWorkspace {
    NewWorkspace {
        name: name.to_owned(),
        kind: WorkspaceKind::Manual,
        source: None,
        color: None,
    }
}

#[test]
fn ensure_repo_reuses_records_by_path_and_makes_unique_ids() {
    let doc = WorkspacesDocument::empty();
    let a = ensure_repo(&doc, "/x/app", 1, None);
    let b = ensure_repo(&a.doc, "/y/app", 2, None);
    assert_eq!(
        [a.record.id.as_str(), b.record.id.as_str()],
        ["app", "app-2"]
    );
    assert!(!ensure_repo(&b.doc, "/x/app", 3, None).created);
    assert_eq!(
        ensure_repo(&b.doc, "C:\\Z\\App", 3, None).record.id,
        "app-3"
    );
}

#[test]
fn unique_name_and_unique_id() {
    let (doc, _) = add_workspace(&WorkspacesDocument::empty(), manual("Work"), 1);
    assert_eq!(unique_name(&doc, "work", None), "work (2)");
    assert_eq!(unique_name(&doc, "Other", None), "Other");
    assert_eq!(unique_name(&doc, "work", Some("work")), "work");
    assert_eq!(
        unique_id("Ünïcode Ñame!", "x", &HashSet::new()),
        "unicode-name"
    );
    let taken: HashSet<String> = ["fallback".to_owned()].into_iter().collect();
    assert_eq!(unique_id("***", "fallback", &taken), "fallback-2");
}

#[test]
fn reconcile_adds_removes_keeps_favourites_and_honours_exclusions() {
    let o = reconcile_synced(
        &WorkspacesDocument::empty(),
        &src(),
        &entries(&["/src/a", "/src/b"]),
        1,
        false,
    );
    assert!(o.created);
    assert_eq!(o.added.len(), 2);
    let fav_id = o.doc.repos[0].id.clone();
    let mut doc = o.doc;
    for r in &mut doc.repos {
        if r.id == fav_id {
            r.favourite = true;
        }
    }
    for w in &mut doc.workspaces {
        w.excluded = vec!["/src/b".to_owned()];
    }
    let o = reconcile_synced(
        &doc,
        &src(),
        &entries(&["/src/a", "/src/b", "/src/c"]),
        2,
        false,
    );
    assert!(!o.created);
    assert_eq!(o.removed.len(), 1);
    let paths: Vec<&str> = o.doc.repos.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, ["/src/a", "/src/c"]);
    // The favourite record survives even when no workspace lists it any more.
    let o = reconcile_synced(&o.doc, &src(), &[], 3, false);
    let ids: Vec<&str> = o.doc.repos.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, [fav_id.as_str()]);
}

#[test]
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "the TS test measures wall time with performance.now()"
)]
fn reconcile_scales_linearly_with_thousands_of_entries_and_records() {
    let many: Vec<SyncEntry> = (0..5000)
        .map(|i| SyncEntry::at(format!("/src/r{i}")))
        .collect();
    let first = reconcile_synced(&WorkspacesDocument::empty(), &src(), &many, 1, false);
    assert_eq!(first.added.len(), 5000);
    let ids: HashSet<&str> = first.doc.repos.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids.len(), 5000);
    let reversed: Vec<SyncEntry> = many.iter().rev().cloned().collect();
    let t0 = std::time::Instant::now();
    let again = reconcile_synced(&first.doc, &src(), &reversed, 2, false);
    assert!(t0.elapsed().as_millis() < 1500);
    assert!(again.added.is_empty());
    assert_eq!(again.doc.repos.len(), 5000);
    assert_eq!(
        again.doc.workspaces[0].repo_ids[0],
        first.doc.workspaces[0].repo_ids[4999]
    );
    assert_eq!(again.doc.issue(), None);
}

#[test]
fn reconcile_gives_colliding_names_a_suffix_and_dedupes_entries() {
    let (doc, _) = add_workspace(&WorkspacesDocument::empty(), manual("src"), 1);
    let o = reconcile_synced(&doc, &src(), &entries(&["/src/a", "/src/a/"]), 1, false);
    let names: Vec<&str> = o.doc.workspaces.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["src", "src (2)"]);
    assert_eq!(o.doc.workspaces[1].repo_ids.len(), 1);
}

#[test]
fn collect_garbage_keeps_unchanged_documents_identical() {
    let d = WorkspacesDocument::empty();
    assert_eq!(collect_garbage(d.clone()), d);
}

#[test]
fn view_of_names_repos_by_alias_or_folder_and_marks_missing() {
    let o = reconcile_synced(
        &WorkspacesDocument::empty(),
        &src(),
        &[
            SyncEntry {
                path: "/src/a".to_owned(),
                alias: Some("Alpha".to_owned()),
            },
            SyncEntry::at("/src/b"),
        ],
        1,
        false,
    );
    let ws = &o.doc.workspaces[0];
    let missing: HashMap<String, bool> = [("b".to_owned(), true)].into_iter().collect();
    let v = view_of(&o.doc, ws, Some(&missing));
    let names: Vec<&str> = v.repos.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Alpha", "b"]);
    let marks: Vec<Option<bool>> = v.repos.iter().map(|r| r.missing).collect();
    assert_eq!(marks, [None, Some(true)]);
}

proptest! {
    #[test]
    fn reconcile_keeps_the_document_valid_and_the_workspace_equal_to_the_entries(
        rounds in prop::collection::vec(
            prop::collection::vec(
                prop::sample::select(vec!["/s/a", "/s/b", "/s/c", "/s/d", "/s/A", "/t/a"]),
                0..=6,
            ),
            1..=5,
        )
    ) {
        let mut doc = WorkspacesDocument::empty();
        for (t, paths) in (1_u64..).zip(&rounds) {
            let o = reconcile_synced(&doc, &src(), &entries(paths), t, false);
            doc = o.doc;
            prop_assert_eq!(doc.issue(), None);
            let ws = &doc.workspaces[0];
            let listed: HashSet<&str> = ws
                .repo_ids
                .iter()
                .filter_map(|id| doc.repos.iter().find(|r| &r.id == id).map(|r| r.path.as_str()))
                .collect();
            let wanted: HashSet<&str> = paths.iter().copied().collect();
            prop_assert_eq!(listed, wanted);
        }
    }
}
