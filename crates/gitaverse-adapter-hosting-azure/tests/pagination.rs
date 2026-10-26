//! Port of the "paged listings of the provider" part of `pagination.test.ts` (the
//! `AzureApi.values` part is tested next to the code in `src/api_tests.rs`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use gitaverse_ports::{HostedPageQuery, HostedRepoQuery, HostingProviderPort};
use smol::block_on;
use support::fake_azure::{FORK_ID, FakeRepo, FakeStatus, REPO_ID};
use support::{make_harness, must, none, repo, sha};

fn page(per_page: u32) -> HostedPageQuery {
    HostedPageQuery {
        cursor: None,
        per_page: Some(per_page),
    }
}

#[test]
fn repos_assembles_an_organisation_listing_across_continuation_pages() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.continuation_page_size = Some(1);
            for (n, name) in ["c", "b", "a"].iter().enumerate() {
                s.repos.push(FakeRepo {
                    id: format!("88888888-8888-4888-8888-00000000000{}", 3 - n),
                    name: (*name).into(),
                    default_branch: Some("refs/heads/main".into()),
                    parent_id: None,
                    initialized: true,
                });
            }
        }
        let q = HostedRepoQuery {
            owner: Some("acme/Web".into()),
            page: page(100),
            ..HostedRepoQuery::default()
        };
        let listed = must(h.provider.repos(&q, &none()).await);
        let mut names: Vec<String> = h
            .azure
            .state()
            .repos
            .iter()
            .map(|r| r.name.clone())
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        let got: Vec<String> = listed.items.iter().map(|r| r.id.name.clone()).collect();
        assert_eq!(got, names);
        let total = h.azure.state().repos.len();
        assert_eq!(listed.items.len(), total);
        assert_eq!(
            h.azure
                .count("GET", |p| p.ends_with("/_apis/git/repositories")),
            total
        );
        assert_eq!(
            h.azure.log().last().unwrap().q("continuationToken"),
            Some(format!("ct-{}", total - 1).as_str())
        );
    });
}

#[test]
fn forks_list_follows_continuation_pages() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.continuation_page_size = Some(1);
            s.repos.push(FakeRepo {
                id: "99999999-9999-4999-8999-999999999999".into(),
                name: "second-fork".into(),
                default_branch: Some("refs/heads/main".into()),
                parent_id: Some(REPO_ID.into()),
                initialized: true,
            });
        }
        let mut forks: Vec<String> = Vec::new();
        {
            let s = h.azure.state();
            for r in s
                .repos
                .iter()
                .filter(|r| r.parent_id.as_deref() == Some(REPO_ID))
            {
                forks.push(r.name.clone());
            }
            assert!(forks.len() >= 2);
            assert!(s.repos.iter().any(|r| r.id == FORK_ID));
        }
        let listed = must(h.provider.forks().list(&repo(), &page(100), &none()).await);
        let mut got: Vec<String> = listed.items.into_iter().map(|r| r.id.name).collect();
        got.sort();
        forks.sort();
        assert_eq!(got, forks);
        assert_eq!(h.azure.count("GET", |p| p.contains("/forks/")), forks.len());
    });
}

#[test]
fn ci_status_finds_a_branch_past_the_first_page_of_prefix_matches() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.continuation_page_size = Some(2);
            s.refs.clear();
            for i in 0..5 {
                s.refs.set(&format!("refs/heads/main-{i}"), &sha(20 + i));
            }
            s.refs.set("refs/heads/main", &sha(1));
            s.statuses
                .push(FakeStatus::new("succeeded", Some("ci"), "lint"));
        }
        let ci = must(h.provider.ci_status(&repo(), "main", &none()).await);
        assert_eq!(ci.sha, sha(1));
        assert_eq!(h.azure.count("GET", |p| p.ends_with("/refs")), 3);
    });
}
