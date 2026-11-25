//! Port of `packages/api/src/groups/appstate-methods.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::expect_used,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "test code"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_api::{
    APPSTATE_METHOD_NAMES, ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer,
    ApiServerDeps, AppStateDeps, AppstateChangedPayload, AppstateGetParams, AppstateGetResult,
    AppstateSetParams, ErrorDto, FavouritesOp, GraphFiltersParam, InProcessTransport, Payload,
    RecentsOp, RepoUiOp, RepoUiPatchParam, TabsOp, Transport, WhatsNewOp, WindowOp,
    app_state_methods, events, methods,
};
use gitaverse_application::{
    AppStateKey, AppStateService, GraphColumn, GraphColumnId, ImaginationTabView, OpenTab,
    OpenTabKind, SeenEntry, TabView, ThemeName, WhatsNewSeen, WindowGeometry, WindowLayout,
    WindowMode,
};
use gitaverse_kernel::{CallOptions, ErrorCode, Release};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore};
use serde_json::json;
use support::{flush, run};

struct Setup {
    client: ApiClient,
    server: ApiServer,
    clock: FakeClock,
    _attached: Release,
}

async fn setup(spawn: &gitaverse_api::Spawner) -> Setup {
    let clock = FakeClock::new();
    let app_state = Arc::new(AppStateService::new(
        Arc::new(InMemoryDocumentStore::new()),
        Arc::new(clock.clone()),
    ));
    app_state.load(&CallOptions::default()).await.unwrap();
    let server = ApiServer::new(ApiServerDeps {
        groups: vec![app_state_methods(AppStateDeps { app_state })],
        clock: Arc::new(clock.clone()),
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .unwrap();
    let (c, t) = InProcessTransport::pair();
    let attached = server.attach(t as Arc<dyn Transport>);
    let client = ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(spawn)),
    );
    Setup {
        client,
        server,
        clock,
        _attached: attached,
    }
}

async fn set(client: &ApiClient, p: AppstateSetParams) -> Result<(), ErrorDto> {
    client
        .call::<methods::AppstateSet>(p, &ApiCallOptions::default())
        .await
}

async fn get(client: &ApiClient, p: AppstateGetParams) -> AppstateGetResult {
    client
        .call::<methods::AppstateGet>(p, &ApiCallOptions::default())
        .await
        .unwrap()
}

fn recents(op: RecentsOp, path: &str, alias: Option<&str>) -> AppstateSetParams {
    AppstateSetParams::Recents {
        op,
        path: path.into(),
        alias: alias.map(str::to_owned),
    }
}

#[test]
fn registers_exactly_its_methods_and_event() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let mut names: Vec<String> = APPSTATE_METHOD_NAMES
            .iter()
            .map(|n| (*n).to_owned())
            .collect();
        names.sort();
        assert_eq!(s.server.method_names(), names);
        assert_eq!(s.server.event_names(), ["appstate.changed"]);
        s.server.dispose().await;
    });
}

#[test]
fn recents_touch_mark_missing_remove_paths_with_spaces_windows_paths() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        support::advance(&s.clock, 1000).await;
        set(
            &s.client,
            recents(RecentsOp::Touch, "/home/zoë/my repo", Some("mine")),
        )
        .await
        .unwrap();
        set(
            &s.client,
            recents(RecentsOp::Touch, "C:\\Users\\Zoë\\repo", None),
        )
        .await
        .unwrap();
        set(
            &s.client,
            recents(RecentsOp::MarkMissing, "C:\\Users\\Zoë\\repo", None),
        )
        .await
        .unwrap();
        let AppstateGetResult::Recents { value } =
            get(&s.client, AppstateGetParams::Recents {}).await
        else {
            panic!("not recents");
        };
        assert_eq!(
            value
                .iter()
                .map(|r| (r.path.as_str(), r.missing))
                .collect::<Vec<_>>(),
            [("C:\\Users\\Zoë\\repo", true), ("/home/zoë/my repo", false)]
        );
        assert_eq!(value[1].alias.as_deref(), Some("mine"));
        set(
            &s.client,
            recents(RecentsOp::Remove, "/home/zoë/my repo", None),
        )
        .await
        .unwrap();
        let AppstateGetResult::Recents { value } =
            get(&s.client, AppstateGetParams::Recents {}).await
        else {
            panic!("not recents");
        };
        assert_eq!(value.len(), 1);
        s.server.dispose().await;
    });
}

#[test]
fn favourites_add_and_remove() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let fav = |op, path: &str| AppstateSetParams::Favourites {
            op,
            path: path.into(),
        };
        set(&s.client, fav(FavouritesOp::Add, "/a")).await.unwrap();
        set(&s.client, fav(FavouritesOp::Add, "/b")).await.unwrap();
        set(&s.client, fav(FavouritesOp::Remove, "/a"))
            .await
            .unwrap();
        let AppstateGetResult::Favourites { value } =
            get(&s.client, AppstateGetParams::Favourites {}).await
        else {
            panic!("not favourites");
        };
        assert_eq!(
            value.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["/b"]
        );
        s.server.dispose().await;
    });
}

