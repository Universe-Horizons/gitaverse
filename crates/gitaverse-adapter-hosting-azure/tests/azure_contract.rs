//! Port of `azure.contract.test.ts`: binds the shared `HostingProviderPort` contract to the
//! provider over the in-memory Azure DevOps.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_ports::HostedRepoId;
use gitaverse_testing::FakeHttpResponse;
use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use support::{make_harness, repo};

gitaverse_testing::hosting_provider_contract!(azure_over_fake_azure, async || {
    let h = make_harness();
    let limited = make_harness();
    limited.azure.inject(
        |_, _| true,
        || {
            Some(
                FakeHttpResponse::status(429)
                    .header("retry-after", "60")
                    .header("content-type", "application/json")
                    .body(r#"{"message":"TF400733: slow down"}"#),
            )
        },
        false,
    );
    HostingContractSubject {
        anonymous: Some(Arc::new(h.anonymous())),
        bad_token: Some(Arc::new(h.with_token("wrong-token"))),
        rate_limited: Some(Arc::new(limited.provider)),
        provider: Arc::new(h.provider),
        host: "dev.azure.com".into(),
        login: "ada@example.com".into(),
        repo: repo(),
        missing_repo: HostedRepoId {
            name: "does-not-exist".into(),
            ..repo()
        },
        open_pr: 7,
        open_issue: 12,
        mutable: true,
        issues: IssueSupport::Supported,
    }
});
