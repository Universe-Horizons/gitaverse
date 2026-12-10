//! Port of `packages/api/src/groups/read-methods.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "test code"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ApiLimits, ApiServer, ApiServerDeps,
    AvatarsResolveParams, BlobInfoParams, BlobReadParams, CommitDetailsParams, CommitQueryParam,
    CommitsSearchParams, ConfigListParams, DiffCombinedSummaryParams, DiffFileOptionsParam,
    DiffFileParams, DiffOptionsParam, DiffSpecParam, DiffSummaryParams, DoctorCheck, ErrorDto,
    GraphCloseParams, GraphFiltersParam, GraphLoadMoreParams, GraphOpenParams,
    GraphProgressPayload, GraphReplacedPayload, GraphRowsParams, GraphSetFiltersParams,
    HistoryFileParams, IdentityParam, InProcessTransport, LayoutParam, LoadCountParam,
    LogRecordDto, MessageDto, NoParams, PathspecParam, READ_METHOD_NAMES, ReadAvatars, ReadConfig,
    ReadDeps, ReadRegistry, ReadServices, RefsEnrichParams, RefsParam, RegistryChangedPayload,
    RepoChangedPayload, RepoIdParams, ReposOpenParams, Transport, dto, events, methods,
    read_methods,
};
use gitaverse_application::{
    AvatarRef, CommitGraphMaintenance, CommitGraphService, CommitGraphServiceDeps,
    DomainGraphLayout, GraphEvent, GraphOpenOptions, GraphOpenOrder, OpenOptions, RegistryEvent,
    RepoSummary, RepositorySession,
};
use gitaverse_application_testing::TestSessionOptions;
use gitaverse_domain::{
    ChangeArea, ConfigEntry, ConfigScope, Identity, Oid, RepoId, RepositoryInfo, WorkingTreeStatus,
};
use gitaverse_graph::{GraphFilters, LaneLayoutOptions};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, LogLevel, LogOptions,
    Message, RedactingSubscriber, Release, Result,
};
use gitaverse_ports::{GitEngine, NoopDisposer, StatusOptions, StatusPort};
use gitaverse_testing::read_model::{InMemoryReadModel, ReadModelMethod, ScenarioData};
use serde_json::json;
use support::read_rig::{ModelRepo, ReadRig, ReadRigOptions, read_rig, rich_scenario};
use support::{flush, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn oid_of(data: &ScenarioData, subject: &str) -> String {
    data.commits
        .iter()
        .find(|c| c.subject == subject)
        .unwrap_or_else(|| panic!("no commit {subject}"))
        .oid
        .to_string()
}

fn repo(repo_id: &str) -> RepoIdParams {
    RepoIdParams {
        repo_id: repo_id.into(),
    }
}

fn fields(e: &ErrorDto) -> serde_json::Value {
    e.details["fields"].clone()
}

fn collect<E: gitaverse_api::Event>(client: &ApiClient) -> (Arc<Mutex<Vec<E::Payload>>>, Release) {
    let got: Arc<Mutex<Vec<E::Payload>>> = Arc::default();
    let into = Arc::clone(&got);
    let release = client.on::<E>(move |e| into.lock().unwrap().push(e.clone()));
    (got, release)
}

async fn make(spawn: &gitaverse_api::Spawner) -> ReadRig {
    read_rig(spawn, ReadRigOptions::default()).await
}

fn graph_open(repo_id: &str) -> GraphOpenParams {
    GraphOpenParams {
        repo_id: repo_id.into(),
        initial_limit: None,
        filters: None,
        order: None,
        layout: None,
    }
}

fn rows(handle: &str, from: u64, to: u64) -> GraphRowsParams {
    GraphRowsParams {
        handle: handle.into(),
        from,
        to,
    }
}

// --- app.* ------------------------------------------------------------------------------------

#[test]
fn app_version_reports_name_version_and_protocol() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let v = r
            .client
            .call::<methods::AppVersion>(NoParams {}, &o())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(v).unwrap(),
            json!({ "name": "gitaverse", "version": "0.1.0-test", "protocol": 1 })
        );
        r.dispose().await;
    });
}

#[test]
fn app_doctor_reports_sessions_and_the_git_capabilities_by_default() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let report = r
            .client
            .call::<methods::AppDoctor>(NoParams {}, &o())
            .await
            .unwrap();
        assert_eq!(
            report
                .sessions
                .iter()
                .map(|s| s.id.clone())
                .collect::<Vec<_>>(),
            std::slice::from_ref(&r.repo_id)
        );
        let check = &report.checks[0];
        assert_eq!(check.id, format!("git:{}", r.repo_id));
        assert!(check.ok);
        assert_eq!(check.details.as_ref().unwrap()["version"], json!("2.43.0"));
        r.dispose().await;
    });
}

#[test]
fn app_doctor_uses_host_checks_and_propagates_their_failure() {
    run(|spawn| async move {
        let watcher = DoctorCheck {
            id: "watcher".into(),
            ok: false,
            message: MessageDto {
                key: "w".into(),
                fallback: "inotify limit".into(),
                params: None,
            },
            details: None,
        };
        let check = watcher.clone();
        let r = read_rig(
            &spawn,
            ReadRigOptions {
                deps: Some(Box::new(move |d: &mut ReadDeps| {
                    d.doctor = Some(Arc::new(move |_o| {
                        let check = check.clone();
                        Box::pin(async move { Ok(vec![check]) })
                    }));
                })),
                ..ReadRigOptions::default()
            },
        )
        .await;
        let report = r
            .client
            .call::<methods::AppDoctor>(NoParams {}, &o())
            .await
            .unwrap();
        assert_eq!(report.checks, [watcher]);
        r.dispose().await;
        let failing = read_rig(
            &spawn,
            ReadRigOptions {
                deps: Some(Box::new(|d: &mut ReadDeps| {
                    d.doctor = Some(Arc::new(|_o| {
                        Box::pin(async {
                            Err(AppError::new(
                                ErrorCode::GitNotFound,
                                Message::new("g", "no git"),
                            ))
                        })
                    }));
                })),
                ..ReadRigOptions::default()
            },
        )
        .await;
        let e = failing
            .client
            .call::<methods::AppDoctor>(NoParams {}, &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::GitNotFound);
        failing.dispose().await;
    });
}

// --- repositories -----------------------------------------------------------------------------

