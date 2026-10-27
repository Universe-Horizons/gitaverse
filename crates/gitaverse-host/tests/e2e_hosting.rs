//! Port of `__e2e__/hosting-flows.e2e.test.ts` (Round 2, 0.5): hosting through `create_core`
//! with the real GitHub and GitLab adapters, over both transports. The network is the mocked one
//! of `support/hosting_sim.rs`: recorded-shape payloads, pagination headers and scripted rate
//! limits. The repositories' remotes name github.com and gitlab.com; nothing is fetched from
//! them.
//!
//! Flows per provider: connect an account with a (fake) token, match the hosted remote, list
//! pull requests page by page, list issues, create a pull request, wait out a short rate limit
//! and surface a long one as a retryable error. Tokens never reach events, logs or results.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "real-git end-to-end tests: assertions, fixture repositories on disk"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gitaverse_api::Spawner;
use gitaverse_git_fixtures::{BranchOptions, CheckoutOptions, CommitOptions, Repo, RepoFixture};
use gitaverse_host::methods::{
    HostingAccountConnect, HostingAccountList, HostingIssueList, HostingProviderList,
    HostingPullCreate, HostingPullList, HostingRemoteList,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::{Value, json};
use support::features::{
    BootOptions, FeatureCore, TRANSPORT_KINDS, TransportKind, boot_feature_core,
};
use support::hosting_sim::{GITHUB_TOKEN, GITLAB_TOKEN, HostingNetwork, SeenRequest};
use support::{call, code_of, lock, ok, run};

struct Setup {
    f: FeatureCore,
    net: Arc<HostingNetwork>,
    _repo: Repo,
    repo_id: String,
}

impl Setup {
    fn id(&self) -> Value {
        json!(self.repo_id)
    }
}

/// A repository whose `origin` is `url`, a core whose HTTP is the mocked network.
async fn setup(iso: &IsolatedGitEnv, kind: TransportKind, spawn: &Spawner, url: &str) -> Setup {
    let net = HostingNetwork::new();
    let repo = RepoFixture::in_env(iso)
        .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
        .branch("feature/x", BranchOptions::checkout())
        .commit("x", CommitOptions::with_files([("x.txt", "x\n")]))
        .checkout("main", CheckoutOptions::default())
        .build()
        .unwrap();
    repo.git(&["remote", "add", "origin", url]).unwrap();
    let http = Arc::clone(&net);
    let f = boot_feature_core(
        iso,
        kind,
        spawn,
        BootOptions {
            events: vec!["account.connected", "circuit.opened"],
            ..BootOptions::default()
        },
        move |o| o.overrides.http = Some(http as _),
    )
    .await;
    let repo_id = f.open(repo.path()).await;
    Setup {
        f,
        net,
        _repo: repo,
        repo_id,
    }
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_in(&p));
        } else if p.is_file() {
            out.push(p);
        }
    }
    out
}

/// No file of the isolated HOME or the app data holds `token`; nor do events or logs.
fn expect_token_nowhere(iso: &IsolatedGitEnv, s: &Setup, token: &str) {
    for dir in [iso.home().to_path_buf(), s.f.app_data_dir.clone()] {
        for file in files_in(&dir) {
            let bytes = std::fs::read(&file).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(token),
                "{}",
                file.display()
            );
        }
    }
    let events: Vec<Value> = lock(&s.f.events)
        .iter()
        .map(|e| e.payload.clone())
        .collect();
    assert!(!serde_json::to_string(&events).unwrap().contains(token));
    assert!(!s.f.sink.records_json().contains(token));
}

fn numbers(page: &Value) -> Vec<u64> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["number"].as_u64().unwrap())
        .collect()
}

