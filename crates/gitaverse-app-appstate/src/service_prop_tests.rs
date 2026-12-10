//! Port of `appstate/service.prop.test.ts`.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_graph::GraphFilters;
use gitaverse_testing::InMemoryDocumentStore;
use gitaverse_testing::arb::arb_ref_name;
use proptest::prelude::*;
use serde_json::json;

use crate::test_support::{harness, harness_on, o, stored};
use crate::{
    AppStateDocument, AppStateKey, GRAPH_COLUMN_IDS, GraphColumn, OpenTab, OpenTabKind,
    PerRepoUiState, PerRepoUiStatePatch, RecentRepo,
};

fn path_arb() -> impl Strategy<Value = String> {
    prop::collection::vec("[A-Za-z0-9 _.\u{e9}\u{65e5}\u{672c}-]{1,12}", 1..=4).prop_map(|parts| {
        let p = format!("/{}", parts.join("/"));
        // TS `.replace(/\s+$/u, 'x')`.
        let trimmed = p.trim_end();
        if trimmed.len() == p.len() {
            p
        } else {
            format!("{trimmed}x")
        }
    })
}

fn ref_arb() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9-]{0,10}".prop_map(|s| format!("refs/heads/{s}"))
}

/// Domain `GraphFilters`.
fn filters_arb() -> impl Strategy<Value = GraphFilters> {
    (
        prop::collection::vec(arb_ref_name(), 0..=3),
        prop::collection::vec(arb_ref_name(), 0..=3),
        any::<[bool; 5]>(),
        prop::collection::vec("[ -~]{0,12}", 0..=3),
    )
        .prop_map(
            |(
                hidden,
                soloed,
                [
                    hide_remotes,
                    hide_tags,
                    hide_stashes,
                    focus_head,
                    first_parent,
                ],
                authors,
            )| {
                GraphFilters {
                    hidden,
                    soloed,
                    hide_remotes,
                    hide_tags,
                    hide_stashes,
                    focus_head,
                    authors,
                    first_parent,
                }
            },
        )
}

fn ui_state_arb() -> impl Strategy<Value = PerRepoUiState> {
    let column = (
        prop::sample::select(GRAPH_COLUMN_IDS.to_vec()),
        any::<bool>(),
        prop::option::of(16u32..=4000),
    )
        .prop_map(|(id, visible, width)| GraphColumn { id, visible, width });
    (
        prop::collection::vec(column, 0..=6),
        prop::collection::vec(ref_arb(), 0..=5),
        prop::collection::vec(ref_arb(), 0..=5),
        filters_arb(),
        500u32..=100_000,
    )
        .prop_map(
            |(graph_columns, hidden_refs, soloed_refs, filters, initial_commit_limit)| {
                PerRepoUiState {
                    graph_columns,
                    hidden_refs,
                    soloed_refs,
                    filters,
                    initial_commit_limit,
                }
            },
        )
}

fn full_patch(s: &PerRepoUiState) -> PerRepoUiStatePatch {
    PerRepoUiStatePatch {
        graph_columns: Some(s.graph_columns.clone()),
        hidden_refs: Some(s.hidden_refs.clone()),
        soloed_refs: Some(s.soloed_refs.clone()),
        filters: Some(s.filters.clone()),
        initial_commit_limit: Some(s.initial_commit_limit),
    }
}

fn alias_arb() -> impl Strategy<Value = Option<String>> {
    prop::option::of("[ -~]{1,8}")
}

fn recent_arb() -> impl Strategy<Value = RecentRepo> {
    (path_arb(), alias_arb(), any::<u32>(), any::<bool>()).prop_map(|(path, alias, at, missing)| {
        RecentRepo {
            path,
            alias,
            last_opened_at: u64::from(at),
            missing,
        }
    })
}

fn tab_arb() -> impl Strategy<Value = OpenTab> {
    (
        path_arb(),
        alias_arb(),
        prop::option::of(path_arb()),
        0u64..=1000,
    )
        .prop_map(|(repo_path, alias, worktree_group, order)| OpenTab {
            repo_path,
            alias,
            worktree_group,
            order,
            kind: OpenTabKind::Repo,
            view: None,
        })
}