#[test]
fn repos_open_answers_id_info_and_summary_repos_list_lists_it() {
    run(|spawn| async move {
        let r = read_rig(
            &spawn,
            ReadRigOptions {
                open: false,
                ..ReadRigOptions::default()
            },
        )
        .await;
        let opened = r
            .client
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path: "/work/my repo".into(),
                    visibility: Some(gitaverse_application::SessionVisibility::Background),
                },
                &o(),
            )
            .await
            .unwrap();
        let session_id = r.s.session.id.to_string();
        assert_eq!(opened.repo_id, session_id);
        assert_eq!(opened.info.worktree.as_deref(), Some("/work/my repo"));
        assert!(!opened.info.is_bare);
        assert_eq!(
            serde_json::to_value(opened.info.object_format).unwrap(),
            json!("sha1")
        );
        assert_eq!(opened.summary.unwrap().id, session_id);
        let list = r
            .client
            .call::<methods::ReposList>(NoParams {}, &o())
            .await
            .unwrap();
        assert_eq!(
            list.repos.iter().map(|x| x.id.clone()).collect::<Vec<_>>(),
            [session_id]
        );
        r.dispose().await;
    });
}

#[test]
fn repos_open_with_an_empty_path_is_invalid_argument() {
    run(|spawn| async move {
        let r = read_rig(
            &spawn,
            ReadRigOptions {
                open: false,
                ..ReadRigOptions::default()
            },
        )
        .await;
        let e = r
            .client
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path: String::new(),
                    visibility: None,
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["path"]));
        r.dispose().await;
    });
}

#[test]
fn repos_close_closes_the_session_and_emits_registry_changed() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let (got, _sub) = collect::<events::RegistryChanged>(&r.client);
        r.client
            .call::<methods::ReposClose>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        flush().await;
        assert_eq!(
            *got.lock().unwrap(),
            [RegistryChangedPayload::Closed {
                repo_id: r.repo_id.clone()
            }]
        );
        let e = r
            .client
            .call::<methods::StatusGet>(repo(&r.repo_id), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(e.message.key, "error.api.repoNotOpen");
        r.dispose().await;
    });
}

#[test]
fn rejects_malformed_repository_ids() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let e = r
            .client
            .call::<methods::StatusGet>(repo("has space"), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["repoId"]));
        let e = r
            .client
            .call::<methods::RefsList>(repo("unknown-repo"), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        r.dispose().await;
    });
}

#[test]
fn every_read_and_app_state_method_refuses_non_objects() {
    // zod `z.object` refuses every non-object; serde would read a struct from an array of
    // positional fields (`["r1"]` as `{ repoId: "r1" }`), the strict decoding refuses it.
    run(|spawn| async move {
        let r = make(&spawn).await;
        let names = READ_METHOD_NAMES
            .iter()
            .chain(gitaverse_api::APPSTATE_METHOD_NAMES);
        for name in names {
            for bad in [
                json!(null),
                json!("x"),
                json!(3),
                json!(true),
                json!([]),
                json!([r.repo_id.clone()]),
                json!([r.repo_id.clone(), "origin", 1]),
            ] {
                let e = r
                    .client
                    .call_payload(name, gitaverse_api::Payload::Json(bad.clone()), &o())
                    .await
                    .expect_err(&format!("{name} accepted {bad}"));
                assert_eq!(e.code, ErrorCode::InvalidArgument, "{name} {bad}");
                assert_eq!(e.message.key, "error.api.invalidParams", "{name} {bad}");
                assert_eq!(fields(&e), json!(["(root)"]), "{name} {bad}");
            }
        }
        r.dispose().await;
    });
}

#[test]
fn forwards_registry_changed_for_repositories_opened_by_others() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let (got, _sub) = collect::<events::RegistryChanged>(&r.client);
        let summary = r.s.registry.list().remove(0);
        r.s.registry.events.emit(&RegistryEvent::Opened {
            summary: summary.clone(),
        });
        flush().await;
        assert_eq!(
            *got.lock().unwrap(),
            [RegistryChangedPayload::Opened {
                summary: dto::repo_summary(&summary)
            }]
        );
        r.dispose().await;
    });
}

// --- graph ------------------------------------------------------------------------------------

#[test]
fn graph_open_graph_rows_columnar_decodable_and_graph_close() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let h = r
            .client
            .call::<methods::GraphOpen>(
                GraphOpenParams {
                    order: Some(GraphOpenOrder::Topo),
                    ..graph_open(&r.repo_id)
                },
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(h.repo_id, r.repo_id);
        assert!(h.complete);
        assert_eq!(serde_json::to_value(h.order).unwrap(), json!("topo"));
        let window = r
            .client
            .call::<methods::GraphRows>(rows(&h.id, 0, 100), &o())
            .await
            .unwrap();
        let decoded = dto::graph_rows_from_dto(&window);
        assert_eq!(decoded.len() as u64, h.total);
        let synthetic = |kind: &str| {
            decoded.iter().any(|x| {
                x.synthetic
                    .as_ref()
                    .is_some_and(|s| serde_json::to_value(s).unwrap()["kind"] == json!(kind))
            })
        };
        assert!(synthetic("wip"));
        assert!(synthetic("stash"));
        let main = decoded
            .iter()
            .find(|x| x.labels.iter().any(|l| l.name == "main"))
            .unwrap();
        assert!(main.is_merge);
        assert_eq!(
            decoded
                .iter()
                .find(|x| x.subject == "Second commit")
                .unwrap()
                .author
                .as_ref()
                .unwrap()
                .name,
            "Bob Ünïcode"
        );
        r.client
            .call::<methods::GraphClose>(
                GraphCloseParams {
                    handle: h.id.clone(),
                },
                &o(),
            )
            .await
            .unwrap();
        let e = r
            .client
            .call::<methods::GraphRows>(rows(&h.id, 0, 1), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Stale);
        r.dispose().await;
    });
}

#[test]
fn applies_the_configured_window_limit_and_the_schema_bound() {
    run(|spawn| async move {
        let r = read_rig(
            &spawn,
            ReadRigOptions {
                limits: ApiLimits {
                    max_window_rows: 3,
                    ..ApiLimits::default()
                },
                ..ReadRigOptions::default()
            },
        )
        .await;
        let h = r
            .client
            .call::<methods::GraphOpen>(graph_open(&r.repo_id), &o())
            .await
            .unwrap();
        let call = |from, to| {
            r.client
                .call::<methods::GraphRows>(rows(&h.id, from, to), &o())
        };
        assert_eq!(call(1, 4).await.unwrap().count, 3);
        let e = call(0, 4).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.param("max"), Some(&json!(3)));
        let e = call(0, 1001).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["to"]));
        assert_eq!(
            call(5, 4).await.unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let e = r
            .client
            .call::<methods::GraphRows>(rows("graph-999", 0, 1), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        r.dispose().await;
    });
}

