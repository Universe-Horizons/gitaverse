//! Port of `appstate/migrations.test.ts`.

use std::sync::atomic::{AtomicBool, Ordering};

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde_json::{Value, json};

use crate::{
    APP_STATE_KEYS, AppStateDocument, AppStateKey, FavouriteRepo, GraphColumnId, MIGRATIONS,
    Migration, OpenTab, OpenTabKind, RecentRepo, RepoUiDoc, document_version, migrate_document,
    migrate_document_with,
};

fn parse_recents(v: &Value) -> Vec<RecentRepo> {
    match AppStateDocument::parse(AppStateKey::Recents, v).unwrap() {
        AppStateDocument::Recents(d) => d.items,
        other => panic!("unexpected {other:?}"),
    }
}

fn parse_favourites(v: &Value) -> Vec<FavouriteRepo> {
    match AppStateDocument::parse(AppStateKey::Favourites, v).unwrap() {
        AppStateDocument::Favourites(d) => d.items,
        other => panic!("unexpected {other:?}"),
    }
}

fn parse_tabs(v: &Value) -> Vec<OpenTab> {
    match AppStateDocument::parse(AppStateKey::Tabs, v).unwrap() {
        AppStateDocument::Tabs(d) => d.items,
        other => panic!("unexpected {other:?}"),
    }
}

fn parse_repo_ui(v: &Value) -> RepoUiDoc {
    match AppStateDocument::parse(AppStateKey::RepoUi, v).unwrap() {
        AppStateDocument::RepoUi(d) => d,
        other => panic!("unexpected {other:?}"),
    }
}

fn recent(path: &str, alias: Option<&str>, at: u64) -> RecentRepo {
    RecentRepo {
        path: path.into(),
        alias: alias.map(Into::into),
        last_opened_at: at,
        missing: false,
    }
}

fn tab(path: &str, alias: Option<&str>, group: Option<&str>, order: u64) -> OpenTab {
    OpenTab {
        repo_path: path.into(),
        alias: alias.map(Into::into),
        worktree_group: group.map(Into::into),
        order,
        kind: OpenTabKind::Repo,
        view: None,
    }
}

mod document_version_tests {
    use super::*;

    #[test]
    fn is_0_without_schema_version_the_number_when_valid_undefined_when_malformed() {
        assert_eq!(document_version(&json!([])), Some(0));
        assert_eq!(document_version(&json!({})), Some(0));
        assert_eq!(document_version(&Value::Null), Some(0));
        assert_eq!(document_version(&json!({ "schemaVersion": 3 })), Some(3));
        assert_eq!(document_version(&json!({ "schemaVersion": "1" })), None);
        assert_eq!(document_version(&json!({ "schemaVersion": -1 })), None);
        assert_eq!(document_version(&json!({ "schemaVersion": 1.5 })), None);
    }
}

mod migrations_v0_to_v1 {
    use super::*;

    #[test]
    fn recents_bare_strings_and_objects_with_legacy_fields() {
        let r = migrate_document(
            AppStateKey::Recents,
            json!([
                "/a/b",
                { "path": "/c", "lastOpened": 123, "alias": "See" },
                { "repoPath": "/d" },
                42,
                { "nopath": true },
                ""
            ]),
        )
        .unwrap();
        assert_eq!(r.from_version, 0);
        assert!(r.migrated);
        assert_eq!(
            parse_recents(&r.doc),
            [
                recent("/a/b", None, 0),
                recent("/c", Some("See"), 123),
                recent("/d", None, 0),
            ]
        );
    }

    #[test]
    fn favourites_strings_and_objects() {
        let r = migrate_document(
            AppStateKey::Favourites,
            json!(["/x", { "path": "/y" }, null]),
        )
        .unwrap();
        assert_eq!(
            parse_favourites(&r.doc),
            [
                FavouriteRepo {
                    path: "/x".into(),
                    added_at: 0
                },
                FavouriteRepo {
                    path: "/y".into(),
                    added_at: 0
                },
            ]
        );
    }

