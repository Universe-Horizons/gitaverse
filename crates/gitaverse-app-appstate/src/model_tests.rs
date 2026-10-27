//! Port of `appstate/model.test.ts`.

use gitaverse_domain::RefName;
use gitaverse_graph::GraphFilters;
use gitaverse_kernel::ErrorCode;
use serde_json::{Value, json};

use crate::model::trim_trailing_separators;
use crate::{
    AppStateDocs, AppStateDocument, AppStateKey, DEFAULT_GRAPH_COLUMNS,
    DEFAULT_INITIAL_COMMIT_LIMIT, FavouriteRepo, GraphColumnId, OpenTab, PerRepoUiState,
    RecentRepo, default_per_repo_ui_state, path_key,
};

fn ui(v: Value) -> Result<PerRepoUiState, String> {
    let s: PerRepoUiState = serde_json::from_value(v).map_err(|e| e.to_string())?;
    s.validate().map_err(|e| e.to_string())?;
    Ok(s)
}

fn filters(v: Value) -> Result<GraphFilters, String> {
    serde_json::from_value(v).map_err(|e| e.to_string())
}

mod path_key_tests {
    use super::*;

    #[test]
    fn trims_trailing_separators_on_posix_paths_and_keeps_case() {
        assert_eq!(path_key("/home/me/Repo/"), "/home/me/Repo");
        assert_eq!(path_key("/home/me/Repo///"), "/home/me/Repo");
        assert_ne!(path_key("/home/me/repo"), path_key("/home/me/Repo"));
    }

    #[test]
    fn compares_windows_drive_paths_case_insensitively_and_with_slash_for_backslash() {
        assert_eq!(
            path_key("C:\\Users\\Me\\Repo\\"),
            path_key("c:/users/me/repo")
        );
        assert_eq!(
            path_key("\\\\server\\Share\\Repo"),
            path_key("\\\\SERVER\\share\\repo\\")
        );
    }

    #[test]
    fn keeps_roots_intact() {
        assert_eq!(trim_trailing_separators("/"), "/");
        assert_eq!(trim_trailing_separators("//"), "/");
        assert_eq!(trim_trailing_separators("C:\\"), "C:\\");
        assert_eq!(trim_trailing_separators("C:/"), "C:/");
        assert_eq!(trim_trailing_separators("C:\\\\"), "C:\\");
    }

    #[test]
    fn handles_paths_with_spaces_and_unicode() {
        assert_eq!(path_key("/tmp/my repo/日本語/"), "/tmp/my repo/日本語");
    }
}

mod schemas {
    use super::*;

    #[test]
    fn rejects_empty_paths_negative_order_and_unknown_column_ids() {
        let recent: RecentRepo =
            serde_json::from_value(json!({ "path": "", "lastOpenedAt": 1, "missing": false }))
                .unwrap();
        assert_eq!(
            recent.validate().unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        assert!(
            serde_json::from_value::<OpenTab>(json!({ "repoPath": "/a", "order": -1 })).is_err()
        );
        assert!(ui(json!({ "graphColumns": [{ "id": "nope", "visible": true }] })).is_err());
    }

    #[test]
    fn fills_defaults_for_a_partial_per_repo_state() {
        assert_eq!(ui(json!({})).unwrap(), default_per_repo_ui_state());
    }

    #[test]
    fn enforces_the_initial_commit_limit_range() {
        assert!(ui(json!({ "initialCommitLimit": 499 })).is_err());
        assert!(ui(json!({ "initialCommitLimit": 500 })).is_ok());
        assert!(ui(json!({ "initialCommitLimit": 1.5 })).is_err());
        assert!(ui(json!({ "initialCommitLimit": 1_000_001 })).is_err());
    }

    #[test]
    fn validates_filter_ref_names_and_omits_absent_optional_flags() {
        let ok = filters(json!({ "hidden": ["refs/heads/main"], "soloed": [] })).unwrap();
        let v = serde_json::to_value(&ok).unwrap();
        let mut keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["hidden", "soloed"]);
        assert!(filters(json!({ "hidden": ["bad name"], "soloed": [] })).is_err());
        let full = filters(json!({
            "hidden": [],
            "soloed": [],
            "hideRemotes": true,
            "hideTags": false,
            "hideStashes": true,
            "smart": false,
            "authors": ["Ana"],
            "firstParent": true,
        }))
        .unwrap();
        assert_eq!(full.authors, ["Ana"]);
        assert!(full.first_parent);
    }