#[test]
fn tabs_set_and_get() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let tab = |repo_path: &str, alias: Option<&str>, order, group: Option<&str>| OpenTab {
            repo_path: repo_path.into(),
            alias: alias.map(str::to_owned),
            worktree_group: group.map(str::to_owned),
            order,
            kind: OpenTabKind::Repo,
            view: None,
        };
        set(
            &s.client,
            AppstateSetParams::Tabs {
                op: TabsOp::Set,
                tabs: vec![
                    tab("/b", None, 1, None),
                    tab("/a", Some("A"), 0, Some("/a")),
                ],
                active: None,
            },
        )
        .await
        .unwrap();
        let AppstateGetResult::Tabs { value, active } =
            get(&s.client, AppstateGetParams::Tabs {}).await
        else {
            panic!("not tabs");
        };
        assert_eq!(
            value
                .iter()
                .map(|t| t.repo_path.as_str())
                .collect::<Vec<_>>(),
            ["/a", "/b"]
        );
        assert_eq!(active, None);
        s.server.dispose().await;
    });
}

/// Rust addition (F-020): tabs of every kind with the active tab, and the window document.
#[test]
fn tabs_with_kinds_and_an_active_tab_and_the_window_round_trip() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let of = |kind: OpenTabKind, path: &str| OpenTab {
            kind,
            ..OpenTab::repo(path, 0)
        };
        let sketch = OpenTab {
            view: Some(TabView {
                repo: None,
                imagination: Some(ImaginationTabView {
                    drawing: Some(".imagination/cart/drawing.json".into()),
                    page: 1,
                    zoom_milli: Some(1500),
                    rotation_mdeg: 0,
                    pan: [3, 4],
                }),
            }),
            ..of(OpenTabKind::Imagination, "/home/ana/shop")
        };
        let tabs = vec![
            of(OpenTabKind::Repo, "/home/ana/shop"),
            sketch,
            of(OpenTabKind::Folder, "/home/ana/notes"),
            of(OpenTabKind::Start, ""),
            of(OpenTabKind::Demo, ""),
        ];
        set(
            &s.client,
            AppstateSetParams::Tabs {
                op: TabsOp::Set,
                tabs: tabs.clone(),
                active: Some(2),
            },
        )
        .await
        .unwrap();
        let AppstateGetResult::Tabs { value, active } =
            get(&s.client, AppstateGetParams::Tabs {}).await
        else {
            panic!("not tabs");
        };
        let expected: Vec<OpenTab> = tabs
            .into_iter()
            .enumerate()
            .map(|(i, t)| OpenTab {
                order: i as u64,
                ..t
            })
            .collect();
        assert_eq!(value, expected);
        assert_eq!(active, Some(2));

        let AppstateGetResult::Window { geometry, layout } =
            get(&s.client, AppstateGetParams::Window {}).await
        else {
            panic!("not the window");
        };
        assert_eq!((geometry, layout), (None, WindowLayout::default()));
        let g = WindowGeometry {
            x: -100,
            y: 50,
            width: 1300,
            height: 850,
            mode: WindowMode::Maximized,
            display: None,
        };
        let l = WindowLayout {
            theme: ThemeName::Light,
            ..WindowLayout::default()
        };
        set(
            &s.client,
            AppstateSetParams::Window {
                op: WindowOp::Set,
                geometry: Some(g.clone()),
                layout: l.clone(),
            },
        )
        .await
        .unwrap();
        let AppstateGetResult::Window { geometry, layout } =
            get(&s.client, AppstateGetParams::Window {}).await
        else {
            panic!("not the window");
        };
        assert_eq!((geometry, layout), (Some(g), l));
        s.server.dispose().await;
    });
}

/// Rust addition (F-020): `appstate.changed` names the window document.
#[test]
fn appstate_changed_lists_window() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let got: Arc<Mutex<Vec<AppstateChangedPayload>>> = Arc::default();
        let into = Arc::clone(&got);
        let _sub = s
            .client
            .on::<events::AppstateChanged>(move |e| into.lock().unwrap().push(e.clone()));
        set(
            &s.client,
            AppstateSetParams::Window {
                op: WindowOp::Set,
                geometry: None,
                layout: WindowLayout {
                    left_open: false,
                    ..WindowLayout::default()
                },
            },
        )
        .await
        .unwrap();
        flush().await;
        assert_eq!(
            *got.lock().unwrap(),
            [AppstateChangedPayload {
                keys: vec![AppStateKey::Window]
            }]
        );
        s.server.dispose().await;
    });
}

