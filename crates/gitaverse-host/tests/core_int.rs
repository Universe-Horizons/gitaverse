//! Port of `core.int.test.ts`: `create_core` against real git, real files and real watchers:
//! the end-to-end flows of the api package rerun through the CLI engines (over the core's own
//! in-process client and the channel transport), every read method once with an offline check,
//! the write engine composition, persistence and a shutdown that kills a hung git child.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "real-git tests: assertions"
)]

mod support;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use gitaverse_api::{ApiCallOptions, ApiClient, READ_METHOD_NAMES, Spawner};
use gitaverse_domain::RefName;
use gitaverse_git_fixtures::{
    CommitOptions, Repo, RepoFixture, SCENARIO_NAMES, ScenarioName, with_external_git,
};
use gitaverse_host::methods::{
    AppDoctor, AppVersion, AppstateGet, AppstateSet, AvatarsResolve, BlobInfo, BlobRead,
    CommitDetails, CommitsSearch, ConfigList, DiffCombinedSummary, DiffFile, DiffSummary,
    GraphClose, GraphLoadMore, GraphOpen, GraphSetFilters, HistoryFile, RefsEnrich, RefsList,
    ReposCheck, ReposClose, ReposList, ReposOpen, StatusGet,
};
use gitaverse_host::test_support::{
    RealCore, boot_real_core, git_path_of, isolated_os_env, must, must_err, temp_dir,
};
use gitaverse_host::{CoreOptions, DISPOSE_STEPS, create_core};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::BranchCreateOptions;
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::FakeHttpClient;
use serde_json::{Value, json};
use support::features::{TRANSPORT_KINDS, TransportKind, attach_client, parts};
use support::{
    call, code_of, eventually, graph_rows, label_names, lock, ok, run, send, sleep, status_triples,
};

async fn boot(
    iso: &IsolatedGitEnv,
    spawn: &Spawner,
    customize: impl FnOnce(&mut CoreOptions),
) -> RealCore {
    boot_real_core(parts(iso), Arc::clone(spawn), customize).await
}

async fn dispose(rc: RealCore) {
    rc.core.dispose().await;
    let _ = std::fs::remove_dir_all(&rc.app_data_dir);
}

/// The client of `kind`: the core's own one in process, or a new one over the channel transport.
fn client_of(rc: &RealCore, kind: TransportKind) -> (ApiClient, Option<gitaverse_kernel::Release>) {
    match kind {
        TransportKind::InProcess => (rc.core.client.clone(), None),
        TransportKind::Channel => {
            let (c, attachment) = attach_client(&rc.core, kind);
            (c, Some(attachment))
        }
    }
}

fn path_of(repo: &Repo) -> String {
    repo.path().to_string_lossy().into_owned()
}

fn basic(iso: &IsolatedGitEnv) -> gitaverse_git_fixtures::RepoFixtureBuilder {
    ScenarioName::Basic.apply(RepoFixture::in_env(iso))
}

// --- flows through createCore over each transport ------------------------------------------------

