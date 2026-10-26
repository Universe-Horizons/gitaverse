//! Port of `provider.contract.int.test.ts`: the shared `HostingProviderPort` contract against
//! the in-memory Data Center under the `/bitbucket` context path (TS: through undici's
//! `MockAgent`, here through `support::FakeDcServer` as the `HttpClientPort`).

mod support;

use std::time::Duration;

use gitaverse_adapter_hosting_bitbucket_dc::RetryOptions;
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use support::{HOST, TOKEN, harness, repo_id, seed};

fn subject() -> HostingContractSubject {
    let h = harness();
    let repo = seed(&h.server);
    let limited = harness();
    seed(&limited.server);
    limited
        .server
        .rate_limit(60, 1, |p| p.contains("/pull-requests"));
    HostingContractSubject {
        provider: h.provider_retry(
            Some(TOKEN),
            RetryOptions {
                base_delay: Duration::from_millis(1),
                ..RetryOptions::default()
            },
        ),
        anonymous: Some(h.provider(None)),
        bad_token: Some(h.provider(Some("fake-wrong-token"))),
        rate_limited: Some(limited.provider_retry(
            Some(TOKEN),
            RetryOptions {
                max_attempts: 1,
                ..RetryOptions::default()
            },
        )),
        host: HOST.to_owned(),
        login: "ann".to_owned(),
        repo,
        missing_repo: repo_id("PRJ", "missing"),
        open_pr: 1,
        open_issue: 1,
        mutable: true,
        issues: IssueSupport::None,
    }
}

gitaverse_testing::hosting_provider_contract!(bitbucket_data_center, || async { subject() });