fn github_connect_list_create(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, "https://github.com/acme/app.git").await;
        let client = &s.f.client;

        let providers = ok(call::<HostingProviderList>(client, json!({})).await);
        let mut ids: Vec<&str> = providers["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap())
            .collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            [
                "azure",
                "bitbucketCloud",
                "bitbucketDc",
                "gitea",
                "github",
                "gitlab"
            ]
        );

        let account = ok(call::<HostingAccountConnect>(
            client,
            json!({ "providerId": "github", "token": GITHUB_TOKEN }),
        )
        .await)["account"]
            .clone();
        assert_eq!(account["providerId"], "github");
        assert_eq!(account["host"], "github.com");
        assert_eq!(account["login"], "ann");
        // The token lives in the (isolated, in-memory) credential store, never in documents.
        assert_eq!(s.f.credentials.len(), 1);

        let remotes = ok(call::<HostingRemoteList>(client, json!({ "repoId": s.id() })).await);
        let first = &remotes["remotes"][0];
        assert_eq!(first["remote"], "origin");
        assert_eq!(first["providerId"], "github");
        assert_eq!(first["repo"]["host"], "github.com");
        assert_eq!(first["repo"]["owner"], "acme");
        assert_eq!(first["repo"]["name"], "app");

        // Pagination: 5 open pull requests, 2 per page.
        let mut seen: Vec<u64> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut p = json!({ "repoId": s.id(), "perPage": 2 });
            if let Some(c) = &cursor {
                p["cursor"] = json!(c);
            }
            let page = ok(call::<HostingPullList>(client, p).await);
            seen.extend(numbers(&page));
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            pages += 1;
            if cursor.is_none() || pages >= 10 {
                break;
            }
        }
        assert_eq!(seen, [15, 14, 13, 12, 11]);
        assert_eq!(pages, 3);

        // Issues: the pull request the issues endpoint also returns is filtered out.
        let issues = ok(call::<HostingIssueList>(client, json!({ "repoId": s.id() })).await);
        assert_eq!(numbers(&issues), [7, 6]);

        // Create a pull request from the local branch.
        let created = ok(call::<HostingPullCreate>(
            client,
            json!({
                "repoId": s.id(),
                "title": "Add x",
                "body": "Adds x.txt",
                "branch": "feature/x",
                "base": "main",
            }),
        )
        .await)["pullRequest"]
            .clone();
        assert_eq!(created["title"], "Add x");
        assert_eq!(created["head"]["ref"], "feature/x");
        assert_eq!(created["base"]["ref"], "main");
        let post: Vec<SeenRequest> = s
            .net
            .github
            .requests()
            .into_iter()
            .filter(|r| r.method == "POST")
            .collect();
        assert_eq!(
            post,
            [SeenRequest {
                method: "POST".to_owned(),
                path: "/repos/acme/app/pulls".to_owned(),
                authorized: true,
            }]
        );
        assert!(s.net.github.requests().iter().all(|r| r.authorized));

        expect_token_nowhere(&iso, &s, GITHUB_TOKEN);
        s.f.dispose().await;
    });
}

fn github_rate_limits(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, "https://github.com/acme/app.git").await;
        let client = &s.f.client;
        ok(call::<HostingAccountConnect>(
            client,
            json!({ "providerId": "github", "token": GITHUB_TOKEN }),
        )
        .await);
        let is_list = |r: &support::hosting_sim::SimRequest| {
            r.method == "GET" && r.url.pathname == "/repos/acme/app/pulls"
        };

        s.net.github.fail_next(
            is_list,
            429,
            &[("retry-after", "1"), ("content-type", "application/json")],
            json!({ "message": "API rate limit exceeded" }),
            1,
        );
        let started = Instant::now();
        let page = ok(call::<HostingPullList>(client, json!({ "repoId": s.id() })).await);
        assert_eq!(page["items"].as_array().unwrap().len(), 5);
        assert!(started.elapsed().as_millis() >= 900);
        assert_eq!(
            s.net
                .github
                .requests()
                .iter()
                .filter(|r| r.path.starts_with("/repos/acme/app/pulls"))
                .count(),
            2
        );

        s.net.github.fail_next(
            is_list,
            403,
            &[
                ("x-ratelimit-remaining", "0"),
                ("retry-after", "3600"),
                ("content-type", "application/json"),
            ],
            json!({ "message": "API rate limit exceeded for user" }),
            1,
        );
        let limited = call::<HostingPullList>(client, json!({ "repoId": s.id() })).await;
        assert_eq!(code_of(&limited), ErrorCode::Io);
        let e = limited.unwrap_err();
        assert!(e.retryable);
        assert_eq!(e.details.get("reason"), Some(&json!("rateLimited")));
        assert_eq!(e.details.get("retryAfterMs"), Some(&json!(3_600_000)));
        s.f.dispose().await;
    });
}

