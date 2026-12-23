//! Port of `appstate/model.test.ts`.

use gitaverse_domain::RefName;
use gitaverse_graph::GraphFilters;
use gitaverse_kernel::ErrorCode;
use serde_json::{Value, json};

use crate::model::trim_trailing_separators;
use crate::{
    AppStateDocs, AppStateDocument, AppStateKey, DEFAULT_GRAPH_COLUMNS,
    DEFAULT_INITIAL_COMMIT_LIMIT, FavouriteRepo, GraphColumnId, OpenTab, OpenTabKind,
    PerRepoUiState, RecentRepo, default_per_repo_ui_state, path_key,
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
            "focusHead": false,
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
                json!({ "schemaVersion": 2, "items": [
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
            kind: OpenTabKind::Repo,
            view: None,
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

/// `tabs` version 2 and the `window` document (Rust additions, F-020).
mod session_documents {
    use super::*;
    use crate::model::{DiffModeName, SizeByName, ThemeName};
    use crate::{
        BoardView, ImaginationTabView, OpenTabKind, RepoTabView, SavedFile, SavedFileArea,
        SavedFileSource, TabView, TabsDoc, WindowDoc, WindowGeometry, WindowLayout, WindowMode,
    };

    fn of(kind: OpenTabKind, path: &str) -> OpenTab {
        OpenTab {
            kind,
            ..OpenTab::repo(path, 0)
        }
    }

    fn doc(items: Vec<OpenTab>, active: Option<u64>) -> TabsDoc {
        TabsDoc {
            schema_version: 2,
            items,
            active,
        }
    }

    fn imagination(v: ImaginationTabView) -> OpenTab {
        OpenTab {
            view: Some(TabView {
                repo: None,
                imagination: Some(v),
            }),
            ..of(OpenTabKind::Imagination, "/home/ana/shop")
        }
    }

    #[test]
    fn each_kind_has_its_path_rule() {
        assert!(of(OpenTabKind::Repo, "/home/ana/shop").validate().is_ok());
        assert!(
            of(OpenTabKind::Folder, "/home/ana/notes")
                .validate()
                .is_ok()
        );
        assert!(
            of(OpenTabKind::Imagination, "/home/ana/shop")
                .validate()
                .is_ok()
        );
        // The demo's sketchbook.
        assert!(of(OpenTabKind::Imagination, "").validate().is_ok());
        assert!(of(OpenTabKind::Start, "").validate().is_ok());
        assert!(of(OpenTabKind::Demo, "").validate().is_ok());
        assert!(of(OpenTabKind::Repo, "").validate().is_err());
        assert!(of(OpenTabKind::Folder, "").validate().is_err());
        assert!(of(OpenTabKind::Start, "/home/ana/shop").validate().is_err());
        assert!(of(OpenTabKind::Demo, "/home/ana/shop").validate().is_err());
    }

    #[test]
    fn at_most_one_demo_and_the_active_tab_in_range() {
        let demo = || of(OpenTabKind::Demo, "");
        assert!(
            doc(vec![demo(), of(OpenTabKind::Start, "")], Some(1))
                .validate()
                .is_ok()
        );
        assert!(doc(vec![demo(), demo()], None).validate().is_err());
        assert!(doc(vec![demo()], Some(1)).validate().is_err());
        assert!(doc(Vec::new(), Some(0)).validate().is_err());
        assert!(doc(Vec::new(), None).validate().is_ok());
    }

    #[test]
    fn a_view_belongs_to_its_kind() {
        let repo_view = TabView {
            repo: Some(RepoTabView::default()),
            imagination: None,
        };
        let on_repo = OpenTab {
            view: Some(repo_view.clone()),
            ..of(OpenTabKind::Repo, "/home/ana/shop")
        };
        assert!(on_repo.validate().is_ok());
        let on_folder = OpenTab {
            view: Some(repo_view),
            ..of(OpenTabKind::Folder, "/home/ana/shop")
        };
        assert!(on_folder.validate().is_err());
        let wrong = OpenTab {
            kind: OpenTabKind::Repo,
            ..imagination(ImaginationTabView::default())
        };
        assert!(wrong.validate().is_err());
        assert!(
            imagination(ImaginationTabView::default())
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn a_repository_view_checks_its_selection_and_lengths() {
        let with = |v: RepoTabView| OpenTab {
            view: Some(TabView {
                repo: Some(v),
                imagination: None,
            }),
            ..of(OpenTabKind::Repo, "/home/ana/shop")
        };
        let ok = RepoTabView {
            selection: Some("a1b2c3d4".into()),
            ..RepoTabView::default()
        };
        assert!(with(ok).validate().is_ok());
        for bad in ["abc", "not-hex!", &"a".repeat(65)] {
            let v = RepoTabView {
                selection: Some(bad.to_owned()),
                ..RepoTabView::default()
            };
            assert!(with(v).validate().is_err(), "{bad}");
        }
        let long = RepoTabView {
            commit_summary: "x".repeat(1025),
            ..RepoTabView::default()
        };
        assert!(with(long).validate().is_err());
        let empty_file = RepoTabView {
            file: Some(SavedFile {
                path: String::new(),
                source: SavedFileSource::Wip,
                area: None,
            }),
            ..RepoTabView::default()
        };
        assert!(with(empty_file).validate().is_err());
    }

    #[test]
    fn imagination_views_have_ranges() {
        let base = ImaginationTabView {
            drawing: Some(".imagination/idea/sketch/drawing.json".into()),
            page: 10_000,
            zoom_milli: Some(32_000),
            rotation_mdeg: -360_000,
            pan: [1_000_000, -1_000_000],
        };
        assert!(imagination(base.clone()).validate().is_ok());
        let bad = [
            ImaginationTabView {
                zoom_milli: Some(49),
                ..base.clone()
            },
            ImaginationTabView {
                zoom_milli: Some(32_001),
                ..base.clone()
            },
            ImaginationTabView {
                page: 10_001,
                ..base.clone()
            },
            ImaginationTabView {
                rotation_mdeg: 360_001,
                ..base.clone()
            },
            ImaginationTabView {
                pan: [0, 1_000_001],
                ..base.clone()
            },
            ImaginationTabView {
                drawing: Some(String::new()),
                ..base
            },
        ];
        for v in bad {
            assert!(imagination(v.clone()).validate().is_err(), "{v:?}");
        }
    }

    #[test]
    fn window_geometry_has_ranges() {
        let g = WindowGeometry {
            x: -1920,
            y: 0,
            width: 200,
            height: 100_000,
            mode: WindowMode::Maximized,
            display: Some("a".repeat(64)),
        };
        assert!(g.validate().is_ok());
        for bad in [
            WindowGeometry {
                width: 199,
                ..g.clone()
            },
            WindowGeometry {
                height: 100_001,
                ..g.clone()
            },
            WindowGeometry {
                display: Some("a".repeat(65)),
                ..g.clone()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        let zoom = WindowLayout {
            graph_zoom_milli: 99,
            ..WindowLayout::default()
        };
        assert!(zoom.validate().is_err());
        for bad in [Some(0), Some(100_001)] {
            let layout = WindowLayout {
                bottom_height: bad,
                ..WindowLayout::default()
            };
            assert!(layout.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn layout_defaults_from_an_empty_object() {
        let layout: WindowLayout = serde_json::from_value(json!({})).unwrap();
        assert_eq!(layout, WindowLayout::default());
        assert!(layout.left_open && layout.right_open && layout.list_tree);
        assert_eq!(layout.graph_zoom_milli, 1000);
        assert!(layout.bottom_open);
        assert_eq!(
            (layout.left_width, layout.right_width, layout.bottom_height),
            (None, None, None)
        );
        let doc =
            AppStateDocument::parse(AppStateKey::Window, &json!({ "schemaVersion": 1 })).unwrap();
        assert_eq!(doc, AppStateDocs::empty().get(AppStateKey::Window));
    }

    /// A layout written before the panels had sizes and the bottom pane could be hidden.
    #[test]
    fn an_older_layout_keeps_its_values_and_gets_the_automatic_sizes() {
        let old = json!({ "schemaVersion": 1, "layout": {
            "theme": "light", "leftOpen": false, "rightOpen": true, "diffMode": "split",
            "whitespace": true, "listTree": false, "graphZoomMilli": 1250, "sizeBy": "files",
            "sections": [] } });
        let doc = AppStateDocument::parse(AppStateKey::Window, &old).unwrap();
        let AppStateDocument::Window(doc) = doc else {
            panic!("the window document");
        };
        assert_eq!(
            doc.layout,
            WindowLayout {
                theme: ThemeName::Light,
                left_open: false,
                diff_mode: DiffModeName::Split,
                whitespace: true,
                list_tree: false,
                graph_zoom_milli: 1250,
                size_by: SizeByName::Files,
                ..WindowLayout::default()
            }
        );
    }

    #[test]
    fn a_v2_tabs_document_and_a_window_document_round_trip() {
        let tabs = json!({ "schemaVersion": 2, "active": 2, "items": [
            { "repoPath": "/home/ana/shop", "order": 0, "view": { "repo": {
                "selection": "0123abcd", "file": { "path": "src/main.rs", "source": "wip", "area": "staged" },
                "board": "impact", "commitSummary": "Fix the cart", "commitDescription": "", "amend": true, "search": "cart"
            } } },
            { "repoPath": "/home/ana/shop", "order": 1, "kind": "imagination", "view": { "imagination": {
                "drawing": ".imagination/cart/drawing.json", "page": 2, "zoomMilli": 1500, "rotationMdeg": 90000, "pan": [10, -20]
            } } },
            { "repoPath": "/home/ana/notes", "order": 2, "kind": "folder" },
            { "repoPath": "", "order": 3, "kind": "start" },
            { "repoPath": "", "order": 4, "kind": "demo" }
        ] });
        let parsed = AppStateDocument::parse(AppStateKey::Tabs, &tabs).unwrap();
        assert_eq!(parsed.to_value().unwrap(), tabs);
        let AppStateDocument::Tabs(d) = parsed else {
            panic!("not tabs");
        };
        let view = d.items[0].view.as_ref().unwrap().repo.as_ref().unwrap();
        assert_eq!(view.board, BoardView::Impact);
        assert_eq!(
            view.file.as_ref().unwrap().area,
            Some(SavedFileArea::Staged)
        );
        let window = json!({ "schemaVersion": 1,
            "geometry": { "x": -1200, "y": 40, "width": 1440, "height": 900, "mode": "fullscreen", "display": "uuid-1" },
            "layout": { "theme": "hc", "leftOpen": false, "rightOpen": true, "bottomOpen": false,
                "leftWidth": 300, "rightWidth": 412, "bottomHeight": 240, "diffMode": "split", "whitespace": true,
                "listTree": false, "graphZoomMilli": 1250, "sizeBy": "uniform",
                "sections": [{ "name": "Submodules", "collapsed": true }] } });
        let parsed = AppStateDocument::parse(AppStateKey::Window, &window).unwrap();
        assert_eq!(parsed.to_value().unwrap(), window);
        let AppStateDocument::Window(WindowDoc { geometry, .. }) = parsed else {
            panic!("not a window");
        };
        assert_eq!(geometry.unwrap().mode, WindowMode::Fullscreen);
    }
}

mod whats_new_document {
    use super::*;
    use crate::{SEEN_ENTRIES_CAP, SeenEntry, WhatsNewDoc, WhatsNewSeen};

    fn entry(id: &str) -> SeenEntry {
        SeenEntry {
            id: id.into(),
            content: "0123456789abcdef".into(),
        }
    }

    fn seen() -> WhatsNewSeen {
        WhatsNewSeen {
            build: "0.0.0+0123456789ab".into(),
            recorded_at: 0,
            entries: vec![entry("fedcba9876543210")],
            last_shown: Vec::new(),
        }
    }

    #[test]
    fn a_seen_record_needs_hex_hashes_a_build_and_its_caps() {
        assert!(seen().validate().is_ok());
        for bad in [
            WhatsNewSeen {
                build: String::new(),
                ..seen()
            },
            WhatsNewSeen {
                build: "b".repeat(257),
                ..seen()
            },
            WhatsNewSeen {
                entries: vec![entry("fedcba987654321")],
                ..seen()
            },
            WhatsNewSeen {
                entries: vec![entry("FEDCBA9876543210")],
                ..seen()
            },
            WhatsNewSeen {
                entries: vec![entry("fedcba987654321g")],
                ..seen()
            },
            WhatsNewSeen {
                last_shown: vec!["123".into()],
                ..seen()
            },
            WhatsNewSeen {
                entries: vec![entry("fedcba9876543210"); SEEN_ENTRIES_CAP + 1],
                ..seen()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_empty_document_has_no_record_and_a_full_one_round_trips() {
        let doc =
            AppStateDocument::parse(AppStateKey::WhatsNew, &json!({ "schemaVersion": 1 })).unwrap();
        assert_eq!(doc, AppStateDocs::empty().get(AppStateKey::WhatsNew));
        assert_eq!(
            doc,
            AppStateDocument::WhatsNew(WhatsNewDoc {
                schema_version: 1,
                seen: None
            })
        );
        let full = json!({ "schemaVersion": 1, "seen": {
            "build": "0.0.0+cl0123456789abcdef", "recordedAt": 5,
            "entries": [{ "id": "fedcba9876543210", "content": "0123456789abcdef" }],
            "lastShown": ["fedcba9876543210"] } });
        let parsed = AppStateDocument::parse(AppStateKey::WhatsNew, &full).unwrap();
        assert_eq!(parsed.to_value().unwrap(), full);
        let bad = json!({ "schemaVersion": 1, "seen": { "build": "b", "recordedAt": 0,
            "entries": [{ "id": "1", "content": "2" }] } });
        assert_eq!(
            AppStateDocument::parse(AppStateKey::WhatsNew, &bad)
                .unwrap_err()
                .code(),
            ErrorCode::ParseError
        );
    }
}