#[test]
fn graph_open_validates_filters_with_field_paths_and_applies_options() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let e = r
            .client
            .call::<methods::GraphOpen>(
                GraphOpenParams {
                    filters: Some(GraphFiltersParam {
                        hidden: Some(vec!["refs/heads/ok".into(), "bad..ref".into()]),
                        ..GraphFiltersParam::default()
                    }),
                    ..graph_open(&r.repo_id)
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["filters.hidden[1]"]));
        let tip = oid_of(&r.data, "Second commit");
        let h = r
            .client
            .call::<methods::GraphOpen>(
                GraphOpenParams {
                    initial_limit: Some(2),
                    order: Some(GraphOpenOrder::Date),
                    filters: Some(GraphFiltersParam {
                        soloed: Some(vec!["refs/heads/feature".into()]),
                        hide_stashes: Some(true),
                        hide_tags: Some(true),
                        hide_remotes: Some(true),
                        focus_head: Some(false),
                        authors: Some(vec!["Bob".into()]),
                        first_parent: Some(true),
                        hidden: None,
                    }),
                    layout: Some(LayoutParam {
                        compact: Some(true),
                        pinned_branch_tip: Some(tip),
                        max_lanes: Some(8),
                    }),
                    ..graph_open(&r.repo_id)
                },
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(serde_json::to_value(h.order).unwrap(), json!("date"));
        assert!(h.total <= 3);
        r.dispose().await;
    });
}

#[test]
fn graph_load_more_pages_and_emits_throttled_progress_to_the_opener() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let (progress, _sub) = collect::<events::GraphProgress>(&r.client);
        let h = r
            .client
            .call::<methods::GraphOpen>(
                GraphOpenParams {
                    initial_limit: Some(1),
                    ..graph_open(&r.repo_id)
                },
                &o(),
            )
            .await
            .unwrap();
        assert!(!h.complete);
        let more = r
            .client
            .call::<methods::GraphLoadMore>(
                GraphLoadMoreParams {
                    handle: h.id.clone(),
                    count: LoadCountParam::All,
                },
                &o(),
            )
            .await
            .unwrap();
        assert!(more.complete);
        assert!(more.total > h.total);
        flush().await;
        support::advance(&r.s.clock, 100).await;
        let last: GraphProgressPayload = progress.lock().unwrap().last().cloned().unwrap();
        assert_eq!(
            (last.repo_id.as_str(), last.handle.as_str(), last.complete),
            (r.repo_id.as_str(), h.id.as_str(), true)
        );
        let e = r
            .client
            .call::<methods::GraphLoadMore>(
                GraphLoadMoreParams {
                    handle: h.id.clone(),
                    count: LoadCountParam::Count(0),
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["count"]));
        r.dispose().await;
    });
}

#[test]
fn graph_set_filters_replaces_the_handle_unknown_handles_are_refused() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let h = r
            .client
            .call::<methods::GraphOpen>(graph_open(&r.repo_id), &o())
            .await
            .unwrap();
        let set = |handle: &str, filters: GraphFiltersParam| {
            r.client.call::<methods::GraphSetFilters>(
                GraphSetFiltersParams {
                    handle: handle.into(),
                    filters,
                },
                &o(),
            )
        };
        let next = set(
            &h.id,
            GraphFiltersParam {
                hidden: Some(vec!["refs/heads/feature".into()]),
                ..GraphFiltersParam::default()
            },
        )
        .await
        .unwrap();
        assert_ne!(next.id, h.id);
        assert_eq!(next.repo_id, r.repo_id);
        let e = set(&h.id, GraphFiltersParam::default()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Stale);
        let e = set("graph-404", GraphFiltersParam::default())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        let e = set(
            &next.id,
            GraphFiltersParam {
                soloed: Some(vec!["-bad".into()]),
                ..GraphFiltersParam::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        r.dispose().await;
    });
}

fn shared_graph(r: &ReadRig) -> Arc<CommitGraphService> {
    Arc::new(CommitGraphService::new(CommitGraphServiceDeps::new(
        DomainGraphLayout::factory(Arc::new(r.s.clock.clone())),
        Arc::new(CommitGraphMaintenance::new()),
        Arc::new(r.s.clock.clone()),
    )))
}

fn server_with_graph(
    r: &ReadRig,
    graph: &Arc<CommitGraphService>,
    spawn: &gitaverse_api::Spawner,
) -> ApiServer {
    let mut deps = ReadDeps::new(
        Arc::clone(&r.s.registry) as Arc<dyn ReadRegistry>,
        Arc::new(r.s.clock.clone()),
        "x",
    );
    deps.services = ReadServices {
        graph: Some(Arc::clone(graph)),
        ..ReadServices::default()
    };
    ApiServer::new(ApiServerDeps {
        groups: vec![read_methods(deps)],
        clock: Arc::new(r.s.clock.clone()),
        limits: ApiLimits::default(),
        spawn: Arc::clone(spawn),
    })
    .unwrap()
}

fn client_of(
    server: &ApiServer,
    spawn: &gitaverse_api::Spawner,
    keep: &mut Vec<Release>,
) -> ApiClient {
    let (c, t) = InProcessTransport::pair();
    keep.push(server.attach(t as Arc<dyn Transport>));
    ApiClient::new(
        c as Arc<dyn Transport>,
        ApiClientOptions::new(Arc::clone(spawn)),
    )
}

#[test]
fn a_handle_opened_outside_the_api_cannot_be_re_filtered_through_it() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let graph = shared_graph(&r);
        let server = server_with_graph(&r, &graph, &spawn);
        let direct = graph
            .open(
                &r.s.session,
                &GraphOpenOptions {
                    initial_limit: 10,
                    filters: GraphFilters::default(),
                    order: GraphOpenOrder::Auto,
                    layout: LaneLayoutOptions::default(),
                },
                &CallOptions::default(),
            )
            .await
            .unwrap();
        let mut keep = Vec::new();
        let client = client_of(&server, &spawn, &mut keep);
        let e = client
            .call::<methods::GraphSetFilters>(
                GraphSetFiltersParams {
                    handle: direct.id.clone(),
                    filters: GraphFiltersParam::default(),
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(e.message.key, "error.api.graphHandle");
        client.dispose();
        server.dispose().await;
        // A shared service is not disposed by the group.
        assert!(graph.handle(&direct.id).is_ok());
        graph.dispose();
        r.dispose().await;
    });
}

