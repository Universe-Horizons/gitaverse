//! Port of `integrations/remote-matcher.test.ts`: `RemoteMatcher` (F-111).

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

use gitaverse_app_integrations::{
    AccountLister, ConnectAccountRequest, RemoteMatcher, RemoteMatcherDeps,
};
use gitaverse_kernel::{CallOptions, ErrorCode, Secret};
use gitaverse_ports::{HostedRepoId, Remote};
use gitaverse_testing::DocumentStoreOp;
use support::{
    FakeRepo, Harness, HarnessOptions, ann_token, block, bob_token, code_of, harness, must,
};

fn o() -> CallOptions {
    CallOptions::default()
}

fn matcher(h: &Harness, repo: &FakeRepo) -> RemoteMatcher {
    RemoteMatcher::new(RemoteMatcherDeps {
        registry: h.registry.clone(),
        accounts: Arc::new(h.accounts.clone()) as Arc<dyn AccountLister>,
        remotes: repo.lister(),
    })
}

fn id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: owner.into(),
        name: name.into(),
    }
}

fn push_only(name: &str, urls: &[&str]) -> Remote {
    Remote {
        name: name.into(),
        fetch_url: None,
        push_urls: urls.iter().map(|u| (*u).to_owned()).collect(),
        fetch_refspecs: vec![],
        credentials_in_url: false,
    }
}

#[test]
fn matches_hosted_remotes_in_config_order_with_the_right_account_per_owner() {
    let h = harness(HarnessOptions::default());
    must(block(h.accounts.connect(
        &ConnectAccountRequest::new("fake", ann_token()),
        &o(),
    )));
    must(block(h.accounts.connect(
        &ConnectAccountRequest {
            owners: Some(vec!["bobcorp".into()]),
            ..ConnectAccountRequest::new("fake", bob_token())
        },
        &o(),
    )));
    let repo = FakeRepo::new();
    repo.add_remote("origin", "https://fake.example/acme/app.git")
        .add_remote("work", "git@fake.example:bobcorp/app.git")
        .add_remote("local", "/srv/git/app.git")
        .add_remote("other", "https://unknown.example/a/b.git");
    repo.state().remotes.push(push_only(
        "pushonly",
        &["https://fake.example/acme/push.git"],
    ));
    repo.state().remotes.push(push_only("empty", &[]));
    let m = matcher(&h, &repo);
    let all = must(block(m.match_all(&repo.session, &o())));
    let rows: Vec<(String, Option<String>, String)> = all
        .iter()
        .map(|r| {
            (
                r.remote.clone(),
                r.account.as_ref().map(|a| a.login.clone()),
                format!("{}/{}", r.repo.owner, r.repo.name),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("origin".into(), Some("ann".into()), "acme/app".into()),
            ("work".into(), Some("bob".into()), "bobcorp/app".into()),
            ("pushonly".into(), Some("ann".into()), "acme/push".into()),
        ]
    );
    assert_eq!(all[0].provider_id, "fake");
    assert_eq!(
        must(block(m.primary(&repo.session, None, &o()))).remote,
        "origin"
    );
    assert_eq!(
        must(block(m.primary(&repo.session, Some("work"), &o()))).remote,
        "work"
    );
    assert_eq!(
        must(block(m.remote_for(
            &repo.session,
            &id("BOBCORP", "App"),
            &o()
        )))
        .unwrap()
        .remote,
        "work"
    );
    assert!(must(block(m.remote_for(&repo.session, &id("x", "y"), &o()))).is_none());
}

#[test]
fn remote_for_prefers_origin_upstream_when_several_remotes_point_at_one_repository() {
    let h = harness(HarnessOptions::default());
    let repo = FakeRepo::new();
    repo.add_remote("a-mirror", "git@fake.example:acme/app.git")
        .add_remote("upstream", "https://fake.example/acme/app");
    let m = matcher(&h, &repo);
    assert_eq!(
        must(block(m.remote_for(&repo.session, &id("acme", "app"), &o())))
            .unwrap()
            .remote,
        "upstream"
    );
    assert_eq!(
        must(block(m.primary(&repo.session, None, &o()))).remote,
        "upstream"
    );
    let only = FakeRepo::new();
    only.add_remote("zz", "git@fake.example:acme/app.git");
    let m2 = matcher(&h, &only);
    assert_eq!(
        must(block(m2.primary(&only.session, None, &o()))).remote,
        "zz"
    );
    assert_eq!(
        must(block(m2.remote_for(
            &only.session,
            &id("acme", "app"),
            &o()
        )))
        .unwrap()
        .remote,
        "zz"
    );
}

#[test]
fn no_hosted_remote_primary_is_not_found_errors_of_remotes_and_accounts_pass_through() {
    let h = harness(HarnessOptions::default());
    let repo = FakeRepo::new();
    repo.add_remote("origin", "/local");
    let m = matcher(&h, &repo);
    assert_eq!(
        code_of(&block(m.primary(&repo.session, None, &o()))),
        ErrorCode::NotFound
    );
    h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(
        code_of(&block(m.match_all(&repo.session, &o()))),
        ErrorCode::Io
    );
    h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(
        code_of(&block(m.remote_for(
            &repo.session,
            &HostedRepoId {
                host: "h".into(),
                owner: "o".into(),
                name: "n".into()
            },
            &o()
        ))),
        ErrorCode::Io
    );
    h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(
        code_of(&block(m.primary(&repo.session, None, &o()))),
        ErrorCode::Io
    );
}

#[test]
fn match_url_resolves_without_io_credentials_in_urls_are_ignored() {
    let h = harness(HarnessOptions::default());
    let m = matcher(&h, &FakeRepo::new());
    let pw = Secret::new("fake-pw-in-url");
    let r = m
        .match_url(
            "x",
            &format!("https://user:{}@fake.example/acme/app.git", pw.expose()),
            &[],
        )
        .unwrap();
    assert_eq!(r.repo, id("acme", "app"));
    assert!(r.account.is_none());
    assert!(m.match_url("x", "not a url", &[]).is_none());
}