fn flow_writes_a_file_and_follows_it(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso)
            .commit(
                "u",
                CommitOptions::with_files([("dir with space/ñ ü.txt", "unicode\r\nline\r\n")]),
            )
            .build()
            .unwrap();
        let rc = boot(&iso, &spawn, |_| {}).await;
        let (client, _attachment) = client_of(&rc, kind);

        let changed: Arc<Mutex<Vec<Value>>> = Arc::default();
        let into = Arc::clone(&changed);
        let _sub = client.on::<gitaverse_host::events::RepoChanged>(move |e| {
            lock(&into).push(serde_json::to_value(e).unwrap());
        });
        let worktree_changes = || {
            lock(&changed)
                .iter()
                .filter(|e| {
                    e["areas"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|x| x == "worktree"))
                })
                .count()
        };
        let opened = ok(call::<ReposOpen>(&client, json!({ "path": path_of(&repo) })).await);
        assert_eq!(opened["info"]["worktree"], json!(path_of(&repo)));
        // The worktree watch arms after the open and then refreshes the worktree once.
        eventually(|| worktree_changes() > 0).await;
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        let handle =
            ok(call::<GraphOpen>(&client, json!({ "repoId": repo_id, "order": "topo" })).await);
        assert_eq!(handle["complete"], true);
        let rows = graph_rows(&client, handle["id"].as_str().unwrap(), 0, 50).await;
        assert_eq!(rows[0]["oid"], repo.oid("u"));
        assert!(label_names(&rows[0]).iter().any(|n| n == "main"));
        assert!(
            rows.iter()
                .any(|r| label_names(r).iter().any(|n| n == "feature"))
        );

        let clean = ok(call::<StatusGet>(&client, json!({ "repoId": repo_id })).await);
        assert_eq!(clean["entries"], json!([]));

        let seen = worktree_changes();
        repo.write_file("dir with space/ñ ü.txt", "changed\r\n")
            .unwrap();
        repo.write_file("brand new.txt", "new\n").unwrap();
        eventually(|| worktree_changes() > seen).await;
        assert_eq!(lock(&changed)[0]["repoId"], json!(repo_id));

        let dirty = ok(call::<StatusGet>(&client, json!({ "repoId": repo_id })).await);
        let triples = status_triples(&dirty);
        assert_eq!(
            triples,
            [
                ("dir with space/ñ ü.txt".into(), ".".into(), "M".into()),
                ("brand new.txt".into(), "?".into(), "?".into()),
            ]
        );
        let blob = ok(call::<BlobRead>(
            &client,
            json!({ "repoId": repo_id, "rev": "HEAD", "path": "dir with space/ñ ü.txt" }),
        )
        .await);
        assert_eq!(blob["text"]["content"], "unicode\r\nline\r\n");
        assert_eq!(blob["text"]["eol"], "crlf");
        let file = ok(call::<DiffFile>(
            &client,
            json!({ "repoId": repo_id, "spec": { "kind": "worktree" }, "path": "dir with space/ñ ü.txt" }),
        )
        .await);
        assert!(!file["hunks"].as_array().unwrap().is_empty());
        let history = ok(call::<HistoryFile>(
            &client,
            json!({ "repoId": repo_id, "path": "dir with space/ñ ü.txt" }),
        )
        .await);
        let oids: Vec<&str> = history["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["commit"]["oid"].as_str().unwrap())
            .collect();
        assert_eq!(oids, [repo.oid("u")]);
        dispose(rc).await;
    });
}

fn flow_graph_replaced_after_an_external_commit(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let rc = boot(&iso, &spawn, |_| {}).await;
        let (client, _attachment) = client_of(&rc, kind);
        let opened = ok(call::<ReposOpen>(&client, json!({ "path": path_of(&repo) })).await);
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        let handle = ok(call::<GraphOpen>(&client, json!({ "repoId": repo_id })).await);
        let handle_id = handle["id"].as_str().unwrap().to_owned();
        graph_rows(&client, &handle_id, 0, 10).await;
        let replaced: Arc<Mutex<Vec<Value>>> = Arc::default();
        let into = Arc::clone(&replaced);
        let _sub = client.on::<gitaverse_host::events::GraphReplaced>(move |e| {
            lock(&into).push(serde_json::to_value(e).unwrap());
        });
        sleep(300).await;
        with_external_git(&repo, |git| {
            git(&["commit", "--allow-empty", "-m", "external commit"])
        })
        .unwrap();
        eventually(|| !lock(&replaced).is_empty()).await;
        let event = lock(&replaced)[0].clone();
        assert_eq!(event["repoId"], json!(repo_id));
        assert_eq!(event["old"], json!(handle_id));
        let top = graph_rows(&client, event["new"]["id"].as_str().unwrap(), 0, 2).await;
        assert_eq!(top[0]["subject"], "external commit");
        let old = ok(client
            .call::<gitaverse_host::methods::GraphRows>(
                gitaverse_api::GraphRowsParams {
                    handle: handle_id,
                    from: 0,
                    to: 1,
                },
                &ApiCallOptions::default(),
            )
            .await);
        assert_eq!(old.count, 1);
        dispose(rc).await;
    });
}