#[test]
fn forwards_graph_replaced_with_the_repository_id_and_anchors_scoped_to_watchers() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let graph = shared_graph(&r);
        let server = server_with_graph(&r, &graph, &spawn);
        let mut keep = Vec::new();
        let watcher = client_of(&server, &spawn, &mut keep);
        let other = client_of(&server, &spawn, &mut keep);
        watcher
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path: "/work/my repo".into(),
                    visibility: None,
                },
                &o(),
            )
            .await
            .unwrap();
        let h = watcher
            .call::<methods::GraphOpen>(graph_open(&r.repo_id), &o())
            .await
            .unwrap();
        let (got, _a) = collect::<events::GraphReplaced>(&watcher);
        let (other_got, _b) = collect::<events::GraphReplaced>(&other);
        let a = Oid::parse(&"a".repeat(40)).unwrap();
        let replacement = gitaverse_application::GraphHandle {
            id: "graph-next".into(),
            ..graph.handle(&h.id).unwrap()
        };
        graph.events.emit(&GraphEvent::Replaced {
            old: h.id.clone(),
            new: replacement.clone(),
            anchor_map: [(a.clone(), 4)].into_iter().collect(),
        });
        graph.events.emit(&GraphEvent::Replaced {
            old: "graph-unknown".into(),
            new: replacement.clone(),
            anchor_map: std::collections::BTreeMap::new(),
        });
        graph.events.emit(&GraphEvent::Progress {
            handle: "graph-unknown".into(),
            loaded: 1,
            complete: true,
        });
        flush().await;
        let expected: GraphReplacedPayload = serde_json::from_value(json!({
            "repoId": r.repo_id,
            "old": h.id,
            "new": dto::graph_handle(&replacement, &r.repo_id),
            "anchors": [{ "oid": a.to_string(), "row": 4 }],
        }))
        .unwrap();
        assert_eq!(*got.lock().unwrap(), [expected]);
        assert!(other_got.lock().unwrap().is_empty());
        watcher.dispose();
        other.dispose();
        server.dispose().await;
        graph.dispose();
        r.dispose().await;
    });
}

// --- refs, status, diffs, commits -------------------------------------------------------------

#[test]
fn refs_list_and_refs_enrich() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let refs = r
            .client
            .call::<methods::RefsList>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        assert_eq!(
            refs.local
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>(),
            ["refs/heads/feature", "refs/heads/main"]
        );
        assert_eq!(refs.remotes[0].remote, "origin");
        assert_eq!(
            refs.tags
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>(),
            ["refs/tags/v1.0.0"]
        );
        assert_eq!(refs.stashes.len(), 1);
        assert_eq!(refs.head.ref_name.as_deref(), Some("refs/heads/main"));
        let enrich = |refs: &[&str]| {
            r.client.call::<methods::RefsEnrich>(
                RefsEnrichParams {
                    repo_id: r.repo_id.clone(),
                    refs: refs.iter().map(|s| (*s).to_owned()).collect(),
                },
                &o(),
            )
        };
        enrich(&["refs/tags/v1.0.0", "refs/heads/feature"])
            .await
            .unwrap();
        let enriched = r
            .client
            .call::<methods::RefsList>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        assert_eq!(
            enriched.tags[0].annotation.as_ref().unwrap().subject,
            "release"
        );
        let e = enrich(&["not a ref"]).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["refs[0]"]));
        r.dispose().await;
    });
}

#[test]
fn status_get_reports_the_dirty_files() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let status = r
            .client
            .call::<methods::StatusGet>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        let entries: Vec<serde_json::Value> = status
            .entries
            .iter()
            .map(|e| json!([e.path, e.index, e.worktree]))
            .collect();
        assert_eq!(
            entries,
            [
                json!(["README.md", ".", "M"]),
                json!(["new file.txt", "?", "?"])
            ]
        );
        assert_eq!(
            serde_json::to_value(status.head.kind).unwrap(),
            json!("branch")
        );
        r.dispose().await;
    });
}

fn summary_of(repo_id: &str, spec: DiffSpecParam) -> DiffSummaryParams {
    DiffSummaryParams {
        repo_id: repo_id.into(),
        spec,
        options: None,
    }
}

#[test]
fn diff_summary_diff_file_with_words_crlf_and_diff_combined_summary() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let second = oid_of(&r.data, "Second commit");
        let summary = r
            .client
            .call::<methods::DiffSummary>(
                summary_of(
                    &r.repo_id,
                    DiffSpecParam::Commit {
                        oid: second.clone(),
                        parent: None,
                    },
                ),
                &o(),
            )
            .await
            .unwrap();
        let mut paths: Vec<String> = summary.files.iter().map(|f| f.path.clone()).collect();
        paths.sort();
        assert_eq!(paths, ["README.md", "bin.dat"]);
        let wip = r
            .client
            .call::<methods::DiffSummary>(
                DiffSummaryParams {
                    options: Some(DiffOptionsParam {
                        renames: Some(true),
                        context: Some(3),
                        ..DiffOptionsParam::default()
                    }),
                    ..summary_of(&r.repo_id, DiffSpecParam::Worktree {})
                },
                &o(),
            )
            .await
            .unwrap();
        assert!(wip.files.iter().any(|f| f.path == "README.md"));
        let file = |spec: DiffSpecParam, intraline: bool| {
            r.client.call::<methods::DiffFile>(
                DiffFileParams {
                    repo_id: r.repo_id.clone(),
                    spec,
                    path: "README.md".into(),
                    options: Some(DiffFileOptionsParam {
                        intraline: Some(intraline),
                        ..DiffFileOptionsParam::default()
                    }),
                },
                &o(),
            )
        };
        let with_words = file(
            DiffSpecParam::Commit {
                oid: second.clone(),
                parent: Some("first".into()),
            },
            true,
        )
        .await
        .unwrap();
        assert!(!with_words.hunks.is_empty());
        let no_words = file(DiffSpecParam::Head {}, false).await.unwrap();
        assert!(no_words.words.is_none());
        let combined = r
            .client
            .call::<methods::DiffCombinedSummary>(
                DiffCombinedSummaryParams {
                    repo_id: r.repo_id.clone(),
                    oids: vec![second.clone(), oid_of(&r.data, "a")],
                    include_wip: true,
                    options: None,
                },
                &o(),
            )
            .await
            .unwrap();
        assert!(
            combined
                .files
                .iter()
                .any(|f| f.path == "dir with space/ñ.txt")
        );
        let e = r
            .client
            .call::<methods::DiffCombinedSummary>(
                DiffCombinedSummaryParams {
                    repo_id: r.repo_id.clone(),
                    oids: vec![],
                    include_wip: false,
                    options: None,
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        r.dispose().await;
    });
}

