//! Port of `repos.test.ts` (the provider-level cases; `validateRepoName` is tested next to the
//! code in `src/repos_tests.rs`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use gitaverse_ports::{
    HostedAffiliation, HostedForkSpec, HostedPageQuery, HostedRepoId, HostedRepoQuery,
    HostedRepoSpec, HostingProviderPort,
};
use serde_json::json;
use smol::block_on;
use support::fake_azure::{COLLECTION_ID, FORK_ID, PROJECT_ID, REPO_ID};
use support::{Make, code, detail, make_harness, must, none, reason, repo, repo_named};

fn owner_query(owner: &str) -> HostedRepoQuery {
    HostedRepoQuery {
        owner: Some(owner.into()),
        ..HostedRepoQuery::default()
    }
}

fn fork_spec(owner: Option<&str>, name: Option<&str>) -> HostedForkSpec {
    HostedForkSpec {
        owner: owner.map(str::to_owned),
        name: name.map(str::to_owned),
    }
}

fn spec() -> HostedRepoSpec {
    HostedRepoSpec {
        name: "fresh".into(),
        owner: Some("acme/Web".into()),
        private: true,
        ..HostedRepoSpec::default()
    }
}

#[test]
fn maps_a_repository_with_credentials_stripped_from_the_clone_url() {
    block_on(async {
        let h = make_harness();
        let r = must(h.provider.repo(&repo(), &none()).await);
        assert_eq!(r.id, repo());
        assert!(r.private);
        assert!(!r.fork);
        assert_eq!(r.parent, None);
        assert_eq!(r.default_branch.as_deref(), Some("main"));
        assert_eq!(r.web_url, "https://dev.azure.com/acme/Web/_git/app");
        assert_eq!(r.https_clone_url, "https://dev.azure.com/acme/Web/_git/app");
        assert_eq!(
            r.ssh_clone_url.as_deref(),
            Some("git@ssh.dev.azure.com:v3/acme/Web/app")
        );
    });
}

#[test]
fn knows_forks_and_their_parent() {
    block_on(async {
        let h = make_harness();
        let r = must(h.provider.repo(&repo_named("app-fork"), &none()).await);
        assert!(r.fork);
        assert_eq!(r.parent, Some(repo()));
    });
}

#[test]
fn reports_missing_repositories_and_wrong_projects_as_not_found() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            code(&h.provider.repo(&repo_named("nope"), &none()).await),
            "NotFound"
        );
        let wrong = HostedRepoId {
            owner: "acme/Nope".into(),
            ..repo()
        };
        assert_eq!(code(&h.provider.repo(&wrong, &none()).await), "NotFound");
    });
}

#[test]
fn rejects_owners_that_are_not_organization_project() {
    block_on(async {
        let h = make_harness();
        let bad = HostedRepoId {
            owner: "acme".into(),
            ..repo()
        };
        assert_eq!(
            code(&h.provider.repo(&bad, &none()).await),
            "InvalidArgument"
        );
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn lists_the_repositories_of_an_organization_sorted_with_the_project_in_the_owner() {
    block_on(async {
        let h = make_harness();
        let page = must(h.provider.repos(&owner_query("acme"), &none()).await);
        let names: Vec<String> = page
            .items
            .iter()
            .map(|r| format!("{}/{}", r.id.owner, r.id.name))
            .collect();
        assert_eq!(names, ["acme/Web/app", "acme/Web/app-fork"]);
        assert_eq!(page.next_cursor, None);
        assert_eq!(h.azure.log()[0].path, "/acme/_apis/git/repositories");
    });
}

#[test]
fn lists_the_repositories_of_one_project() {
    block_on(async {
        let h = make_harness();
        must(h.provider.repos(&owner_query("acme/Web"), &none()).await);
        assert_eq!(h.azure.log()[0].path, "/acme/Web/_apis/git/repositories");
    });
}

#[test]
fn enumerates_the_user_organizations_when_no_owner_is_given() {
    block_on(async {
        let h = make_harness();
        let query = HostedRepoQuery {
            affiliation: Some(HostedAffiliation::Member),
            ..HostedRepoQuery::default()
        };
        let page = must(h.provider.repos(&query, &none()).await);
        assert_eq!(page.items.len(), 2);
        let paths: Vec<String> = h.azure.log().iter().map(|l| l.path.clone()).collect();
        assert_eq!(
            paths,
            [
                "/_apis/connectionData",
                "/_apis/accounts",
                "/acme/_apis/git/repositories"
            ]
        );
        assert_eq!(
            h.azure.log()[1].q("memberId"),
            Some("55555555-5555-4555-8555-555555555555")
        );
    });
}

#[test]
fn skips_organizations_the_token_cannot_read_but_fails_on_other_errors() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |_, p| p == "/_apis/accounts",
            200,
            r#"{"value":[{"accountName":"locked"},{"accountName":"acme"}]}"#,
            true,
        );
        h.azure.inject_status(
            |_, p| p == "/locked/_apis/git/repositories",
            401,
            r#"{"message":"no"}"#,
            true,
        );
        let all = HostedRepoQuery::default();
        assert_eq!(must(h.provider.repos(&all, &none()).await).items.len(), 2);
        let e = make_harness();
        e.azure.inject_status(
            |_, p| p == "/acme/_apis/git/repositories",
            500,
            r#"{"message":"boom"}"#,
            true,
        );
        e.azure.inject_status(
            |_, p| p == "/acme/_apis/git/repositories",
            500,
            r#"{"message":"boom"}"#,
            false,
        );
        assert_eq!(code(&e.provider.repos(&all, &none()).await), "Io");
    });
}

