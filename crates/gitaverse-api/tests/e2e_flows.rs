//! Port of `packages/api/src/__e2e__/flows.e2e.test.ts`: end-to-end flows through every
//! transport on real repositories (see `support/e2e.rs`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "real-git end-to-end tests: assertions, fixture repositories on disk"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, BlobReadParams, CommitDetailsParams, CommitQueryParam, CommitsSearchParams,
    DiffFileParams, DiffSpecParam, DiffSummaryParams, GraphOpenParams, GraphRowsParams,
    HistoryFileParams, NoParams, RefsParam, RepoIdParams, ReposOpenParams, dto, events, methods,
};
use gitaverse_domain::ChangeArea;
use gitaverse_git_fixtures::{CommitOptions, Repo, RepoFixture, ScenarioName, with_external_git};
use gitaverse_kernel::CancellationToken;
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::{EventuallyOptions, eventually};
use support::e2e::{Core, TRANSPORT_KINDS, TransportKind, boot_core, must};
use support::run;

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn open(path: &std::path::Path) -> ReposOpenParams {
    ReposOpenParams {
        path: path.to_string_lossy().into_owned(),
        visibility: None,
    }
}

fn repo_id(id: &str) -> RepoIdParams {
    RepoIdParams { repo_id: id.into() }
}

fn graph_open(id: &str) -> GraphOpenParams {
    GraphOpenParams {
        repo_id: id.into(),
        initial_limit: None,
        filters: None,
        order: None,
        layout: None,
    }
}

async fn boot(repo: &Arc<Repo>, kind: TransportKind, spawn: &gitaverse_api::Spawner) -> Core {
    boot_core(repo, kind, false, spawn).await
}

async fn wait_for(pred: impl FnMut() -> bool) {
    eventually(pred, EventuallyOptions::default()).await;
}