#[test]
fn diff_specs_range_stash_index_commit_vs_worktree_and_explicit_parents() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let a = oid_of(&r.data, "a");
        let second = oid_of(&r.data, "Second commit");
        let specs = [
            DiffSpecParam::Range {
                from: a.clone(),
                to: "main".into(),
            },
            DiffSpecParam::Stash { index: 0 },
            DiffSpecParam::Index {},
            DiffSpecParam::CommitVsWorktree { oid: a.clone() },
            DiffSpecParam::Commit {
                oid: second.clone(),
                parent: Some(a.clone()),
            },
            DiffSpecParam::Commit {
                oid: second.clone(),
                parent: Some("all".into()),
            },
        ];
        for spec in specs {
            let res = r
                .client
                .call::<methods::DiffSummary>(summary_of(&r.repo_id, spec.clone()), &o())
                .await;
            assert!(res.is_ok(), "{spec:?}: {res:?}");
        }
        let e = r
            .client
            .call::<methods::DiffSummary>(
                summary_of(
                    &r.repo_id,
                    DiffSpecParam::Range {
                        from: "-x".into(),
                        to: "main".into(),
                    },
                ),
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(fields(&e), json!(["spec.from"]));
        let e = r
            .client
            .call::<methods::DiffSummary>(
                summary_of(
                    &r.repo_id,
                    DiffSpecParam::Commit {
                        oid: "abc".into(),
                        parent: None,
                    },
                ),
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(fields(&e), json!(["spec.oid"]));
        let e = r
            .client
            .call::<methods::DiffFile>(
                DiffFileParams {
                    repo_id: r.repo_id.clone(),
                    spec: DiffSpecParam::Head {},
                    path: "../etc/passwd".into(),
                    options: None,
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["path"]));
        r.dispose().await;
    });
}

#[test]
fn commit_details_with_trailers_and_co_authors() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let second = oid_of(&r.data, "Second commit");
        let details = r
            .client
            .call::<methods::CommitDetails>(
                CommitDetailsParams {
                    repo_id: r.repo_id.clone(),
                    oid: second,
                },
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(details.commit.subject, "Second commit");
        assert_eq!(
            serde_json::to_value(&details.co_authors).unwrap(),
            json!([{ "name": "Carol", "email": "carol@example.com" }])
        );
        assert!(details.refs.iter().any(|x| x.name == "refs/tags/v1.0.0"));
        let missing = r
            .client
            .call::<methods::CommitDetails>(
                CommitDetailsParams {
                    repo_id: r.repo_id.clone(),
                    oid: "f".repeat(40),
                },
                &o(),
            )
            .await;
        assert!(missing.is_err());
        r.dispose().await;
    });
}

fn search(repo_id: &str, query: CommitQueryParam) -> CommitsSearchParams {
    CommitsSearchParams {
        repo_id: repo_id.into(),
        query,
        cursor: None,
        limit: None,
    }
}

#[test]
fn commits_search_pages_with_a_cursor() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let all = || CommitQueryParam {
            refs: Some(RefsParam::All),
            ..CommitQueryParam::default()
        };
        let first = r
            .client
            .call::<methods::CommitsSearch>(
                CommitsSearchParams {
                    limit: Some(2),
                    ..search(&r.repo_id, all())
                },
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(first.items.len(), 2);
        assert!(first.next.is_some());
        let second = r
            .client
            .call::<methods::CommitsSearch>(
                CommitsSearchParams {
                    limit: Some(2),
                    cursor: first.next.clone(),
                    ..search(&r.repo_id, all())
                },
                &o(),
            )
            .await
            .unwrap();
        assert_ne!(second.items[0].oid, first.items[0].oid);
        let by_author = r
            .client
            .call::<methods::CommitsSearch>(
                search(
                    &r.repo_id,
                    CommitQueryParam {
                        authors: Some(vec!["Bob".into()]),
                        text: Some("Second".into()),
                        text_in: Some(vec![gitaverse_ports::CommitTextField::Message]),
                        grep_regex: Some(false),
                        refs: Some(RefsParam::Revs(vec!["main".into()])),
                        paths: Some(vec![
                            PathspecParam {
                                path: "README.md".into(),
                                magic: Some(gitaverse_ports::PathspecMagic::Literal),
                            },
                            PathspecParam {
                                path: ".".into(),
                                magic: None,
                            },
                        ]),
                        since: Some(0),
                        until: Some(1 << 40),
                        pickaxe: Some(gitaverse_api::PickaxeParam {
                            text: "world".into(),
                            regex: Some(false),
                        }),
                        sha_prefix: None,
                    },
                ),
                &o(),
            )
            .await
            .unwrap();
        assert!(by_author.next.is_none());
        let e = r
            .client
            .call::<methods::CommitsSearch>(
                search(
                    &r.repo_id,
                    CommitQueryParam {
                        sha_prefix: Some("xyz".into()),
                        ..CommitQueryParam::default()
                    },
                ),
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        let e = r
            .client
            .call::<methods::CommitsSearch>(
                search(
                    &r.repo_id,
                    CommitQueryParam {
                        refs: Some(RefsParam::Revs(vec!["--all".into()])),
                        ..CommitQueryParam::default()
                    },
                ),
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(fields(&e), json!(["query.refs[0]"]));
        let e = r
            .client
            .call::<methods::CommitsSearch>(
                CommitsSearchParams {
                    limit: Some(0),
                    ..search(&r.repo_id, CommitQueryParam::default())
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(fields(&e), json!(["limit"]));
        r.dispose().await;
    });
}

#[test]
fn history_file_pages_a_file_history() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let history = |limit: Option<u32>, cursor: Option<&str>| {
            r.client.call::<methods::HistoryFile>(
                HistoryFileParams {
                    repo_id: r.repo_id.clone(),
                    path: "README.md".into(),
                    cursor: cursor.map(str::to_owned),
                    limit,
                },
                &o(),
            )
        };
        let page = history(Some(1), None).await.unwrap();
        assert_eq!(page.items.len(), 1);
        assert!(page.next.is_some());
        let all = history(None, None).await.unwrap();
        assert!(all.items.len() > 1);
        assert!(all.next.is_none());
        let e = history(None, Some("garbage")).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        r.dispose().await;
    });
}

