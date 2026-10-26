//! Port of `provider.contract.test.ts`: binds the shared `HostingProviderPort` contract
//! (`gitaverse_testing::contracts::hosting_provider`) to the adapter over the imitation API.
//!
//! The binding macro drives each case with `block_on`, not with the `InstantClock` driver, so
//! a case that slept on the clock would hang; none does (the rate-limited subject asks for 30 s,
//! which the adapter reports instead of sleeping through).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_testing::contracts::hosting_provider::{HostingContractSubject, IssueSupport};
use support::{FakeBitbucket, FakeUser, TokenKind, ann, connect, connect_as, repo, repo_id, token};

fn world() -> FakeBitbucket {
    let w = FakeBitbucket::new();
    w.add_repo("acme", "app");
    w.add_pull("acme/app");
    w.add_pull_with("acme/app", serde_json::json!({ "state": "DECLINED" }));
    w.add_issue("acme/app");
    w
}

fn app_password_subject() -> HostingContractSubject {
    let w = world();
    let limited = FakeBitbucket::new();
    limited.world().rate_limit = 1000;
    let wrong = FakeUser {
        app_password: "wrong".into(),
        ..ann()
    };
    HostingContractSubject {
        provider: connect(&w).provider,
        anonymous: Some(connect_as(&w, None).provider),
        bad_token: Some(connect_as(&w, Some(token(&wrong, TokenKind::App))).provider),
        rate_limited: Some(connect(&limited).provider),
        host: "bitbucket.org".into(),
        login: "ann".into(),
        repo: repo(),
        missing_repo: repo_id("acme", "missing"),
        open_pr: 1,
        open_issue: 1,
        mutable: true,
        issues: IssueSupport::Supported,
    }
}

fn oauth_subject() -> HostingContractSubject {
    let w = world();
    HostingContractSubject {
        provider: connect_as(&w, Some(token(&ann(), TokenKind::Oauth))).provider,
        anonymous: None,
        bad_token: None,
        rate_limited: None,
        host: "bitbucket.org".into(),
        login: "ann".into(),
        repo: repo(),
        missing_repo: repo_id("acme", "missing"),
        open_pr: 1,
        open_issue: 1,
        mutable: false,
        issues: IssueSupport::Supported,
    }
}

gitaverse_testing::hosting_provider_contract!(bitbucket_cloud_app_password, || async {
    app_password_subject()
});

gitaverse_testing::hosting_provider_contract!(bitbucket_cloud_oauth_bearer, || async {
    oauth_subject()
});
