//! The shared `HostingProviderPort` contract against recorded-shape GitLab fixtures served by
//! `FakeHttpClient` (no network), for gitlab.com and a self-managed instance with a relative URL
//! root and a non-default port (port of `gitlab.contract.int.test.ts`; TS serves the same
//! fixtures from an undici `MockAgent`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_hosting_gitlab::gitlab_provider;
use gitaverse_ports::{HostedRepoId, HttpClientPort, ProviderContext, ProviderFactory};
use gitaverse_testing::FakeClock;
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};

use support::recorded::{BAD_TOKEN, RATE_LIMITED_TOKEN, recorded_gitlab};

const GOOD_TOKEN: &str = "glpat-FAKE-good-token";

fn binding(host: &str, origin: &str, root: &str) -> HostingContractSubject {
    let http: Arc<dyn HttpClientPort> = Arc::new(recorded_gitlab(origin, root));
    let factory = gitlab_provider();
    let base_url = (!root.is_empty()).then(|| format!("{origin}{root}"));
    let connect = |token: Option<&str>| {
        factory.create(ProviderContext {
            http: Arc::clone(&http),
            clock: Arc::new(FakeClock::new()),
            host: host.to_owned(),
            base_url: base_url.clone(),
            token: support::token(token),
        })
    };
    let repo = |name: &str| HostedRepoId {
        host: host.to_owned(),
        owner: "acme/platform".to_owned(),
        name: name.to_owned(),
    };
    HostingContractSubject {
        provider: connect(Some(GOOD_TOKEN)),
        anonymous: Some(connect(None)),
        bad_token: Some(connect(Some(BAD_TOKEN))),
        rate_limited: Some(connect(Some(RATE_LIMITED_TOKEN))),
        host: host.to_owned(),
        login: "ann".to_owned(),
        repo: repo("app"),
        missing_repo: repo("missing"),
        open_pr: 7,
        open_issue: 3,
        mutable: false,
        issues: IssueSupport::Supported,
    }
}

gitaverse_testing::hosting_provider_contract!(gitlab_com_recorded, || async {
    binding("gitlab.com", "https://gitlab.com", "")
});

gitaverse_testing::hosting_provider_contract!(
    self_managed_with_relative_url_root_recorded,
    || async {
        binding(
            "git.corp.example:8443",
            "https://git.corp.example:8443",
            "/gitlab",
        )
    }
);