#[test]
fn blob_read_text_binary_byte_cap_and_blob_info() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let read = |path: &str, max_bytes: Option<u64>| {
            r.client.call::<methods::BlobRead>(
                BlobReadParams {
                    repo_id: r.repo_id.clone(),
                    rev: "main".into(),
                    path: path.into(),
                    max_bytes,
                },
                &o(),
            )
        };
        let text = read("dir with space/ñ.txt", None).await.unwrap();
        assert_eq!(text.text.as_ref().unwrap().content, "unicode\n");
        let bin = read("bin.dat", None).await.unwrap();
        assert_eq!(bin.bytes, [0, 1, 2, 0, 255]);
        assert!(bin.text.is_none());
        let capped = read("README.md", Some(3)).await.unwrap();
        assert!(capped.truncated);
        let info = r
            .client
            .call::<methods::BlobInfo>(
                BlobInfoParams {
                    repo_id: r.repo_id.clone(),
                    rev: "main".into(),
                    path: "bin.dat".into(),
                },
                &o(),
            )
            .await
            .unwrap();
        assert!(info.is_binary);
        assert_eq!(info.size, 5);
        assert_eq!(
            read("missing.txt", None).await.unwrap_err().code,
            ErrorCode::NotFound
        );
        let e = r
            .client
            .call::<methods::BlobInfo>(
                BlobInfoParams {
                    repo_id: r.repo_id.clone(),
                    rev: "-main".into(),
                    path: "x".into(),
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(fields(&e), json!(["rev"]));
        r.dispose().await;
    });
}

// --- config and avatars -----------------------------------------------------------------------

struct HostConfig;

impl ReadConfig for HostConfig {
    fn list<'a>(
        &'a self,
        _repo: Option<&'a RepositoryInfo>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        Box::pin(async {
            Ok(vec![ConfigEntry {
                key: "core.editor".into(),
                value: "vim".into(),
                scope: ConfigScope::Global,
                origin: "file:~/.gitconfig".into(),
            }])
        })
    }
}

#[test]
fn config_list_with_a_repository_with_a_host_reader_and_from_any_open_session() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let local = r
            .client
            .call::<methods::ConfigList>(
                ConfigListParams {
                    repo_id: Some(r.repo_id.clone()),
                },
                &o(),
            )
            .await
            .unwrap();
        assert!(
            local
                .entries
                .iter()
                .any(|e| e.key == "user.name" && e.value == "Zoë")
        );
        assert!(
            r.client
                .call::<methods::ConfigList>(ConfigListParams::default(), &o())
                .await
                .is_ok()
        );
        let hosted = read_rig(
            &spawn,
            ReadRigOptions {
                deps: Some(Box::new(|d: &mut ReadDeps| {
                    d.config = Some(Arc::new(HostConfig));
                })),
                ..ReadRigOptions::default()
            },
        )
        .await;
        let entries = hosted
            .client
            .call::<methods::ConfigList>(ConfigListParams::default(), &o())
            .await
            .unwrap()
            .entries;
        assert_eq!(
            serde_json::to_value(entries).unwrap(),
            json!([{ "key": "core.editor", "value": "vim", "scope": "global", "origin": "file:~/.gitconfig" }])
        );
        hosted.dispose().await;
        r.dispose().await;
    });
}

#[test]
fn config_list_without_any_repository_or_reader_is_unsupported() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        r.client
            .call::<methods::ReposClose>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        let e = r
            .client
            .call::<methods::ConfigList>(ConfigListParams::default(), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Unsupported);
        r.dispose().await;
    });
}

struct TestAvatars;

impl ReadAvatars for TestAvatars {
    fn resolve<'a>(
        &'a self,
        identity: &'a Identity,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<AvatarRef>> {
        Box::pin(async move {
            if identity.email == "fail@example.com" {
                return Err(AppError::cancelled());
            }
            Ok(AvatarRef::Image {
                url: format!("https://img/{}", identity.email),
                provider: "test".into(),
                initials: "Z".into(),
                color: 1,
            })
        })
    }
}

fn identities(list: &[(&str, &str)]) -> AvatarsResolveParams {
    AvatarsResolveParams {
        identities: list
            .iter()
            .map(|(name, email)| IdentityParam {
                name: (*name).into(),
                email: (*email).into(),
            })
            .collect(),
    }
}

#[test]
fn avatars_resolve_answers_initials_offline_and_uses_the_avatar_service_when_given() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let res = r
            .client
            .call::<methods::AvatarsResolve>(
                identities(&[("Zoë Ünïcode", "zoe@example.com"), ("", "x@example.com")]),
                &o(),
            )
            .await
            .unwrap();
        let kinds: Vec<serde_json::Value> = res
            .avatars
            .iter()
            .map(|a| serde_json::to_value(a).unwrap()["kind"].clone())
            .collect();
        assert_eq!(kinds, [json!("initials"), json!("initials")]);
        assert!(serde_json::to_value(&res.avatars[0]).unwrap()["initials"].is_string());
        let with_service = read_rig(
            &spawn,
            ReadRigOptions {
                deps: Some(Box::new(|d: &mut ReadDeps| {
                    d.avatars = Some(Arc::new(TestAvatars));
                })),
                ..ReadRigOptions::default()
            },
        )
        .await;
        let got = with_service
            .client
            .call::<methods::AvatarsResolve>(identities(&[("Z", "z@example.com")]), &o())
            .await
            .unwrap()
            .avatars;
        assert_eq!(
            serde_json::to_value(got).unwrap(),
            json!([{ "kind": "image", "url": "https://img/z@example.com", "provider": "test", "initials": "Z", "color": 1 }])
        );
        let e = with_service
            .client
            .call::<methods::AvatarsResolve>(identities(&[("F", "fail@example.com")]), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Cancelled);
        assert!(
            r.client
                .call::<methods::AvatarsResolve>(identities(&[]), &o())
                .await
                .unwrap()
                .avatars
                .is_empty()
        );
        with_service.dispose().await;
        r.dispose().await;
    });
}

// --- events -----------------------------------------------------------------------------------

#[test]
fn repo_changed_is_coalesced_and_only_reaches_connections_that_opened_the_repository() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let other = r.connect();
        let (got, _a) = collect::<events::RepoChanged>(&r.client);
        let (other_got, _b) = collect::<events::RepoChanged>(&other);
        r.s.read_model.as_ref().unwrap().mutate(|d| {
            let files = d.worktree_files.get_or_insert_with(Default::default);
            files.insert("README.md".into(), b"changed again\n".to_vec());
        });
        r.s.emit_change(&["README.md"]).await;
        r.s.emit_change(&[".git/index"]).await;
        support::advance(&r.s.clock, 50).await;
        let events: Vec<RepoChangedPayload> = got.lock().unwrap().clone();
        assert!(!events.is_empty());
        assert!(events.iter().all(|e| e.repo_id == r.repo_id));
        assert!(
            events
                .iter()
                .flat_map(|e| e.areas.clone())
                .any(|a| a == ChangeArea::Worktree)
        );
        assert!(other_got.lock().unwrap().is_empty());
        let status = r
            .client
            .call::<methods::StatusGet>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        assert!(status.entries.iter().any(|e| e.path == "README.md"));
        r.dispose().await;
    });
}