fn unique_paths(max: usize) -> impl Strategy<Value = Vec<String>> {
    prop::collection::hash_set(path_arb(), 0..=max).prop_map(|s| s.into_iter().collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    /// Any schema-valid state survives save/load.
    #[test]
    fn recents_favourites_tabs_and_repo_ui_round_trip_through_the_store(
        recents in prop::collection::vec(path_arb(), 0..=8),
        favs in prop::collection::vec(path_arb(), 0..=8),
        tab_paths in unique_paths(6),
        ui in prop::collection::vec(("[ -~]{1,8}", ui_state_arb()), 0..=4),
    ) {
        let a = harness_on(Arc::new(InMemoryDocumentStore::new()), Arc::new(gitaverse_testing::FakeClock::new()));
        for p in &recents {
            prop_assert!(block_on(a.service.recents().touch(p, None, &o())).is_ok());
        }
        for p in &favs {
            prop_assert!(block_on(a.service.favourites().add(p, &o())).is_ok());
        }
        let tabs: Vec<OpenTab> = tab_paths
            .iter()
            .enumerate()
            .map(|(order, repo_path)| OpenTab {
                repo_path: repo_path.clone(),
                alias: None,
                worktree_group: None,
                order: order as u64,
                kind: OpenTabKind::Repo,
                view: None,
            })
            .collect();
        prop_assert!(block_on(a.service.tabs().set(&tabs, &o())).is_ok());
        let mut seen_keys = HashSet::new();
        for (key, state) in &ui {
            seen_keys.insert(key.clone());
            prop_assert!(block_on(a.service.repo_ui().update(key, &full_patch(state), &o())).is_ok());
        }
        let b = harness_on(Arc::clone(&a.store), Arc::clone(&a.clock));
        prop_assert!(block_on(b.service.load(&o())).is_ok());
        prop_assert_eq!(b.service.recents().list(), a.service.recents().list());
        prop_assert_eq!(b.service.favourites().list(), a.service.favourites().list());
        prop_assert_eq!(b.service.tabs().list(), a.service.tabs().list());
        for key in &seen_keys {
            prop_assert_eq!(b.service.repo_ui().get(key), a.service.repo_ui().get(key));
        }
        a.service.dispose();
        b.service.dispose();
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    #[test]
    fn any_schema_valid_document_already_in_the_store_loads_unchanged_and_is_not_rewritten(
        recents in prop::collection::vec(recent_arb(), 0..=50),
        tabs in prop::collection::vec(tab_arb(), 0..=20),
        ui in prop::collection::btree_map("[ -~]{1,8}", ui_state_arb(), 0..=4),
    ) {
        let h = harness();
        let repos: Vec<_> = ui.iter().map(|(key, state)| json!({ "key": key, "state": state })).collect();
        let docs = [
            (AppStateKey::Recents, json!({ "schemaVersion": 1, "items": recents })),
            (AppStateKey::Tabs, json!({ "schemaVersion": 2, "items": tabs })),
            (AppStateKey::RepoUi, json!({ "schemaVersion": 1, "repos": repos })),
        ];
        for (key, doc) in &docs {
            prop_assert!(AppStateDocument::parse(*key, doc).is_ok());
            h.store.simulate_external_change(key.document_name(), Some(doc));
        }
        prop_assert!(block_on(h.service.load(&o())).is_ok());
        prop_assert_eq!(h.service.recents().list(), recents);
        prop_assert_eq!(h.service.tabs().list(), tabs);
        for (key, state) in &ui {
            prop_assert_eq!(&h.service.repo_ui().get(key), state);
        }
        // A current-version document is never rewritten on load.
        prop_assert_eq!(h.store.writes().len(), 3);
        h.service.dispose();
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(30))]

    #[test]
    fn every_stored_document_validates_against_the_current_schema(
        paths in prop::collection::vec(path_arb(), 0..=60),
    ) {
        let h = harness();
        for p in &paths {
            let _ = block_on(h.service.recents().touch(p, None, &o()));
        }
        if let Some(doc) = stored(&h.store, AppStateKey::Recents.document_name()) {
            prop_assert!(AppStateDocument::parse(AppStateKey::Recents, &doc).is_ok());
        }
        prop_assert!(h.service.recents().list().len() <= 50);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    #[test]
    fn recents_are_unique_by_path_and_most_recent_first_for_any_touch_sequence(
        paths in prop::collection::vec(path_arb(), 1..=30),
    ) {
        let h = harness();
        for p in &paths {
            h.clock.advance(Duration::from_millis(1));
            let _ = block_on(h.service.recents().touch(p, None, &o()));
        }
        let list = h.service.recents().list();
        let unique: HashSet<&str> = list.iter().map(|r| r.path.as_str()).collect();
        prop_assert_eq!(unique.len(), list.len());
        prop_assert_eq!(Some(&list[0].path), paths.last());
        let times: Vec<u64> = list.iter().map(|r| r.last_opened_at).collect();
        let mut sorted = times.clone();
        sorted.sort_by(|x, y| y.cmp(x));
        prop_assert_eq!(sorted, times);
    }
}

/// One saved tab of any kind with a view that suits it (Rust addition, F-020). Paths are unique
/// per kind; start and demo tabs have none.
fn session_tab_arb() -> impl Strategy<Value = OpenTab> {
    let repo_view = (
        prop::option::of("[0-9a-f]{4,64}"),
        "[ -~]{0,20}",
        "[ -~]{0,40}",
        any::<bool>(),
        "[ -~]{0,20}",
    )
        .prop_map(
            |(selection, commit_summary, commit_description, amend, search)| crate::RepoTabView {
                selection,
                file: None,
                board: crate::BoardView::Ledger,
                commit_summary,
                commit_description,
                amend,
                search,
            },
        );
    let imagination_view = (
        prop::option::of("[a-z]{1,8}"),
        0u32..=10_000,
        prop::option::of(50u32..=32_000),
        -360_000i32..=360_000,
        (-1_000_000i32..=1_000_000, -1_000_000i32..=1_000_000),
    )
        .prop_map(|(drawing, page, zoom_milli, rotation_mdeg, (x, y))| {
            crate::ImaginationTabView {
                drawing: drawing.map(|d| format!(".imagination/{d}/drawing.json")),
                page,
                zoom_milli,
                rotation_mdeg,
                pan: [x, y],
            }
        });
    prop_oneof![
        (path_arb(), prop::option::of(repo_view)).prop_map(|(p, v)| OpenTab {
            kind: OpenTabKind::Repo,
            view: v.map(|r| crate::TabView {
                repo: Some(r),
                imagination: None
            }),
            ..OpenTab::repo(p, 0)
        }),
        path_arb().prop_map(|p| OpenTab {
            kind: OpenTabKind::Folder,
            ..OpenTab::repo(p, 0)
        }),
        (path_arb(), prop::option::of(imagination_view)).prop_map(|(p, v)| OpenTab {
            kind: OpenTabKind::Imagination,
            view: v.map(|i| crate::TabView {
                repo: None,
                imagination: Some(i)
            }),
            ..OpenTab::repo(p, 0)
        }),
        Just(OpenTab {
            kind: OpenTabKind::Start,
            ..OpenTab::repo("", 0)
        }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    /// Tabs of every kind with their views survive `set_with_active` and a reload, renumbered
    /// in the given order.
    #[test]
    fn tabs_of_every_kind_with_views_round_trip_after_renumbering(
        tabs in prop::collection::vec(session_tab_arb(), 0..=12),
        active_seed in any::<prop::sample::Index>(),
    ) {
        // Keep one tab per kind and path (the service refuses duplicates).
        let mut seen = HashSet::new();
        let tabs: Vec<OpenTab> = tabs
            .into_iter()
            .filter(|t| !t.kind.has_path() || seen.insert((t.kind, crate::path_key(&t.repo_path))))
            .collect();
        let active = (!tabs.is_empty()).then(|| active_seed.index(tabs.len()));
        let h = harness();
        prop_assert!(block_on(h.service.tabs().set_with_active(&tabs, active, &o())).is_ok());
        let expected: Vec<OpenTab> = tabs
            .iter()
            .enumerate()
            .map(|(i, t)| OpenTab { order: i as u64, ..t.clone() })
            .collect();
        prop_assert_eq!(h.service.tabs().list(), expected.clone());
        let b = harness_on(Arc::clone(&h.store), Arc::clone(&h.clock));
        prop_assert!(block_on(b.service.load(&o())).is_ok());
        prop_assert_eq!(b.service.tabs().list(), expected);
        prop_assert_eq!(b.service.tabs().active(), active);
    }
}