    #[test]
    fn rejects_a_document_with_the_wrong_schema_version() {
        let wrong = AppStateDocument::parse(
            AppStateKey::Recents,
            &json!({ "schemaVersion": 2, "items": [] }),
        );
        assert_eq!(wrong.unwrap_err().code(), ErrorCode::ParseError);
        let missing = AppStateDocument::parse(AppStateKey::Tabs, &json!({ "items": [] }));
        assert_eq!(missing.unwrap_err().code(), ErrorCode::ParseError);
    }

    #[test]
    fn accepts_a_repo_key_such_as_proto_without_polluting_prototypes() {
        let doc: Value =
            serde_json::from_str(r#"{"schemaVersion":1,"repos":[{"key":"__proto__","state":{}}]}"#)
                .unwrap();
        let AppStateDocument::RepoUi(parsed) =
            AppStateDocument::parse(AppStateKey::RepoUi, &doc).unwrap()
        else {
            panic!("expected a repoUi document");
        };
        assert_eq!(parsed.repos[0].key, "__proto__");
        assert_eq!(parsed.repos[0].state, default_per_repo_ui_state());
    }

    #[test]
    fn ignores_unknown_properties_forward_compatibility() {
        let AppStateDocument::Favourites(parsed) = AppStateDocument::parse(
            AppStateKey::Favourites,
            &json!({ "schemaVersion": 1, "items": [{ "path": "/a", "addedAt": 1, "future": true }] }),
        )
        .unwrap() else {
            panic!("expected a favourites document");
        };
        assert_eq!(
            parsed.items[0],
            FavouriteRepo {
                path: "/a".into(),
                added_at: 1
            }
        );
    }

    #[test]
    fn has_default_columns_branch_tag_graph_message_visible() {
        let visible: Vec<GraphColumnId> = DEFAULT_GRAPH_COLUMNS
            .iter()
            .filter(|c| c.visible)
            .map(|c| c.id)
            .collect();
        assert_eq!(
            visible,
            [
                GraphColumnId::Refs,
                GraphColumnId::Graph,
                GraphColumnId::Message
            ]
        );
        assert_eq!(
            default_per_repo_ui_state().initial_commit_limit,
            DEFAULT_INITIAL_COMMIT_LIMIT
        );
        assert!(AppStateDocs::empty().repo_ui.repos.is_empty());
    }
}

/// Rust additions: the JSON shape is byte-compatible with what TS writes (§13.5), and the
/// validation rules zod expressed.
mod rust_only {
    use super::*;

    #[test]
    fn documents_round_trip_the_json_ts_writes() {
        let docs = [
            (
                AppStateKey::Recents,
                json!({ "schemaVersion": 1, "items": [
                    { "path": "/a", "alias": "A", "lastOpenedAt": 5, "missing": true },
                    { "path": "/b", "lastOpenedAt": 0, "missing": false }
                ] }),
            ),
            (
                AppStateKey::Favourites,
                json!({ "schemaVersion": 1, "items": [{ "path": "/a", "addedAt": 7 }] }),
            ),
            (
                AppStateKey::Tabs,
                json!({ "schemaVersion": 1, "items": [
                    { "repoPath": "/a", "alias": "A", "worktreeGroup": "/a", "order": 0 },
                    { "repoPath": "/b", "order": 1 }
                ] }),
            ),
            (
                AppStateKey::RepoUi,
                json!({ "schemaVersion": 1, "repos": [{ "key": "/r", "state": {
                    "graphColumns": [{ "id": "sha", "visible": true, "width": 80 }],
                    "hiddenRefs": ["refs/heads/x"],
                    "soloedRefs": [],
                    "filters": { "hidden": ["refs/heads/x"], "soloed": [], "hideRemotes": true, "authors": ["Ana"] },
                    "initialCommitLimit": 900
                } }] }),
            ),
        ];
        for (key, json) in docs {
            let doc = AppStateDocument::parse(key, &json).unwrap();
            assert_eq!(doc.key(), key);
            assert_eq!(doc.to_value().unwrap(), json, "{key}");
        }
    }