/// Rust addition (F-148): `appstate.set whatsNew` then `appstate.get whatsNew`.
#[test]
fn whats_new_is_recorded_and_read_back() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let AppstateGetResult::WhatsNew { value } =
            get(&s.client, AppstateGetParams::WhatsNew {}).await
        else {
            panic!("not the record");
        };
        assert_eq!(value, None);
        let seen = WhatsNewSeen {
            build: "0.0.0+0123456789ab".into(),
            recorded_at: 1_700_000_000_000,
            entries: vec![SeenEntry {
                id: "fedcba9876543210".into(),
                content: "0123456789abcdef".into(),
            }],
            last_shown: vec!["fedcba9876543210".into()],
        };
        let got: Arc<Mutex<Vec<AppstateChangedPayload>>> = Arc::default();
        let into = Arc::clone(&got);
        let _sub = s
            .client
            .on::<events::AppstateChanged>(move |e| into.lock().unwrap().push(e.clone()));
        set(
            &s.client,
            AppstateSetParams::WhatsNew {
                op: WhatsNewOp::Record,
                value: seen.clone(),
            },
        )
        .await
        .unwrap();
        let AppstateGetResult::WhatsNew { value } =
            get(&s.client, AppstateGetParams::WhatsNew {}).await
        else {
            panic!("not the record");
        };
        assert_eq!(value, Some(seen));
        flush().await;
        assert_eq!(
            *got.lock().unwrap(),
            [AppstateChangedPayload {
                keys: vec![AppStateKey::WhatsNew]
            }]
        );
        s.server.dispose().await;
    });
}

#[test]
fn repo_ui_defaults_update_with_filters_invalid_values() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let repo_ui = || AppstateGetParams::RepoUi {
            repo_key: "/repo".into(),
        };
        let defaults = serde_json::to_value(get(&s.client, repo_ui()).await).unwrap();
        assert_eq!(defaults["key"], json!("repoUi"));
        assert_eq!(defaults["repoKey"], json!("/repo"));
        assert_eq!(defaults["value"]["initialCommitLimit"], json!(2000));
        let update = |patch: RepoUiPatchParam| AppstateSetParams::RepoUi {
            op: RepoUiOp::Update,
            repo_key: "/repo".into(),
            patch,
        };
        set(
            &s.client,
            update(RepoUiPatchParam {
                filters: Some(GraphFiltersParam {
                    hidden: Some(vec!["refs/heads/old".into()]),
                    soloed: Some(vec![]),
                    hide_tags: Some(true),
                    authors: Some(vec!["Zoë".into()]),
                    ..GraphFiltersParam::default()
                }),
                initial_commit_limit: Some(5000),
                hidden_refs: Some(vec!["refs/heads/old".into()]),
                soloed_refs: Some(vec![]),
                graph_columns: Some(vec![GraphColumn {
                    id: GraphColumnId::Graph,
                    visible: true,
                    width: Some(120),
                }]),
            }),
        )
        .await
        .unwrap();
        let updated = serde_json::to_value(get(&s.client, repo_ui()).await).unwrap();
        let value = &updated["value"];
        assert_eq!(value["initialCommitLimit"], json!(5000));
        assert_eq!(value["filters"]["hidden"], json!(["refs/heads/old"]));
        assert_eq!(value["filters"]["hideTags"], json!(true));
        assert_eq!(value["filters"]["authors"], json!(["Zoë"]));
        assert_eq!(value["graphColumns"][0]["id"], json!("graph"));
        assert_eq!(value["graphColumns"][0]["width"], json!(120));
        let low = set(
            &s.client,
            update(RepoUiPatchParam {
                initial_commit_limit: Some(3),
                ..RepoUiPatchParam::default()
            }),
        )
        .await;
        assert_eq!(low.unwrap_err().code, ErrorCode::InvalidArgument);
        let bad_ref = set(
            &s.client,
            update(RepoUiPatchParam {
                filters: Some(GraphFiltersParam {
                    hidden: Some(vec!["bad..ref".into()]),
                    ..GraphFiltersParam::default()
                }),
                ..RepoUiPatchParam::default()
            }),
        )
        .await;
        assert_eq!(bad_ref.unwrap_err().code, ErrorCode::InvalidArgument);
        s.server.dispose().await;
    });
}

#[test]
fn rejects_unknown_keys_and_operations() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        // Deliberately malformed parameters, as a buggy or hostile client could send them.
        let raw = |method: &str, params: serde_json::Value| {
            s.client
                .call_payload(method, Payload::Json(params), &ApiCallOptions::default())
        };
        let e = raw(
            "appstate.set",
            json!({ "key": "recents", "op": "add", "path": "/x" }),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        let e = raw("appstate.get", json!({ "key": "secrets" }))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.details["fields"], json!(["key"]));
        let e = raw("appstate.get", json!({ "key": "repoUi" }))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.details["fields"], json!(["repoKey"]));
        s.server.dispose().await;
    });
}

#[test]
fn forwards_appstate_changed() {
    run(|spawn| async move {
        let s = setup(&spawn).await;
        let got: Arc<Mutex<Vec<AppstateChangedPayload>>> = Arc::default();
        let into = Arc::clone(&got);
        let _sub = s
            .client
            .on::<events::AppstateChanged>(move |e| into.lock().unwrap().push(e.clone()));
        set(
            &s.client,
            AppstateSetParams::Favourites {
                op: FavouritesOp::Add,
                path: "/fav".into(),
            },
        )
        .await
        .unwrap();
        flush().await;
        assert_eq!(
            *got.lock().unwrap(),
            [AppstateChangedPayload {
                keys: vec![AppStateKey::Favourites]
            }]
        );
        s.server.dispose().await;
    });
}