fn flow_concurrent_requests_with_one_cancelled(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let rc = boot(&iso, &spawn, |_| {}).await;
        let (client, _attachment) = client_of(&rc, kind);
        let opened = ok(call::<ReposOpen>(&client, json!({ "path": path_of(&repo) })).await);
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        let o = ApiCallOptions::default();
        let token = CancellationToken::new();
        let cancelled_opts = ApiCallOptions {
            cancel: Some(token.clone()),
            ..ApiCallOptions::default()
        };
        let refs = send::<RefsList>(&client, json!({ "repoId": repo_id }), &o);
        let status = send::<StatusGet>(&client, json!({ "repoId": repo_id }), &o);
        let cancelled = send::<CommitsSearch>(
            &client,
            json!({ "repoId": repo_id, "query": { "refs": "all" } }),
            &cancelled_opts,
        );
        let graph = send::<GraphOpen>(&client, json!({ "repoId": repo_id }), &o);
        let diff = send::<DiffSummary>(
            &client,
            json!({ "repoId": repo_id, "spec": { "kind": "commit", "oid": repo.oid("c") } }),
            &o,
        );
        let details = send::<CommitDetails>(
            &client,
            json!({ "repoId": repo_id, "oid": repo.oid("b") }),
            &o,
        );
        token.cancel();
        let cancelled = cancelled.await;
        assert_eq!(code_of(&cancelled), ErrorCode::Cancelled);
        assert!(refs.await.is_ok());
        assert!(status.await.is_ok());
        assert!(graph.await.is_ok());
        assert!(diff.await.is_ok());
        assert!(details.await.is_ok());
        let listed = ok(call::<ReposList>(&client, json!({})).await);
        assert_eq!(listed["repos"].as_array().unwrap().len(), 1);
        dispose(rc).await;
    });
}

#[test]
fn flows_through_create_core_repos_open_graph_write_a_file_repo_changed_status_blob_diff_history() {
    for kind in TRANSPORT_KINDS {
        flow_writes_a_file_and_follows_it(kind);
    }
}

#[test]
fn flows_through_create_core_graph_replaced_after_an_external_commit_the_old_handle_keeps_answering()
 {
    for kind in TRANSPORT_KINDS {
        flow_graph_replaced_after_an_external_commit(kind);
    }
}

#[test]
fn flows_through_create_core_concurrent_requests_with_one_cancelled_the_connection_stays_healthy() {
    for kind in TRANSPORT_KINDS {
        flow_concurrent_requests_with_one_cancelled(kind);
    }
}

// --- the whole API against real repositories ------------------------------------------------------

#[test]
fn scenario_open_graph_refs_status_close() {
    for name in SCENARIO_NAMES {
        if name == ScenarioName::HooksReject {
            continue;
        }
        run(|spawn| async move {
            let iso = IsolatedGitEnv::new();
            let repo = name.apply(RepoFixture::in_env(&iso)).build().unwrap();
            let rc = boot(&iso, &spawn, |_| {}).await;
            let client = rc.core.client.clone();
            let opened = ok(call::<ReposOpen>(&client, json!({ "path": path_of(&repo) })).await);
            let repo_id = opened["repoId"].as_str().unwrap().to_owned();
            let handle = ok(call::<GraphOpen>(&client, json!({ "repoId": repo_id })).await);
            let total = handle["total"].as_u64().unwrap();
            if total > 0 {
                let rows = ok(client
                    .call::<gitaverse_host::methods::GraphRows>(
                        gitaverse_api::GraphRowsParams {
                            handle: handle["id"].as_str().unwrap().to_owned(),
                            from: 0,
                            to: total.min(100),
                        },
                        &ApiCallOptions::default(),
                    )
                    .await);
                assert!(rows.count > 0, "{name:?}");
            }
            ok(call::<RefsList>(&client, json!({ "repoId": repo_id })).await);
            if opened["info"]["isBare"] != true {
                ok(call::<StatusGet>(&client, json!({ "repoId": repo_id })).await);
            }
            ok(call::<ReposClose>(&client, json!({ "repoId": repo_id })).await);
            let listed = ok(call::<ReposList>(&client, json!({})).await);
            assert_eq!(listed["repos"], json!([]), "{name:?}");
            dispose(rc).await;
        });
    }
}

