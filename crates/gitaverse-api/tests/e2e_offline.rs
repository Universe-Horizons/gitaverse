//! Port of `packages/api/src/__e2e__/offline.e2e.test.ts` (architecture.md §12): nothing in
//! the 0.1 flows calls `HttpClientPort` unless avatars are enabled. Every read and app-state
//! method runs against a real repository while a `FakeHttpClient` records requests.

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

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, AppstateGetParams, AppstateSetParams, AvatarsResolveParams,
    BlobInfoParams, BlobReadParams, CommitDetailsParams, CommitQueryParam, CommitsSearchParams,
    ConfigListParams, DiffCombinedSummaryParams, DiffFileParams, DiffSpecParam, DiffSummaryParams,
    GraphCloseParams, GraphFiltersParam, GraphLoadMoreParams, GraphOpenParams, GraphRowsParams,
    GraphSetFiltersParams, HistoryFileParams, IdentityParam, LoadCountParam, Method, NoParams,
    READ_METHOD_NAMES, RecentsOp, RefsEnrichParams, RepoIdParams, ReposOpenParams, methods,
};
use gitaverse_git_fixtures::{Repo, ScenarioName};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use support::e2e::{TransportKind, boot_core, must};
use support::run;

/// Calls a method and records its name.
struct Recorder<'a> {
    client: &'a ApiClient,
    called: Mutex<Vec<&'static str>>,
}

impl Recorder<'_> {
    async fn call<M: Method>(&self, params: M::Params) -> M::Result {
        self.called.lock().unwrap().push(M::NAME);
        must(
            self.client
                .call::<M>(params, &ApiCallOptions::default())
                .await,
        )
    }
}

fn repo_id(id: &str) -> RepoIdParams {
    RepoIdParams { repo_id: id.into() }
}

/// Calls every 0.1 method once; returns the names of the methods it called.
async fn every_flow(client: &ApiClient, repo: &Repo) -> Vec<&'static str> {
    let r = Recorder {
        client,
        called: Mutex::new(Vec::new()),
    };
    r.call::<methods::AppVersion>(NoParams {}).await;
    r.call::<methods::AppDoctor>(NoParams {}).await;
    let id = r
        .call::<methods::ReposOpen>(ReposOpenParams {
            path: repo.path().to_string_lossy().into_owned(),
            visibility: None,
        })
        .await
        .repo_id;
    r.call::<methods::ReposList>(NoParams {}).await;
    r.call::<methods::ReposCheck>(RepoIdParams {
        repo_id: id.clone(),
    })
    .await;
    let handle = r
        .call::<methods::GraphOpen>(GraphOpenParams {
            repo_id: id.clone(),
            initial_limit: Some(1),
            filters: None,
            order: None,
            layout: None,
        })
        .await;
    r.call::<methods::GraphRows>(GraphRowsParams {
        handle: handle.id.clone(),
        from: 0,
        to: 10,
    })
    .await;
    r.call::<methods::GraphLoadMore>(GraphLoadMoreParams {
        handle: handle.id.clone(),
        count: LoadCountParam::All,
    })
    .await;
    let next = r
        .call::<methods::GraphSetFilters>(GraphSetFiltersParams {
            handle: handle.id.clone(),
            filters: GraphFiltersParam {
                hide_tags: Some(true),
                ..GraphFiltersParam::default()
            },
        })
        .await;
    r.call::<methods::GraphClose>(GraphCloseParams { handle: next.id })
        .await;
    let refs = r.call::<methods::RefsList>(repo_id(&id)).await;
    r.call::<methods::RefsEnrich>(RefsEnrichParams {
        repo_id: id.clone(),
        refs: refs.local.iter().map(|x| x.name.clone()).collect(),
    })
    .await;
    r.call::<methods::StatusGet>(repo_id(&id)).await;
    let c = repo.oid("c").to_owned();
    let commit = || DiffSpecParam::Commit {
        oid: c.clone(),
        parent: None,
    };
    r.call::<methods::DiffSummary>(DiffSummaryParams {
        repo_id: id.clone(),
        spec: commit(),
        options: None,
    })
    .await;
    r.call::<methods::DiffFile>(DiffFileParams {
        repo_id: id.clone(),
        spec: commit(),
        path: "docs/guide.md".into(),
        options: None,
    })
    .await;
    r.call::<methods::DiffCombinedSummary>(DiffCombinedSummaryParams {
        repo_id: id.clone(),
        oids: vec![c.clone()],
        include_wip: true,
        options: None,
    })
    .await;
    let details = r
        .call::<methods::CommitDetails>(CommitDetailsParams {
            repo_id: id.clone(),
            oid: c.clone(),
        })
        .await;
    r.call::<methods::CommitsSearch>(CommitsSearchParams {
        repo_id: id.clone(),
        query: CommitQueryParam {
            text: Some("c".into()),
            ..CommitQueryParam::default()
        },
        cursor: None,
        limit: None,
    })
    .await;
    r.call::<methods::HistoryFile>(HistoryFileParams {
        repo_id: id.clone(),
        path: "README.md".into(),
        cursor: None,
        limit: None,
    })
    .await;
    r.call::<methods::BlobRead>(BlobReadParams {
        repo_id: id.clone(),
        rev: "HEAD".into(),
        path: "README.md".into(),
        max_bytes: None,
    })
    .await;
    r.call::<methods::BlobInfo>(BlobInfoParams {
        repo_id: id.clone(),
        rev: "HEAD".into(),
        path: "README.md".into(),
    })
    .await;
    r.call::<methods::ConfigList>(ConfigListParams {
        repo_id: Some(id.clone()),
    })
    .await;
    r.call::<methods::AvatarsResolve>(AvatarsResolveParams {
        identities: vec![
            IdentityParam {
                name: details.commit.author.name.clone(),
                email: details.commit.author.email.clone(),
            },
            IdentityParam {
                name: "Someone".into(),
                email: "someone@example.com".into(),
            },
        ],
    })
    .await;
    r.call::<methods::AppstateSet>(AppstateSetParams::Recents {
        op: RecentsOp::Touch,
        path: repo.path().to_string_lossy().into_owned(),
        alias: None,
    })
    .await;
    r.call::<methods::AppstateGet>(AppstateGetParams::Recents {})
        .await;
    r.call::<methods::ReposClose>(repo_id(&id)).await;
    r.called.into_inner().unwrap()
}