#[test]
fn log_events_reach_every_connection() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let other = r.connect();
        let (got, _sub) = collect::<events::Log>(&other);
        let sinks: [Arc<dyn gitaverse_kernel::LogSink>; 1] = [Arc::clone(&r.logs) as _];
        let logger = RedactingSubscriber::new(&sinks, Some(LogLevel::Trace), LogOptions::default());
        tracing::subscriber::with_default(logger, || {
            tracing::warn!(reason = "inotify", token = "abc", "watcher degraded");
            tracing::info!("below threshold");
        });
        flush().await;
        let got: Vec<LogRecordDto> = got.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        assert_eq!(serde_json::to_value(got[0].level).unwrap(), json!("warn"));
        assert_eq!(got[0].msg, "watcher degraded");
        assert_eq!(
            serde_json::Value::Object(got[0].fields.clone()),
            json!({ "reason": "inotify", "token": "[REDACTED]" })
        );
        r.dispose().await;
    });
}

#[test]
fn stopping_the_server_releases_the_group_subscriptions() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        let before = r.s.session.events.len();
        let registry_before = r.s.registry.events.len();
        r.server.dispose().await;
        assert!(r.s.session.events.len() < before);
        assert!(r.s.registry.events.len() < registry_before);
        r.app_state.dispose();
        r.s.dispose().await;
    });
}

// --- with a stub registry ---------------------------------------------------------------------

#[derive(Default)]
struct StubRegistry {
    events: EventBus<RegistryEvent>,
}

impl ReadRegistry for StubRegistry {
    fn open<'a>(
        &'a self,
        _path: &'a Path,
        _open: OpenOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RepositorySession>>> {
        Box::pin(async {
            Err(AppError::new(
                ErrorCode::NotARepository,
                Message::new("nar", "not a repository"),
            ))
        })
    }

    fn get(&self, _id: &RepoId) -> Option<Arc<RepositorySession>> {
        None
    }

    fn close<'a>(&'a self, _id: &'a RepoId, _opts: &'a CallOptions) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn list(&self) -> Vec<RepoSummary> {
        Vec::new()
    }

    fn events(&self) -> &EventBus<RegistryEvent> {
        &self.events
    }
}

#[test]
fn repos_open_propagates_not_a_repository_config_list_is_unsupported_doctor_has_no_checks() {
    run(|spawn| async move {
        let clock = gitaverse_testing::FakeClock::new();
        let mut deps = ReadDeps::new(
            Arc::new(StubRegistry::default()),
            Arc::new(clock.clone()),
            "9",
        );
        deps.app_name = Some("core".into());
        let server = ApiServer::new(ApiServerDeps {
            groups: vec![read_methods(deps)],
            clock: Arc::new(clock),
            limits: ApiLimits::default(),
            spawn: Arc::clone(&spawn),
        })
        .unwrap();
        let mut keep = Vec::new();
        let client = client_of(&server, &spawn, &mut keep);
        let e = client
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path: "C:\\Users\\me\\not a repo".into(),
                    visibility: None,
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotARepository);
        let e = client
            .call::<methods::ConfigList>(ConfigListParams::default(), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Unsupported);
        let doctor = client
            .call::<methods::AppDoctor>(NoParams {}, &o())
            .await
            .unwrap();
        assert!(doctor.checks.is_empty() && doctor.sessions.is_empty());
        let version = client
            .call::<methods::AppVersion>(NoParams {}, &o())
            .await
            .unwrap();
        assert_eq!(version.name, "core");
        client.dispose();
        server.dispose().await;
    });
}

#[test]
fn every_read_method_is_registered() {
    let clock = gitaverse_testing::FakeClock::new();
    let mut group = read_methods(ReadDeps::new(
        Arc::new(StubRegistry::default()),
        Arc::new(clock),
        "1",
    ));
    let mut names = group.method_names();
    names.sort_unstable();
    let mut expected = READ_METHOD_NAMES.to_vec();
    expected.sort_unstable();
    assert_eq!(names, expected);
    assert_eq!(group.method_names(), READ_METHOD_NAMES);
    let mut events = group.event_names();
    events.sort_unstable();
    assert_eq!(
        events,
        [
            "graph.progress",
            "graph.replaced",
            "log",
            "registry.changed",
            "repo.changed",
            "repo.degraded"
        ]
    );
    let start = group.take_start().unwrap();
    start(gitaverse_api::EventSink::discard()).release();
}

// --- failures and cancellation ----------------------------------------------------------------

#[test]
fn engine_errors_reach_the_client_redacted_with_their_code_and_retryability() {
    run(|spawn| async move {
        let r = make(&spawn).await;
        r.s.read_model.as_ref().unwrap().fail_next(
            ReadModelMethod::StatusStatus,
            AppError::new(
                ErrorCode::IndexLocked,
                Message::new("locked", "index.lock exists"),
            )
            .with_path(".git/index.lock")
            .with_stderr_tail("fatal: Unable to create index.lock")
            .with_cause_message("spawn details"),
        );
        let e = r
            .client
            .call::<methods::StatusGet>(repo(&r.repo_id), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::IndexLocked);
        assert!(e.retryable);
        assert_eq!(e.details["path"], json!(".git/index.lock"));
        assert!(!serde_json::to_string(&e).unwrap().contains("spawn details"));
        r.dispose().await;
    });
}

/// A status port that, once armed, waits for its call to be cancelled (TS stub `StatusService`).
struct GatedStatus {
    inner: Arc<dyn StatusPort>,
    armed: AtomicBool,
    seen: Mutex<Option<CancellationToken>>,
}

impl StatusPort for GatedStatus {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        if !self.armed.load(Ordering::SeqCst) {
            return self.inner.status(repo, status, opts);
        }
        self.seen
            .lock()
            .unwrap()
            .get_or_insert_with(|| opts.cancel.clone());
        let cancelled = opts.cancel.cancelled();
        Box::pin(async move { Err(cancelled.await) })
    }
}

async fn gated_rig(spawn: &gitaverse_api::Spawner) -> (ReadRig, Arc<GatedStatus>) {
    let data = rich_scenario();
    let model = Arc::new(InMemoryReadModel::new(&data));
    let mut engine = GitEngine::new(model.engine(), Arc::new(NoopDisposer));
    let gated = Arc::new(GatedStatus {
        inner: Arc::clone(&engine.status),
        armed: AtomicBool::new(false),
        seen: Mutex::new(None),
    });
    engine.status = Arc::clone(&gated) as Arc<dyn StatusPort>;
    let r = read_rig(
        spawn,
        ReadRigOptions {
            data: Some(data),
            session: Some(TestSessionOptions {
                read_model: Some(Arc::clone(&model).into()),
                engine: Some(engine),
                repo: Some(Arc::new(ModelRepo {
                    path: PathBuf::from("/work/my repo"),
                    model,
                })),
                ..TestSessionOptions::default()
            }),
            ..ReadRigOptions::default()
        },
    )
    .await;
    gated.armed.store(true, Ordering::SeqCst);
    (r, gated)
}