#[test]
fn every_read_method_once_no_http_request_is_made_offline_suite() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let http = Arc::new(FakeHttpClient::new());
        let h = Arc::clone(&http);
        let rc = boot(&iso, &spawn, move |o| o.overrides.http = Some(h as _)).await;
        let client = rc.core.client.clone();
        let called: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        macro_rules! c {
            ($m:ty, $p:expr) => {{
                lock(&called).insert(<$m as gitaverse_api::Method>::NAME.to_owned());
                ok(call::<$m>(&client, $p).await)
            }};
        }
        c!(AppVersion, json!({}));
        c!(AppDoctor, json!({}));
        let opened = c!(ReposOpen, json!({ "path": path_of(&repo) }));
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        c!(ReposList, json!({}));
        let check = c!(ReposCheck, json!({ "repoId": repo_id }));
        assert_eq!(check, json!({ "degraded": [] }));
        let handle = c!(GraphOpen, json!({ "repoId": repo_id, "initialLimit": 1 }));
        let handle_id = handle["id"].as_str().unwrap().to_owned();
        lock(&called).insert("graph.rows".to_owned());
        graph_rows(&client, &handle_id, 0, 10).await;
        c!(
            GraphLoadMore,
            json!({ "handle": handle_id, "count": "all" })
        );
        let next = c!(
            GraphSetFilters,
            json!({ "handle": handle_id, "filters": { "hideTags": true } })
        );
        c!(GraphClose, json!({ "handle": next["id"] }));
        let refs = c!(RefsList, json!({ "repoId": repo_id }));
        let names: Vec<Value> = refs["local"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].clone())
            .collect();
        c!(RefsEnrich, json!({ "repoId": repo_id, "refs": names }));
        c!(StatusGet, json!({ "repoId": repo_id }));
        let oid = repo.oid("c").to_owned();
        c!(
            DiffSummary,
            json!({ "repoId": repo_id, "spec": { "kind": "commit", "oid": oid } })
        );
        c!(
            DiffFile,
            json!({ "repoId": repo_id, "spec": { "kind": "commit", "oid": oid }, "path": "docs/guide.md" })
        );
        c!(
            DiffCombinedSummary,
            json!({ "repoId": repo_id, "oids": [oid], "includeWip": true })
        );
        let details = c!(CommitDetails, json!({ "repoId": repo_id, "oid": oid }));
        c!(
            CommitsSearch,
            json!({ "repoId": repo_id, "query": { "text": "c" } })
        );
        c!(
            HistoryFile,
            json!({ "repoId": repo_id, "path": "README.md" })
        );
        c!(
            BlobRead,
            json!({ "repoId": repo_id, "rev": "HEAD", "path": "README.md" })
        );
        c!(
            BlobInfo,
            json!({ "repoId": repo_id, "rev": "HEAD", "path": "README.md" })
        );
        c!(ConfigList, json!({ "repoId": repo_id }));
        c!(ConfigList, json!({}));
        let author = &details["commit"]["author"];
        c!(
            AvatarsResolve,
            json!({ "identities": [{ "name": author["name"], "email": author["email"] }] })
        );
        c!(
            AppstateSet,
            json!({ "key": "recents", "op": "touch", "path": path_of(&repo) })
        );
        c!(AppstateGet, json!({ "key": "recents" }));
        c!(ReposClose, json!({ "repoId": repo_id }));
        let mut expected: BTreeSet<String> =
            READ_METHOD_NAMES.iter().map(|n| (*n).to_owned()).collect();
        expected.insert("appstate.set".to_owned());
        expected.insert("appstate.get".to_owned());
        assert_eq!(*lock(&called), expected);
        assert!(http.requests().is_empty());
        dispose(rc).await;
    });
}

#[test]
fn opening_a_subdirectory_returns_the_session_of_its_repository() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso)
            .commit("d", CommitOptions::with_files([("a b/c d/e.txt", "x\n")]))
            .build()
            .unwrap();
        let rc = boot(&iso, &spawn, |_| {}).await;
        let c = &rc.core.client;
        let first = ok(call::<ReposOpen>(c, json!({ "path": path_of(&repo) })).await);
        let sub = repo.path().join("a b").join("c d");
        let second = ok(call::<ReposOpen>(c, json!({ "path": sub.to_string_lossy() })).await);
        assert_eq!(second["repoId"], first["repoId"]);
        let listed = ok(call::<ReposList>(c, json!({})).await);
        assert_eq!(listed["repos"].as_array().unwrap().len(), 1);
        dispose(rc).await;
    });
}

#[test]
fn errors_are_values_not_a_repository_missing_path_bad_ids() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let plain = temp_dir("ga-plain-");
        let rc = boot(&iso, &spawn, |_| {}).await;
        let c = &rc.core.client;
        let r = call::<ReposOpen>(c, json!({ "path": plain.to_string_lossy() })).await;
        assert_eq!(code_of(&r), ErrorCode::NotARepository);
        let r = call::<ReposOpen>(
            c,
            json!({ "path": plain.join("missing").to_string_lossy() }),
        )
        .await;
        assert_eq!(code_of(&r), ErrorCode::NotFound);
        let r = call::<StatusGet>(c, json!({ "repoId": "nope" })).await;
        assert!(matches!(
            code_of(&r),
            ErrorCode::NotFound | ErrorCode::InvalidArgument | ErrorCode::PreconditionFailed
        ));
        dispose(rc).await;
        let _ = std::fs::remove_dir_all(&plain);
    });
}