fn flow_writes_a_file_and_follows_it(kind: TransportKind) {
    run(|spawn| async move {
        let env = IsolatedGitEnv::new();
        let repo = Arc::new(
            ScenarioName::Basic
                .apply(RepoFixture::in_env(&env))
                .commit(
                    "u",
                    CommitOptions::with_files([("dir with space/ñ ü.txt", "unicode\r\nline\r\n")]),
                )
                .build()
                .unwrap(),
        );
        let core = boot(&repo, kind, &spawn).await;
        let client = &core.client;
        let opened = must(
            client
                .call::<methods::ReposOpen>(open(repo.path()), &o())
                .await,
        );
        assert_eq!(
            opened.info.worktree.as_deref(),
            Some(repo.path().to_string_lossy().as_ref())
        );
        let handle = must(
            client
                .call::<methods::GraphOpen>(
                    GraphOpenParams {
                        order: Some(gitaverse_application::GraphOpenOrder::Topo),
                        ..graph_open(&opened.repo_id)
                    },
                    &o(),
                )
                .await,
        );
        assert!(handle.complete);
        let rows = must(
            client
                .call::<methods::GraphRows>(
                    GraphRowsParams {
                        handle: handle.id.clone(),
                        from: 0,
                        to: 50,
                    },
                    &o(),
                )
                .await,
        );
        let decoded = dto::graph_rows_from_dto(&rows);
        let head_oid = repo.oid("u").to_owned();
        assert_eq!(decoded[0].oid, head_oid);
        assert!(decoded[0].labels.iter().any(|l| l.name == "main"));
        assert!(
            decoded
                .iter()
                .any(|r| r.labels.iter().any(|l| l.name == "feature"))
        );
        let clean = must(
            client
                .call::<methods::StatusGet>(repo_id(&opened.repo_id), &o())
                .await,
        );
        assert!(clean.entries.is_empty());

        let changed: Arc<Mutex<Vec<gitaverse_api::RepoChangedPayload>>> = Arc::default();
        let into = Arc::clone(&changed);
        let _sub = client.on::<events::RepoChanged>(move |e| into.lock().unwrap().push(e.clone()));
        repo.write_file("dir with space/ñ ü.txt", "changed\r\n")
            .unwrap();
        repo.write_file("brand new.txt", "new\n").unwrap();
        core.s
            .emit_change(&["dir with space/ñ ü.txt", "brand new.txt"])
            .await;
        support::advance(&core.s.clock, 50).await;
        wait_for(|| !changed.lock().unwrap().is_empty()).await;
        let events = changed.lock().unwrap().clone();
        assert_eq!(events[0].repo_id, opened.repo_id);
        assert!(
            events
                .iter()
                .flat_map(|e| e.areas.clone())
                .any(|a| a == ChangeArea::Worktree)
        );

        let dirty = must(
            client
                .call::<methods::StatusGet>(repo_id(&opened.repo_id), &o())
                .await,
        );
        let entries: Vec<serde_json::Value> = dirty
            .entries
            .iter()
            .map(|e| serde_json::json!([e.path, e.index, e.worktree]))
            .collect();
        // git lists tracked changes before untracked files.
        assert_eq!(
            entries,
            [
                serde_json::json!(["dir with space/ñ ü.txt", ".", "M"]),
                serde_json::json!(["brand new.txt", "?", "?"]),
            ]
        );
        let blob = must(
            client
                .call::<methods::BlobRead>(
                    BlobReadParams {
                        repo_id: opened.repo_id.clone(),
                        rev: "HEAD".into(),
                        path: "dir with space/ñ ü.txt".into(),
                        max_bytes: None,
                    },
                    &o(),
                )
                .await,
        );
        let text = blob.text.unwrap();
        assert_eq!(text.content, "unicode\r\nline\r\n");
        assert_eq!(
            serde_json::to_value(text.eol).unwrap(),
            serde_json::json!("crlf")
        );
        let file = must(
            client
                .call::<methods::DiffFile>(
                    DiffFileParams {
                        repo_id: opened.repo_id.clone(),
                        spec: DiffSpecParam::Worktree {},
                        path: "dir with space/ñ ü.txt".into(),
                        options: None,
                    },
                    &o(),
                )
                .await,
        );
        assert!(!file.hunks.is_empty());
        let history = must(
            client
                .call::<methods::HistoryFile>(
                    HistoryFileParams {
                        repo_id: opened.repo_id.clone(),
                        path: "dir with space/ñ ü.txt".into(),
                        cursor: None,
                        limit: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            history
                .items
                .iter()
                .map(|h| h.commit.oid.clone())
                .collect::<Vec<_>>(),
            [head_oid]
        );
        core.dispose().await;
    });
}

fn flow_graph_replaced_after_an_external_commit(kind: TransportKind) {
    run(|spawn| async move {
        let env = IsolatedGitEnv::new();
        let repo = Arc::new(ScenarioName::Basic.build(&env).unwrap());
        let core = boot(&repo, kind, &spawn).await;
        let client = &core.client;
        let opened = must(
            client
                .call::<methods::ReposOpen>(open(repo.path()), &o())
                .await,
        );
        let handle = must(
            client
                .call::<methods::GraphOpen>(graph_open(&opened.repo_id), &o())
                .await,
        );
        let window = |h: &str, to| GraphRowsParams {
            handle: h.into(),
            from: 0,
            to,
        };
        must(
            client
                .call::<methods::GraphRows>(window(&handle.id, 10), &o())
                .await,
        );
        let replaced: Arc<Mutex<Vec<gitaverse_api::GraphReplacedPayload>>> = Arc::default();
        let into = Arc::clone(&replaced);
        let _sub =
            client.on::<events::GraphReplaced>(move |e| into.lock().unwrap().push(e.clone()));

        with_external_git(&repo, |git| {
            git(&["commit", "--allow-empty", "-m", "external commit"])
        })
        .unwrap();
        core.s
            .emit_change(&[".git/refs/heads/main", ".git/HEAD", ".git/logs/HEAD"])
            .await;
        core.graph.when_idle().await;
        wait_for(|| !replaced.lock().unwrap().is_empty()).await;

        let event = replaced.lock().unwrap()[0].clone();
        assert_eq!(
            (event.repo_id.as_str(), event.old.as_str()),
            (opened.repo_id.as_str(), handle.id.as_str())
        );
        assert_eq!(event.new.total, handle.total + 1);
        assert!(!event.anchors.is_empty());
        let top = dto::graph_rows_from_dto(&must(
            client
                .call::<methods::GraphRows>(window(&event.new.id, 1), &o())
                .await,
        ));
        assert_eq!(top[0].subject, "external commit");
        let old = must(
            client
                .call::<methods::GraphRows>(window(&handle.id, 1), &o())
                .await,
        );
        assert_eq!(old.count, 1);
        core.dispose().await;
    });
}

fn flow_concurrent_requests_with_one_cancelled(kind: TransportKind) {
    run(|spawn| async move {
        let env = IsolatedGitEnv::new();
        let repo = Arc::new(ScenarioName::Basic.build(&env).unwrap());
        let core = boot(&repo, kind, &spawn).await;
        let client = &core.client;
        let id = must(
            client
                .call::<methods::ReposOpen>(open(repo.path()), &o())
                .await,
        )
        .repo_id;
        let cancel = CancellationToken::new();
        let refs = client.call::<methods::RefsList>(repo_id(&id), &o());
        let status = client.call::<methods::StatusGet>(repo_id(&id), &o());
        let cancelled = client.call::<methods::CommitsSearch>(
            CommitsSearchParams {
                repo_id: id.clone(),
                query: CommitQueryParam {
                    refs: Some(RefsParam::All),
                    ..CommitQueryParam::default()
                },
                cursor: None,
                limit: None,
            },
            &ApiCallOptions {
                cancel: Some(cancel.clone()),
                ..ApiCallOptions::default()
            },
        );
        let graph = client.call::<methods::GraphOpen>(graph_open(&id), &o());
        let diff = client.call::<methods::DiffSummary>(
            DiffSummaryParams {
                repo_id: id.clone(),
                spec: DiffSpecParam::Commit {
                    oid: repo.oid("c").to_owned(),
                    parent: None,
                },
                options: None,
            },
            &o(),
        );
        let details = client.call::<methods::CommitDetails>(
            CommitDetailsParams {
                repo_id: id.clone(),
                oid: repo.oid("b").to_owned(),
            },
            &o(),
        );
        cancel.cancel();
        let e = cancelled.await.unwrap_err();
        assert_eq!(e.code, gitaverse_kernel::ErrorCode::Cancelled);
        assert!(refs.await.is_ok());
        assert!(status.await.is_ok());
        assert!(graph.await.is_ok());
        assert!(diff.await.is_ok());
        assert!(details.await.is_ok());
        // The connection is still healthy afterwards.
        assert_eq!(
            must(client.call::<methods::ReposList>(NoParams {}, &o()).await)
                .repos
                .len(),
            1
        );
        core.dispose().await;
    });
}

fn flow_events_are_scoped_to_connections_that_opened_the_repository(kind: TransportKind) {
    run(|spawn| async move {
        let env = IsolatedGitEnv::new();
        let repo = Arc::new(ScenarioName::Basic.build(&env).unwrap());
        let core = boot(&repo, kind, &spawn).await;
        let bystander = core.connect();
        must(
            core.client
                .call::<methods::ReposOpen>(open(repo.path()), &o())
                .await,
        );
        let mine: Arc<Mutex<usize>> = Arc::default();
        let theirs: Arc<Mutex<usize>> = Arc::default();
        let (m, t) = (Arc::clone(&mine), Arc::clone(&theirs));
        let _a = core
            .client
            .on::<events::RepoChanged>(move |_| *m.lock().unwrap() += 1);
        let _b = bystander.on::<events::RepoChanged>(move |_| *t.lock().unwrap() += 1);
        repo.write_file("README.md", "edited\n").unwrap();
        core.s.emit_change(&["README.md"]).await;
        support::advance(&core.s.clock, 50).await;
        wait_for(|| *mine.lock().unwrap() > 0).await;
        // Let the other connection's frames (if any) arrive before asserting none came.
        must(
            bystander
                .call::<methods::ReposList>(NoParams {}, &o())
                .await,
        );
        assert_eq!(*theirs.lock().unwrap(), 0);
        core.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn repos_open_graph_open_graph_rows_write_file_repo_changed_status_get() {
    for kind in TRANSPORT_KINDS {
        flow_writes_a_file_and_follows_it(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn graph_replaced_after_an_external_commit_the_old_handle_keeps_answering() {
    for kind in TRANSPORT_KINDS {
        flow_graph_replaced_after_an_external_commit(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn concurrent_requests_with_one_cancelled() {
    for kind in TRANSPORT_KINDS {
        flow_concurrent_requests_with_one_cancelled(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn events_are_scoped_to_connections_that_opened_the_repository() {
    for kind in TRANSPORT_KINDS {
        flow_events_are_scoped_to_connections_that_opened_the_repository(kind);
    }
}