#[test]
fn a_client_abort_cancels_the_running_handler_the_service_sees_its_token_cancelled() {
    run(|spawn| async move {
        let (r, gated) = gated_rig(&spawn).await;
        let cancel = CancellationToken::new();
        let pending = r.client.call::<methods::StatusGet>(
            repo(&r.repo_id),
            &ApiCallOptions {
                cancel: Some(cancel.clone()),
                ..ApiCallOptions::default()
            },
        );
        flush().await;
        let seen = gated
            .seen
            .lock()
            .unwrap()
            .clone()
            .expect("the service was called");
        assert!(!seen.is_cancelled());
        cancel.cancel();
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Cancelled);
        flush().await;
        assert!(seen.is_cancelled());
        r.dispose().await;
    });
}

#[test]
fn a_server_side_deadline_answers_timeout() {
    run(|spawn| async move {
        let (r, _gated) = gated_rig(&spawn).await;
        let pending = r.client.call::<methods::StatusGet>(
            repo(&r.repo_id),
            &ApiCallOptions {
                timeout: Some(Duration::from_millis(1000)),
                ..ApiCallOptions::default()
            },
        );
        flush().await;
        support::advance(&r.s.clock, 1000).await;
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Timeout);
        r.dispose().await;
    });
}

#[test]
fn every_read_dto_reaches_a_json_client_unchanged() {
    // Rust addition: the read group over the channel transport (typed values become JSON at
    // the text boundary and decode back into their types).
    run(|spawn| async move {
        let r = make(&spawn).await;
        let (c, t) = gitaverse_api::ChannelTransport::pair();
        let _attached = r.server.attach(t as Arc<dyn Transport>);
        let client = ApiClient::new(
            c as Arc<dyn Transport>,
            ApiClientOptions::new(Arc::clone(&spawn)),
        );
        client
            .call::<methods::ReposOpen>(
                ReposOpenParams {
                    path: "/work/my repo".into(),
                    visibility: None,
                },
                &o(),
            )
            .await
            .unwrap();
        let typed = r
            .client
            .call::<methods::RefsList>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        let json = client
            .call::<methods::RefsList>(repo(&r.repo_id), &o())
            .await
            .unwrap();
        assert_eq!(typed, json);
        let h = client
            .call::<methods::GraphOpen>(graph_open(&r.repo_id), &o())
            .await
            .unwrap();
        let window = client
            .call::<methods::GraphRows>(rows(&h.id, 0, 100), &o())
            .await
            .unwrap();
        assert_eq!(window.count, h.total);
        let blob = client
            .call::<methods::BlobRead>(
                BlobReadParams {
                    repo_id: r.repo_id.clone(),
                    rev: "main".into(),
                    path: "bin.dat".into(),
                    max_bytes: None,
                },
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(blob.bytes, [0, 1, 2, 0, 255]);
        client.dispose();
        r.dispose().await;
    });
}

/// The run-time half of `api.type.test.ts`: the read and app-state groups together serve
/// exactly the method and event markers of this crate, once each.
#[test]
fn the_groups_together_implement_exactly_the_method_and_event_markers() {
    use gitaverse_api::{APPSTATE_EVENT_NAMES, APPSTATE_METHOD_NAMES, Event, READ_EVENT_NAMES};
    let markers = [
        <methods::AppVersion as gitaverse_api::Method>::NAME,
        <methods::AppDoctor as gitaverse_api::Method>::NAME,
        <methods::ReposOpen as gitaverse_api::Method>::NAME,
        <methods::ReposClose as gitaverse_api::Method>::NAME,
        <methods::ReposList as gitaverse_api::Method>::NAME,
        <methods::ReposCheck as gitaverse_api::Method>::NAME,
        <methods::GraphOpen as gitaverse_api::Method>::NAME,
        <methods::GraphRows as gitaverse_api::Method>::NAME,
        <methods::GraphLoadMore as gitaverse_api::Method>::NAME,
        <methods::GraphSetFilters as gitaverse_api::Method>::NAME,
        <methods::GraphClose as gitaverse_api::Method>::NAME,
        <methods::RefsList as gitaverse_api::Method>::NAME,
        <methods::RefsEnrich as gitaverse_api::Method>::NAME,
        <methods::StatusGet as gitaverse_api::Method>::NAME,
        <methods::DiffSummary as gitaverse_api::Method>::NAME,
        <methods::DiffFile as gitaverse_api::Method>::NAME,
        <methods::DiffCombinedSummary as gitaverse_api::Method>::NAME,
        <methods::CommitDetails as gitaverse_api::Method>::NAME,
        <methods::CommitsSearch as gitaverse_api::Method>::NAME,
        <methods::HistoryFile as gitaverse_api::Method>::NAME,
        <methods::BlobRead as gitaverse_api::Method>::NAME,
        <methods::BlobInfo as gitaverse_api::Method>::NAME,
        <methods::ConfigList as gitaverse_api::Method>::NAME,
        <methods::AvatarsResolve as gitaverse_api::Method>::NAME,
        <methods::AppstateGet as gitaverse_api::Method>::NAME,
        <methods::AppstateSet as gitaverse_api::Method>::NAME,
    ];
    let declared: Vec<&str> = READ_METHOD_NAMES
        .iter()
        .chain(APPSTATE_METHOD_NAMES)
        .copied()
        .collect();
    assert_eq!(markers.to_vec(), declared);
    let event_markers = [
        events::RepoChanged::NAME,
        events::RepoDegraded::NAME,
        events::GraphReplaced::NAME,
        events::GraphProgress::NAME,
        events::RegistryChanged::NAME,
        events::Log::NAME,
        events::AppstateChanged::NAME,
    ];
    let declared: Vec<&str> = READ_EVENT_NAMES
        .iter()
        .chain(APPSTATE_EVENT_NAMES)
        .copied()
        .collect();
    assert_eq!(event_markers.to_vec(), declared);
    run(|spawn| async move {
        let r = make(&spawn).await;
        let mut served = r.server.method_names();
        served.sort();
        let mut expected: Vec<String> = markers.iter().map(|m| (*m).to_owned()).collect();
        expected.sort();
        assert_eq!(served, expected);
        r.dispose().await;
    });
}