#[test]
fn filters_by_search_text_and_pages_with_a_cursor() {
    block_on(async {
        let h = make_harness();
        let search = HostedRepoQuery {
            search: Some("FORK".into()),
            ..owner_query("acme")
        };
        let names: Vec<String> = must(h.provider.repos(&search, &none()).await)
            .items
            .into_iter()
            .map(|r| r.id.name)
            .collect();
        assert_eq!(names, ["app-fork"]);
        let paged = |cursor: Option<&str>| HostedRepoQuery {
            page: HostedPageQuery {
                cursor: cursor.map(str::to_owned),
                per_page: Some(1),
            },
            ..owner_query("acme")
        };
        let first = must(h.provider.repos(&paged(None), &none()).await);
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.next_cursor.as_deref(), Some("skip:1"));
        let second = must(h.provider.repos(&paged(Some("skip:1")), &none()).await);
        assert_eq!(second.items[0].id.name, "app-fork");
        assert_eq!(second.next_cursor, None);
        let bogus = HostedRepoQuery {
            page: HostedPageQuery {
                cursor: Some("bogus".into()),
                per_page: None,
            },
            ..owner_query("acme")
        };
        assert_eq!(
            code(&h.provider.repos(&bogus, &none()).await),
            "InvalidArgument"
        );
    });
}

#[test]
fn rejects_malformed_owners_and_refuses_anonymous_enumeration() {
    block_on(async {
        let h = make_harness();
        for owner in ["a/b/c", "acme/", "/Web"] {
            assert_eq!(
                code(&h.provider.repos(&owner_query(owner), &none()).await),
                "InvalidArgument",
                "{owner}"
            );
        }
        assert_eq!(
            code(
                &h.anonymous()
                    .repos(&HostedRepoQuery::default(), &none())
                    .await
            ),
            "AuthFailed"
        );
    });
}

#[test]
fn enumerates_collections_on_azure_devops_server() {
    block_on(async {
        let h = make_harness();
        h.route_server("https://tfs.example.com/tfs");
        let server = h.make(Make {
            host: Some("tfs.example.com".into()),
            base_url: Some("https://tfs.example.com/tfs/".into()),
            ..Make::default()
        });
        let page = must(server.repos(&HostedRepoQuery::default(), &none()).await);
        assert_eq!(page.items[0].id.host, "tfs.example.com");
        assert!(h.http.requests().iter().any(|r| {
            r.url
                .starts_with("https://tfs.example.com/tfs/_apis/projectCollections")
        }));
    });
}

#[test]
fn lists_forks_using_the_collection_id() {
    block_on(async {
        let h = make_harness();
        let page = must(
            h.provider
                .forks()
                .list(&repo(), &HostedPageQuery::default(), &none())
                .await,
        );
        let names: Vec<String> = page.items.into_iter().map(|r| r.id.name).collect();
        assert_eq!(names, ["app-fork"]);
        assert_eq!(
            h.azure.log().last().unwrap().path,
            format!("/acme/Web/_apis/git/repositories/app/forks/{COLLECTION_ID}")
        );
    });
}

#[test]
fn creates_a_fork_in_the_same_project_by_default_with_the_parent_repository() {
    block_on(async {
        let h = make_harness();
        let fork = must(
            h.provider
                .forks()
                .create(&repo(), &fork_spec(None, Some("my-fork")), &none())
                .await,
        );
        assert_eq!(fork.id.name, "my-fork");
        let body = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.method == "POST")
            .and_then(|l| l.body);
        assert_eq!(
            body,
            Some(json!({
                "name": "my-fork",
                "project": { "id": PROJECT_ID },
                "parentRepository": { "id": REPO_ID, "project": { "id": PROJECT_ID } },
            }))
        );
    });
}

#[test]
fn accepts_a_project_name_or_organization_project_as_target_and_forbids_other_organizations() {
    block_on(async {
        let h = make_harness();
        let forks = h.provider.forks();
        must(
            forks
                .create(&repo(), &fork_spec(Some("acme/Web"), Some("f1")), &none())
                .await,
        );
        must(
            forks
                .create(&repo(), &fork_spec(Some("Web"), Some("f2")), &none())
                .await,
        );
        assert_eq!(
            code(
                &forks
                    .create(&repo(), &fork_spec(Some("other/Web"), None), &none())
                    .await
            ),
            "InvalidArgument"
        );
        assert_eq!(
            code(
                &forks
                    .create(&repo(), &fork_spec(Some("a/b/c"), None), &none())
                    .await
            ),
            "InvalidArgument"
        );
        assert_eq!(
            code(
                &forks
                    .create(&repo(), &fork_spec(Some("Missing"), Some("f3")), &none())
                    .await
            ),
            "NotFound"
        );
    });
}