    #[test]
    fn key_strings_and_document_names_match_ts() {
        for (key, s, name) in [
            (AppStateKey::Recents, "recents", "appstate/recents"),
            (AppStateKey::Favourites, "favourites", "appstate/favourites"),
            (AppStateKey::Tabs, "tabs", "appstate/tabs"),
            (AppStateKey::RepoUi, "repoUi", "appstate/repo-ui"),
        ] {
            assert_eq!(key.as_str(), s);
            assert_eq!(key.to_string(), s);
            assert_eq!(key.document_name(), name);
            assert_eq!(serde_json::to_value(key).unwrap(), json!(s));
        }
        for id in crate::GRAPH_COLUMN_IDS {
            assert_eq!(GraphColumnId::from_name(id.as_str()), Some(id));
            assert_eq!(serde_json::to_value(id).unwrap(), json!(id.as_str()));
        }
        assert_eq!(GraphColumnId::from_name("nope"), None);
    }

    #[test]
    fn string_lengths_count_utf16_units_like_zod() {
        // 129 two-unit characters are 258 UTF-16 units: too long for an alias (max 256).
        let alias = "😀".repeat(129);
        let tab = OpenTab {
            repo_path: "/a".into(),
            alias: Some(alias),
            worktree_group: None,
            order: 0,
        };
        assert!(tab.validate().is_err());
        let ok = OpenTab {
            alias: Some("é".repeat(256)),
            ..tab
        };
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn validation_covers_every_rule() {
        let bad = [
            json!({ "graphColumns": [{ "id": "sha", "visible": true, "width": 15 }] }),
            json!({ "graphColumns": [{ "id": "sha", "visible": true, "width": 4001 }] }),
            json!({ "graphColumns": vec![json!({ "id": "sha", "visible": true }); 33] }),
            json!({ "hiddenRefs": [""] }),
            json!({ "soloedRefs": ["x".repeat(1025)] }),
            json!({ "filters": { "hidden": [], "soloed": [], "authors": ["a".repeat(513)] } }),
        ];
        for v in bad {
            assert!(ui(v.clone()).is_err(), "{v}");
        }
        let entry: crate::RepoUiEntry =
            serde_json::from_value(json!({ "key": "", "state": {} })).unwrap();
        assert!(entry.validate().is_err());
        let fav = FavouriteRepo {
            path: String::new(),
            added_at: 0,
        };
        assert!(fav.validate().is_err());
        let refs = vec![RefName::parse("refs/heads/a").unwrap(); 10_001];
        let state = PerRepoUiState {
            filters: GraphFilters {
                hidden: refs,
                ..GraphFilters::default()
            },
            ..default_per_repo_ui_state()
        };
        assert!(state.validate().is_err());
        let docs = AppStateDocs::empty();
        assert!(docs.recents.validate().is_ok());
        assert!(docs.favourites.validate().is_ok());
        assert!(docs.tabs.validate().is_ok());
        assert!(docs.repo_ui.validate().is_ok());
        assert_eq!(AppStateDocs::default(), docs);
        assert_eq!(PerRepoUiState::default(), default_per_repo_ui_state());
    }

    #[test]
    fn the_error_names_the_problem() {
        let e = AppStateDocument::parse(
            AppStateKey::Recents,
            &json!({ "schemaVersion": 1, "items": [{ "path": 5 }] }),
        )
        .unwrap_err();
        assert_eq!(e.message().key, "error.appstate.invalid-document");
        let Some(gitaverse_kernel::MessageParam::Text(reason)) = e.message().param("reason") else {
            panic!("no reason: {e:?}");
        };
        assert!(reason.contains("string"), "{reason}");
        assert_eq!(
            e.details().get("key").and_then(|v| v.as_str()),
            Some("recents")
        );
    }
}