// --- composition ---------------------------------------------------------------------------------

#[test]
fn each_session_has_the_write_ports_a_branch_created_through_its_engine_shows_in_refs_list() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let rc = boot(&iso, &spawn, |_| {}).await;
        let opened =
            ok(call::<ReposOpen>(&rc.core.client, json!({ "path": path_of(&repo) })).await);
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        let session = rc
            .core
            .deps
            .registry
            .get(&gitaverse_domain::RepoId::parse(&repo_id).unwrap())
            .unwrap();
        let branch = session.engine.branch.clone().expect("write ports");
        let created = branch
            .create(
                &session.info,
                &BranchCreateOptions {
                    name: RefName::parse("refs/heads/made-by-core").unwrap(),
                    start_point: None,
                    checkout: false,
                    track: None,
                    force: false,
                },
                &CallOptions::default(),
            )
            .await;
        assert!(created.is_ok());
        let refs = ok(call::<RefsList>(&rc.core.client, json!({ "repoId": repo_id })).await);
        assert!(
            refs["local"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["name"] == "refs/heads/made-by-core")
        );
        dispose(rc).await;
    });
}

#[test]
fn app_state_survives_a_restart_on_the_same_app_data_directory() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let dir = temp_dir("ga-persist-");
        let d1 = dir.clone();
        let first = boot(&iso, &spawn, move |o| o.app_data_dir = Some(d1)).await;
        ok(call::<AppstateSet>(
            &first.core.client,
            json!({ "key": "recents", "op": "touch", "path": path_of(&repo), "alias": "my repo" }),
        )
        .await);
        first.core.dispose().await;
        let d2 = dir.clone();
        let second = boot(&iso, &spawn, move |o| o.app_data_dir = Some(d2)).await;
        let got = ok(call::<AppstateGet>(&second.core.client, json!({ "key": "recents" })).await);
        assert_eq!(got["key"], "recents");
        assert_eq!(got["value"][0]["path"], json!(path_of(&repo)));
        assert_eq!(got["value"][0]["alias"], "my repo");
        second.core.dispose().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn the_app_data_directory_defaults_to_the_environment_isolated_xdg_directory() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let env = isolated_os_env(iso.env(), iso.home());
        let mut o = CoreOptions::new(Arc::clone(&spawn));
        o.env = Some(Arc::clone(&env) as _);
        o.git_path = git_path_of(iso.git_program());
        o.sinks = Some(Vec::new());
        let core = must(create_core(o).await);
        let doctor = ok(call::<AppDoctor>(&core.client, json!({})).await);
        let dir = doctor["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "appData")
            .unwrap()["details"]["path"]
            .clone();
        let expected = gitaverse_ports::EnvPort::app_data_dir(&*env)
            .to_string_lossy()
            .into_owned();
        assert_eq!(dir, json!(expected));
        assert!(dir.as_str().unwrap().ends_with("gitaverse"));
        core.dispose().await;
    });
}

#[test]
fn git_not_found_for_a_git_path_that_does_not_exist() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let mut o = CoreOptions::new(Arc::clone(&spawn));
        o.env = Some(isolated_os_env(iso.env(), iso.home()) as _);
        o.git_path = Some(
            std::env::temp_dir()
                .join("definitely")
                .join("not")
                .join("git")
                .to_string_lossy()
                .into_owned(),
        );
        o.sinks = Some(Vec::new());
        let e = must_err(create_core(o).await);
        assert_eq!(e.code(), ErrorCode::GitNotFound);
    });
}

#[test]
fn dispose_closes_the_repositories_and_the_client_afterwards_fails_cleanly() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let rc = boot(&iso, &spawn, |_| {}).await;
        ok(call::<ReposOpen>(&rc.core.client, json!({ "path": path_of(&repo) })).await);
        assert_eq!(rc.core.deps.registry.list().len(), 1);
        rc.core.dispose().await;
        assert!(rc.core.deps.registry.list().is_empty());
        let steps: Vec<String> = DISPOSE_STEPS.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(rc.sink.steps(), steps);
        assert!(call::<ReposList>(&rc.core.client, json!({})).await.is_err());
        rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

