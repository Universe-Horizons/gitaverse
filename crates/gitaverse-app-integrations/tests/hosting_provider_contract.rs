//! Port of `integrations/hosting-provider.contract.test.ts`: the `HostingProviderPort` contract
//! (`gitaverse_testing::contracts::hosting_provider`) bound to the in-memory fake, its reference
//! implementation, twice (mutable with every connection, and read-only).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use gitaverse_ports::{HostedRepoId, ProviderContext, TokenSource};
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use gitaverse_testing::{FakeClock, FakeHttpClient, hosting_provider_contract};
use support::{FakeHostingWorld, fake_connection, side_of};

const HOST: &str = "contract.example";

struct Fixed(Option<&'static str>);

impl TokenSource for Fixed {
    fn token<'a>(&'a self, _o: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(self.0.map(Secret::new))))
    }
}

fn ctx(token: Option<&'static str>) -> ProviderContext {
    ProviderContext {
        http: Arc::new(FakeHttpClient::new()),
        clock: Arc::new(FakeClock::new()),
        host: HOST.into(),
        base_url: None,
        token: Arc::new(Fixed(token)),
    }
}

fn world() -> (FakeHostingWorld, HostedRepoId) {
    let world = FakeHostingWorld::new(HOST);
    world.add_user("ann", "fake-contract-token", None);
    let repo = world.add_repo("acme", "app", |_| {}).id;
    world.add_pull(
        &repo,
        Some(1),
        side_of("feature", "b", Some(repo.clone())),
        |_| {},
    );
    (world, repo)
}

async fn mutable() -> HostingContractSubject {
    let (world, repo) = world();
    world.add_pull(
        &repo,
        Some(2),
        side_of("old", "c", Some(repo.clone())),
        |p| {
            p.state = gitaverse_ports::HostedPrState::Closed;
        },
    );
    world.add_issue(&repo, Some(3), |_| {});
    let limited = FakeHostingWorld::new(HOST);
    limited.rate_limit(60_000, 1);
    HostingContractSubject {
        provider: fake_connection(&world, "fake", ctx(Some("fake-contract-token"))),
        anonymous: Some(fake_connection(&world, "fake", ctx(None))),
        bad_token: Some(fake_connection(&world, "fake", ctx(Some("fake-wrong")))),
        rate_limited: Some(fake_connection(&limited, "fake", ctx(None))),
        host: HOST.into(),
        login: "ann".into(),
        repo: repo.clone(),
        missing_repo: HostedRepoId {
            name: "missing".into(),
            ..repo
        },
        open_pr: 1,
        open_issue: 3,
        mutable: true,
        issues: IssueSupport::Supported,
    }
}

async fn read_only() -> HostingContractSubject {
    let (world, repo) = world();
    world.add_issue(&repo, Some(3), |_| {});
    HostingContractSubject {
        provider: fake_connection(&world, "fake", ctx(Some("fake-contract-token"))),
        anonymous: None,
        bad_token: None,
        rate_limited: None,
        host: HOST.into(),
        login: "ann".into(),
        repo,
        missing_repo: HostedRepoId {
            host: HOST.into(),
            owner: "x".into(),
            name: "y".into(),
        },
        open_pr: 1,
        open_issue: 3,
        mutable: false,
        issues: IssueSupport::Supported,
    }
}

hosting_provider_contract!(fake, || mutable());
hosting_provider_contract!(read_only_binding_with_dispose, || read_only());