#[test]
fn no_http_request_during_the_0_1_flows_avatars_disabled() {
    run(|spawn| async move {
        let env = IsolatedGitEnv::new();
        let repo = Arc::new(ScenarioName::Basic.build(&env).unwrap());
        let core = boot_core(&repo, TransportKind::InProcess, false, &spawn).await;
        let called: BTreeSet<&str> = every_flow(&core.client, &repo).await.into_iter().collect();
        let mut expected: BTreeSet<&str> = READ_METHOD_NAMES.iter().copied().collect();
        expected.extend(["appstate.set", "appstate.get"]);
        assert_eq!(called, expected);
        assert!(core.http.requests().is_empty());
        core.dispose().await;
    });
}

#[test]
fn control_enabling_gravatar_does_reach_the_http_client() {
    run(|spawn| async move {
        let env = IsolatedGitEnv::new();
        let repo = Arc::new(ScenarioName::Basic.build(&env).unwrap());
        let core = boot_core(&repo, TransportKind::InProcess, true, &spawn).await;
        let o = ApiCallOptions::default();
        let id = must(
            core.client
                .call::<methods::ReposOpen>(
                    ReposOpenParams {
                        path: repo.path().to_string_lossy().into_owned(),
                        visibility: None,
                    },
                    &o,
                )
                .await,
        )
        .repo_id;
        let avatars = must(
            core.client
                .call::<methods::AvatarsResolve>(
                    AvatarsResolveParams {
                        identities: vec![IdentityParam {
                            name: "Someone".into(),
                            email: "someone@example.com".into(),
                        }],
                    },
                    &o,
                )
                .await,
        );
        // The fake answers unknown routes with a connection error: initials remain.
        assert_eq!(
            serde_json::to_value(&avatars.avatars[0]).unwrap()["kind"],
            serde_json::json!("initials")
        );
        assert!(!core.http.requests().is_empty());
        must(
            core.client
                .call::<methods::ReposClose>(repo_id(&id), &o)
                .await,
        );
        core.dispose().await;
    });
}