    #[test]
    fn tabs_order_follows_the_position_of_valid_entries() {
        let r = migrate_document(
            AppStateKey::Tabs,
            json!(["/a", { "path": "/b", "group": "g", "name": "B" }, 7, "/c"]),
        )
        .unwrap();
        assert_eq!(
            parse_tabs(&r.doc),
            [
                tab("/a", None, None, 0),
                tab("/b", Some("B"), Some("g"), 1),
                tab("/c", None, None, 3),
            ]
        );
    }

    #[test]
    fn repo_ui_legacy_columns_hidden_solo_and_commit_limit() {
        let r = migrate_document(
            AppStateKey::RepoUi,
            json!({
                "/repo one": {
                    "columns": ["graph", "message", "date"],
                    "hidden": ["a", 7, ""],
                    "solo": ["b"],
                    "commitLimit": 800
                },
                "/repo two": {},
                "/bad": "x",
                "": { "columns": [] }
            }),
        )
        .unwrap();
        let doc = parse_repo_ui(&r.doc);
        let keys: Vec<&str> = doc.repos.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["/repo one", "/repo two"]);
        let one = &doc.repos[0].state;
        let visible: Vec<GraphColumnId> = one
            .graph_columns
            .iter()
            .filter(|c| c.visible)
            .map(|c| c.id)
            .collect();
        assert_eq!(
            visible,
            [
                GraphColumnId::Graph,
                GraphColumnId::Message,
                GraphColumnId::Date
            ]
        );
        assert_eq!(one.hidden_refs, ["a"]);
        assert_eq!(one.soloed_refs, ["b"]);
        assert_eq!(one.initial_commit_limit, 800);
        assert_eq!(doc.repos[1].state.initial_commit_limit, 2000);
    }

    /// `it.each([-5, 100, 2.5, 2_000_000, '800', undefined])`.
    #[test]
    fn repo_ui_a_legacy_commit_limit_of_s_falls_back_to_the_default() {
        for commit_limit in [
            json!(-5),
            json!(100),
            json!(2.5),
            json!(2_000_000),
            json!("800"),
            Value::Null,
        ] {
            let entry = if commit_limit.is_null() {
                json!({})
            } else {
                json!({ "commitLimit": commit_limit })
            };
            let r = migrate_document(AppStateKey::RepoUi, json!({ "/r": entry })).unwrap();
            assert_eq!(
                parse_repo_ui(&r.doc).repos[0].state.initial_commit_limit,
                2000,
                "{commit_limit}"
            );
        }
    }

    /// `it.each(appStateKeys)`.
    #[test]
    fn s_a_non_container_v0_document_is_a_parse_error() {
        for key in APP_STATE_KEYS {
            let bad = if key == AppStateKey::RepoUi {
                json!([])
            } else {
                json!({ "not": "a list" })
            };
            let e = migrate_document(key, bad).unwrap_err();
            assert_eq!(e.code(), ErrorCode::ParseError, "{key}");
            assert_eq!(e.message().key, "error.appstate.migration");
        }
    }

    #[test]
    fn is_a_no_op_for_a_current_document() {
        let doc = json!({ "schemaVersion": 1, "items": [] });
        let r = migrate_document(AppStateKey::Recents, doc.clone()).unwrap();
        assert_eq!(
            r,
            crate::Migrated {
                doc,
                from_version: 1,
                migrated: false
            }
        );
        let tabs = json!({ "schemaVersion": 2, "items": [] });
        let r = migrate_document(AppStateKey::Tabs, tabs.clone()).unwrap();
        assert_eq!(
            r,
            crate::Migrated {
                doc: tabs,
                from_version: 2,
                migrated: false
            }
        );
    }

    #[test]
    fn reports_unsupported_for_a_document_from_a_newer_build() {
        let e = migrate_document(
            AppStateKey::Recents,
            json!({ "schemaVersion": 2, "items": [] }),
        )
        .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Unsupported);
        assert_eq!(e.message().key, "error.appstate.newer");
        assert_eq!(
            e.details()
                .get("schemaVersion")
                .and_then(gitaverse_kernel::DetailValue::as_i64),
            Some(2)
        );
    }

    #[test]
    fn reports_parse_error_for_a_malformed_schema_version() {
        let e = migrate_document(AppStateKey::Tabs, json!({ "schemaVersion": "one" })).unwrap_err();
        assert_eq!(e.code(), ErrorCode::ParseError);
    }

    #[test]
    fn has_exactly_one_0_to_1_step_per_ts_key() {
        for key in APP_STATE_KEYS {
            let steps: Vec<(u64, u64)> = MIGRATIONS
                .iter()
                .filter(|m| m.key == key && m.from == 0)
                .map(|m| (m.from, m.to))
                .collect();
            // The Rust additions start at version 1: an absent document reads as empty.
            let expected: &[(u64, u64)] =
                if matches!(key, AppStateKey::Window | AppStateKey::WhatsNew) {
                    &[]
                } else {
                    &[(0, 1)]
                };
            assert_eq!(steps, expected, "{key}");
        }
    }
}