#[test]
fn defaults_the_fork_name_to_the_repository_name_which_then_collides() {
    block_on(async {
        let h = make_harness();
        let r = h
            .provider
            .forks()
            .create(&repo(), &HostedForkSpec::default(), &none())
            .await;
        assert_eq!(reason(&r).as_deref(), Some("alreadyExists"));
    });
}

#[test]
fn validates_the_name_before_any_request() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            code(
                &h.provider
                    .forks()
                    .create(&repo(), &fork_spec(None, Some("bad/name")), &none())
                    .await
            ),
            "InvalidArgument"
        );
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn creates_an_empty_repository_in_the_project() {
    block_on(async {
        let h = make_harness();
        let r = must(h.provider.create_repo(&spec(), &none()).await);
        assert_eq!(r.id, repo_named("fresh"));
        let body = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.method == "POST")
            .and_then(|l| l.body);
        assert_eq!(
            body,
            Some(json!({ "name": "fresh", "project": { "id": PROJECT_ID } }))
        );
        assert_eq!(h.azure.count("POST", |p| p.ends_with("pushes")), 0);
    });
}

#[test]
fn adds_a_readme_commit_on_main_when_asked_to_initialize() {
    block_on(async {
        let h = make_harness();
        let init = HostedRepoSpec {
            initialize: true,
            description: Some("Hello".into()),
            ..spec()
        };
        let r = must(h.provider.create_repo(&init, &none()).await);
        assert_eq!(r.default_branch.as_deref(), Some("main"));
        let push = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.path.ends_with("/pushes"))
            .and_then(|l| l.body)
            .unwrap();
        assert_eq!(
            push["refUpdates"][0],
            json!({ "name": "refs/heads/main", "oldObjectId": "0".repeat(40) })
        );
        assert_eq!(
            push["commits"][0]["changes"][0]["newContent"]["content"],
            "# fresh\n\nHello\n"
        );
    });
}

#[test]
fn rolls_back_the_new_repository_when_the_initial_push_fails() {
    block_on(async {
        let h = make_harness();
        h.azure.state().fail_push = true;
        let init = HostedRepoSpec {
            initialize: true,
            ..spec()
        };
        let r = h.provider.create_repo(&init, &none()).await;
        assert_eq!(code(&r), "Io");
        assert_eq!(detail(&r, "rolledBack"), json!(true));
        let state = h.azure.state();
        assert!(!state.repos.iter().any(|x| x.name == "fresh"));
        assert_eq!(state.repos.len(), 2);
    });
}

#[test]
fn says_so_when_the_rollback_itself_fails() {
    block_on(async {
        let h = make_harness();
        h.azure.state().fail_push = true;
        h.azure
            .inject_status(|m, _| m == "DELETE", 500, r#"{"message":"x"}"#, false);
        let init = HostedRepoSpec {
            initialize: true,
            ..spec()
        };
        let r = h.provider.create_repo(&init, &none()).await;
        assert_eq!(detail(&r, "rolledBack"), json!(false));
    });
}

#[test]
fn needs_an_organization_project_owner_and_a_valid_name() {
    block_on(async {
        let h = make_harness();
        for owner in [None, Some("acme"), Some("a/b/c")] {
            let s = HostedRepoSpec {
                name: "x".into(),
                owner: owner.map(str::to_owned),
                private: false,
                ..HostedRepoSpec::default()
            };
            assert_eq!(
                code(&h.provider.create_repo(&s, &none()).await),
                "InvalidArgument",
                "{owner:?}"
            );
        }
        let bad = HostedRepoSpec {
            name: "a:b".into(),
            ..spec()
        };
        assert_eq!(
            code(&h.provider.create_repo(&bad, &none()).await),
            "InvalidArgument"
        );
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn reports_unknown_projects_and_duplicate_names() {
    block_on(async {
        let h = make_harness();
        let unknown = HostedRepoSpec {
            owner: Some("acme/Nope".into()),
            ..spec()
        };
        assert_eq!(
            code(&h.provider.create_repo(&unknown, &none()).await),
            "NotFound"
        );
        let dup = HostedRepoSpec {
            name: "APP".into(),
            ..spec()
        };
        assert_eq!(
            reason(&h.provider.create_repo(&dup, &none()).await).as_deref(),
            Some("alreadyExists")
        );
    });
}

#[test]
fn uses_the_fork_id_constant_consistently() {
    assert_ne!(FORK_ID, REPO_ID);
}