/// Adapted from the `queries.graph.dispose` spy of `core.test.ts` `stops the app-state watcher
/// and the graph service`: a graph handle opened before dispose is closed by it. Nothing else
/// closes a handle (the registry closing the repository leaves the graph service's handles
/// alone), so the handle count dropping to 0 and `rows` answering `Stale` show that
/// `CommitGraphService::dispose` ran.
#[test]
fn dispose_stops_the_graph_service_and_closes_its_handles() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let rc = boot(&iso, &spawn, |_| {}).await;
        let client = rc.core.client.clone();
        let opened = ok(call::<ReposOpen>(&client, json!({ "path": path_of(&repo) })).await);
        let repo_id = opened["repoId"].as_str().unwrap().to_owned();
        let handle = ok(call::<GraphOpen>(&client, json!({ "repoId": repo_id })).await);
        let id = handle["id"].as_str().unwrap().to_owned();
        let graph = Arc::clone(&rc.core.deps.queries.graph);
        assert!(format!("{graph:?}").contains("handles: 1"), "{graph:?}");
        assert!(graph.rows(&id, 0, 1).is_ok());
        rc.core.dispose().await;
        assert!(format!("{graph:?}").contains("handles: 0"), "{graph:?}");
        assert!(format!("{graph:?}").contains("sessions: 0"), "{graph:?}");
        let after = graph.rows(&id, 0, 1).unwrap_err();
        assert_eq!(after.code(), ErrorCode::Stale);
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

/// Rust addition (adapted from the spies of `core.test.ts` `the server stops before the
/// registry, the registry before the pools`): with a repository open, the server step releases
/// the groups before the registry step closes the repository.
#[test]
fn the_server_stops_before_the_registry_closes_an_open_repository() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let calls: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let probe = Arc::clone(&calls);
        let rc = boot(&iso, &spawn, move |o| {
            o.groups.push(Box::new(move |_| {
                Ok(gitaverse_api::MethodGroup::builder("probe")
                    .on_start(move |_| {
                        gitaverse_kernel::Release::new(move || lock(&probe).push("server"))
                    })
                    .build())
            }));
        })
        .await;
        ok(call::<ReposOpen>(&rc.core.client, json!({ "path": path_of(&repo) })).await);
        let closed = Arc::clone(&calls);
        let _sub = rc.core.deps.registry.events.on(move |e| {
            if matches!(e, gitaverse_application::RegistryEvent::Closed { .. }) {
                lock(&closed).push("registry");
            }
        });
        rc.core.dispose().await;
        assert_eq!(*lock(&calls), ["server", "registry"]);
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

// --- shutdown with a hung git child (not on Windows) ---------------------------------------------

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(unix)]
#[test]
fn dispose_cancels_the_request_kills_the_child_and_returns_promptly() {
    use std::os::unix::fs::PermissionsExt;

    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let repo = basic(&iso).build().unwrap();
        let dir = temp_dir("ga-hang-");
        let script = dir.join("git");
        let pid_file = dir.join("pid");
        let real_git = which_git(&iso);
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then exec \"{}\" --version; fi\necho $$ > \"{}\"\nexec sleep 600\n",
                real_git,
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let s = script.to_string_lossy().into_owned();
        // Every git but `--version` hangs: the profiles' first read of the global identity
        // must not be the git process this test follows.
        let rc = boot(&iso, &spawn, move |o| {
            o.git_path = Some(s);
            o.overrides.features.global_git_config =
                Some(Arc::new(support::fake_host::EmptyGlobalGitConfig) as _);
        })
        .await;
        let pending = send::<ReposOpen>(
            &rc.core.client,
            json!({ "path": path_of(&repo) }),
            &ApiCallOptions::default(),
        );
        let pid = Arc::new(Mutex::new(0_u32));
        {
            let pid = Arc::clone(&pid);
            let pid_file = pid_file.clone();
            eventually(move || {
                let read = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|t| t.trim().parse::<u32>().ok());
                if let Some(p) = read {
                    *lock(&pid) = p;
                }
                read.is_some_and(|p| p > 0)
            })
            .await;
        }
        let pid = *lock(&pid);
        assert!(alive(pid));
        let started = std::time::Instant::now();
        rc.core.dispose().await;
        assert!(started.elapsed() < rc.core.limits.shutdown_grace);
        eventually(|| !alive(pid)).await;
        let answer = pending.await;
        assert!(answer.is_err());
        assert_eq!(rc.core.deps.scheduler.stats().running, 0);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&rc.app_data_dir);
    });
}

/// The fixture git as an absolute path (the script `exec`s it for `--version`).
#[cfg(unix)]
fn which_git(iso: &IsolatedGitEnv) -> String {
    if let Some(p) = git_path_of(iso.git_program()) {
        return p;
    }
    let out = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .envs(iso.env())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}