mod migration_chain_mechanics_synthetic_chain {
    use super::*;

    fn tag(d: &Value, tag: &str) -> Result<Value> {
        let mut d = d.clone();
        d.as_object_mut().unwrap().insert(tag.into(), json!(true));
        Ok(d)
    }

    fn step(from: u64, migrate: fn(&Value) -> Result<Value>) -> Migration {
        Migration {
            key: AppStateKey::Tabs,
            from,
            to: from + 1,
            migrate,
        }
    }

    fn a(d: &Value) -> Result<Value> {
        tag(d, "a")
    }
    fn b(d: &Value) -> Result<Value> {
        tag(d, "b")
    }
    fn c(d: &Value) -> Result<Value> {
        tag(d, "c")
    }

    #[test]
    fn applies_steps_in_order_v0_to_v_n() {
        let chain = [step(2, c), step(0, a), step(1, b)];
        let r = migrate_document_with(AppStateKey::Tabs, json!({ "schemaVersion": 0 }), &chain, 3)
            .unwrap();
        assert_eq!(
            r.doc,
            json!({ "schemaVersion": 0, "a": true, "b": true, "c": true })
        );
        let partial =
            migrate_document_with(AppStateKey::Tabs, json!({ "schemaVersion": 2 }), &chain, 3)
                .unwrap();
        assert_eq!(partial.doc, json!({ "schemaVersion": 2, "c": true }));
    }

    #[test]
    fn fails_with_parse_error_when_a_step_is_missing() {
        let e = migrate_document_with(AppStateKey::Tabs, json!({}), &[step(0, a), step(2, c)], 3)
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::ParseError);
    }

    #[test]
    fn only_uses_steps_of_the_same_key() {
        let other = Migration {
            key: AppStateKey::Recents,
            ..step(0, a)
        };
        let e = migrate_document_with(AppStateKey::Tabs, json!({}), &[other], 1).unwrap_err();
        assert_eq!(e.code(), ErrorCode::ParseError);
    }

    static REACHED: AtomicBool = AtomicBool::new(false);

    #[test]
    fn stops_at_the_first_failing_step() {
        fn failing(_: &Value) -> Result<Value> {
            Err(AppError::new(ErrorCode::ParseError, Message::new("k", "f")))
        }
        fn after(_: &Value) -> Result<Value> {
            REACHED.store(true, Ordering::SeqCst);
            Ok(json!({}))
        }
        let r = migrate_document_with(
            AppStateKey::Tabs,
            json!({}),
            &[step(0, failing), step(1, after)],
            2,
        );
        assert!(r.is_err());
        assert!(!REACHED.load(Ordering::SeqCst));
    }
}

/// `tabs` version 2 (Rust addition, F-020): every tab kind, the active tab, per-tab views.
mod tabs_v1_to_v2 {
    use super::*;

