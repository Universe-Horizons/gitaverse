//! Port of `contract.test.ts`: binds the shared `HostingProviderPort` contract
//! (`gitaverse_testing::contracts::hosting_provider`) to the adapter over the in-memory Gitea
//! behind a `FakeHttpClient`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_hosting_gitea::GiteaProviderFactory;
use gitaverse_ports::{ClockPort, HostingProviderPort, ProviderContext, ProviderFactory};
use gitaverse_testing::FakeClock;
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use support::fake_gitea::FakeGitea;
use support::{GOOD_TOKEN, HOST, StaticToken, contract_world, world_http};

fn connect(world: &Arc<FakeGitea>, token: Option<&str>) -> Arc<dyn HostingProviderPort> {
    GiteaProviderFactory::new().create(ProviderContext {
        http: world_http(world),
        clock: Arc::new(FakeClock::new()) as Arc<dyn ClockPort>,
        host: HOST.to_owned(),
        base_url: None,
        token: Arc::new(StaticToken::new(token)),
    })
}

fn subject() -> HostingContractSubject {
    let w = contract_world();
    HostingContractSubject {
        provider: connect(&w.world, Some(GOOD_TOKEN)),
        anonymous: Some(connect(&w.world, None)),
        bad_token: Some(connect(&w.world, Some("fake-wrong-token"))),
        rate_limited: Some(connect(&w.limited, Some(GOOD_TOKEN))),
        host: HOST.to_owned(),
        login: "ann".to_owned(),
        repo: w.repo,
        missing_repo: w.missing_repo,
        open_pr: w.open_pr,
        open_issue: w.open_issue,
        mutable: true,
        issues: IssueSupport::Supported,
    }
}

gitaverse_testing::hosting_provider_contract!(
    gitea_in_memory_server_fake_http_client,
    async || { subject() }
);