fn github_refused_token(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, "https://github.com/acme/app.git").await;
        let client = &s.f.client;
        let wrong = "ghp_FAKEwrongTOKENfakeWRONGtoken009";
        let res = call::<HostingAccountConnect>(
            client,
            json!({ "providerId": "github", "token": wrong }),
        )
        .await;
        assert_eq!(code_of(&res), ErrorCode::AuthFailed);
        assert!(!format!("{res:?}").contains(wrong));
        assert_eq!(
            ok(call::<HostingAccountList>(client, json!({})).await)["accounts"],
            json!([])
        );
        assert_eq!(s.f.credentials.len(), 0);
        s.f.dispose().await;
    });
}

fn gitlab_flow(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, "https://gitlab.com/acme/app.git").await;
        let client = &s.f.client;
        let account = ok(call::<HostingAccountConnect>(
            client,
            json!({ "providerId": "gitlab", "token": GITLAB_TOKEN }),
        )
        .await)["account"]
            .clone();
        assert_eq!(account["providerId"], "gitlab");
        assert_eq!(account["host"], "gitlab.com");
        assert_eq!(account["login"], "ann");

        let first =
            ok(call::<HostingPullList>(client, json!({ "repoId": s.id(), "perPage": 3 })).await);
        assert_eq!(numbers(&first), [5, 4, 3]);
        assert!(!first["nextCursor"].is_null());
        let second = ok(call::<HostingPullList>(
            client,
            json!({ "repoId": s.id(), "perPage": 3, "cursor": first["nextCursor"] }),
        )
        .await);
        assert_eq!(numbers(&second), [2, 1]);
        assert!(second["nextCursor"].is_null());

        let issues = ok(call::<HostingIssueList>(client, json!({ "repoId": s.id() })).await);
        assert_eq!(numbers(&issues), [3]);

        s.net.gitlab.fail_next(
            |r| r.method == "POST",
            429,
            &[("retry-after", "1"), ("content-type", "application/json")],
            json!({ "message": "Retry later" }),
            1,
        );
        // A 429 means the request was not processed, so even the POST is retried after the wait.
        let started = Instant::now();
        let created = ok(call::<HostingPullCreate>(
            client,
            json!({
                "repoId": s.id(),
                "title": "Add x",
                "body": "Adds x.txt",
                "branch": "feature/x",
                "base": "main",
            }),
        )
        .await)["pullRequest"]
            .clone();
        assert!(started.elapsed().as_millis() >= 900);
        assert_eq!(created["number"], 6);
        assert_eq!(created["title"], "Add x");
        assert_eq!(created["head"]["ref"], "feature/x");
        assert_eq!(
            s.net
                .gitlab
                .requests()
                .iter()
                .filter(|r| r.method == "POST")
                .count(),
            2
        );
        assert_eq!(s.net.gitlab.pulls().len(), 6);
        expect_token_nowhere(&iso, &s, GITLAB_TOKEN);
        s.f.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn github_connects_lists_pull_requests_page_by_page_and_issues_creates_a_pull_request() {
    for kind in TRANSPORT_KINDS {
        github_connect_list_create(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn github_waits_out_a_short_rate_limit_a_long_one_is_a_retryable_io_error_with_the_wait() {
    for kind in TRANSPORT_KINDS {
        github_rate_limits(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn github_a_refused_token_is_auth_failed_and_stores_nothing() {
    for kind in TRANSPORT_KINDS {
        github_refused_token(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn gitlab_connects_pages_merge_requests_by_x_next_page_lists_issues_creates_one_rides_out_a_429() {
    for kind in TRANSPORT_KINDS {
        gitlab_flow(kind);
    }
}