    fn tabs_doc(v: &Value) -> crate::TabsDoc {
        match AppStateDocument::parse(AppStateKey::Tabs, v).unwrap() {
            AppStateDocument::Tabs(d) => d,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn v1_tabs_become_v2_repo_tabs_without_an_active_tab() {
        let v1 = json!({ "schemaVersion": 1, "items": [
            { "repoPath": "/home/ana/shop", "alias": "Shop", "order": 0 },
            { "repoPath": "/home/ana/notes", "worktreeGroup": "/home/ana/notes", "order": 1 }
        ] });
        let m = migrate_document(AppStateKey::Tabs, v1).unwrap();
        assert!(m.migrated);
        assert_eq!(m.from_version, 1);
        let doc = tabs_doc(&m.doc);
        assert_eq!(doc.schema_version, 2);
        assert_eq!(doc.active, None);
        assert_eq!(
            doc.items,
            vec![
                tab("/home/ana/shop", Some("Shop"), None, 0),
                tab("/home/ana/notes", None, Some("/home/ana/notes"), 1),
            ]
        );
        assert!(doc.items.iter().all(|t| t.kind == OpenTabKind::Repo));
    }

    #[test]
    fn a_v0_bare_list_reaches_v2_through_both_steps() {
        let m = migrate_document(
            AppStateKey::Tabs,
            json!(["/home/ana/a", { "path": "/home/ana/b" }]),
        )
        .unwrap();
        assert_eq!(m.from_version, 0);
        assert_eq!(m.doc["schemaVersion"], json!(2));
        let doc = tabs_doc(&m.doc);
        assert_eq!(
            doc.items,
            vec![
                tab("/home/ana/a", None, None, 0),
                tab("/home/ana/b", None, None, 1)
            ]
        );
    }

    #[test]
    fn v1_tabs_are_put_in_their_order() {
        let v1 = json!({ "schemaVersion": 1, "items": [
            { "repoPath": "/home/ana/notes", "order": 1 },
            { "repoPath": "/home/ana/later", "order": 7 },
            { "repoPath": "/home/ana/shop", "order": 0 }
        ] });
        let doc = tabs_doc(&migrate_document(AppStateKey::Tabs, v1).unwrap().doc);
        let paths: Vec<&str> = doc.items.iter().map(|t| t.repo_path.as_str()).collect();
        assert_eq!(
            paths,
            ["/home/ana/shop", "/home/ana/notes", "/home/ana/later"]
        );
    }

    #[test]
    fn v1_items_with_an_empty_path_are_dropped() {
        let v1 = json!({ "schemaVersion": 1, "items": [
            { "repoPath": "", "order": 0 },
            { "order": 1 },
            "not a tab",
            { "repoPath": "/home/ana/a", "order": 2 }
        ] });
        let doc = tabs_doc(&migrate_document(AppStateKey::Tabs, v1).unwrap().doc);
        assert_eq!(doc.items, vec![tab("/home/ana/a", None, None, 2)]);
    }

    #[test]
    fn a_v1_tabs_value_that_is_not_a_document_cannot_be_upgraded() {
        for bad in [
            json!({ "schemaVersion": 1 }),
            json!({ "schemaVersion": 1, "items": "x" }),
        ] {
            let e = migrate_document(AppStateKey::Tabs, bad).unwrap_err();
            assert_eq!(e.code(), ErrorCode::ParseError);
            assert_eq!(e.message().key, "error.appstate.migration");
        }
    }

    #[test]
    fn every_key_has_a_chain_to_its_own_version() {
        for key in APP_STATE_KEYS {
            let start = MIGRATIONS
                .iter()
                .filter(|m| m.key == key)
                .map(|m| m.from)
                .min()
                .unwrap_or(key.schema_version());
            for v in start..key.schema_version() {
                let steps = MIGRATIONS
                    .iter()
                    .filter(|m| m.key == key && m.from == v && m.to == v + 1)
                    .count();
                assert_eq!(steps, 1, "{key} from {v}");
            }
            assert!(
                MIGRATIONS
                    .iter()
                    .filter(|m| m.key == key)
                    .all(|m| m.to <= key.schema_version()),
                "{key}"
            );
        }
        assert_eq!(
            AppStateKey::Tabs.schema_version(),
            crate::TABS_SCHEMA_VERSION
        );
        assert_eq!(AppStateKey::Window.schema_version(), 1);
        assert_eq!(AppStateKey::WhatsNew.schema_version(), 1);
    }

    #[test]
    fn a_v3_tabs_document_is_newer() {
        let e = migrate_document(
            AppStateKey::Tabs,
            json!({ "schemaVersion": 3, "items": [] }),
        )
        .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Unsupported);
        assert_eq!(e.message().key, "error.appstate.newer");
    }
}
