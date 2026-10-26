//! Port of `factory.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_hosting_gitea::{GiteaProvider, GiteaProviderFactory, GiteaProviderOptions};
use gitaverse_ports::{
    ClockPort, HostedRepoId, HostingProviderPort, ProviderContext, ProviderFactory,
    RemotePathInput, RemotePathMatch, RemoteScheme,
};
use gitaverse_testing::{FakeClock, FakeHttpClient};
use support::StaticToken;

fn context(host: &str) -> ProviderContext {
    ProviderContext {
        http: Arc::new(FakeHttpClient::new()),
        clock: Arc::new(FakeClock::new()) as Arc<dyn ClockPort>,
        host: host.to_owned(),
        base_url: None,
        token: Arc::new(StaticToken::new(None)),
    }
}

#[test]
fn has_a_stable_id_and_display_name_saas_host_is_codeberg_only() {
    let f = GiteaProviderFactory::new();
    assert_eq!(f.id(), "gitea");
    assert!(f.display_name().contains("Gitea"));
    assert_eq!(f.default_hosts(), ["codeberg.org"]);
}

#[test]
fn matches_only_its_default_hosts_without_an_account() {
    let f = GiteaProviderFactory::default();
    assert!(f.matches("codeberg.org"));
    assert!(f.matches("CODEBERG.ORG."));
    assert!(!f.matches("git.example.test"));
    assert!(!f.matches("github.com"));
    assert!(!f.matches(""));
}

#[test]
fn parses_owner_name_remote_paths_and_refuses_other_layouts() {
    let f = GiteaProviderFactory::new();
    let parse = |path: &str| {
        f.parse_remote_path(&RemotePathInput {
            host: "Git.Example.test".to_owned(),
            path: path.to_owned(),
            scheme: RemoteScheme::Https,
        })
    };
    let id = |owner: &str, name: &str| {
        RemotePathMatch::Repo(HostedRepoId {
            host: "git.example.test".to_owned(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    };
    assert_eq!(parse("acme/app"), id("acme", "app"));
    assert_eq!(parse("/acme/app/"), id("acme", "app"));
    assert_eq!(parse("acme/.profile"), id("acme", ".profile"));
    // A sub-path installation (`https://host/gitea/acme/app.git`): the last two segments.
    assert_eq!(parse("gitea/acme/app"), id("acme", "app"));
    for bad in [
        "", "acme", "../x", "a/..", "a b/c", "é/x", "a/b c", "../a/b", "x y/a/b",
    ] {
        assert_eq!(parse(bad), RemotePathMatch::NotARepository, "{bad:?}");
    }
}

#[test]
fn offers_authorization_code_oauth_with_pkce_no_device_flow_per_host_and_base_url() {
    let f = GiteaProviderFactory::new();
    let o = f.oauth("git.example.test", None).unwrap();
    assert_eq!(
        o.authorize_url,
        "https://git.example.test/login/oauth/authorize"
    );
    assert_eq!(
        o.token_url,
        "https://git.example.test/login/oauth/access_token"
    );
    assert_eq!(o.pkce, Some(true));
    assert_eq!(o.device_authorization_url, None);
    assert!(!o.scopes.is_empty());
    assert_eq!(
        f.oauth("h", Some("https://x.test/gitea/api/v1"))
            .unwrap()
            .authorize_url,
        "https://x.test/gitea/login/oauth/authorize"
    );
    assert_eq!(f.oauth("", None), None);
    assert_eq!(f.oauth("h", Some("ftp://x")), None);
}

#[test]
fn creates_a_connection_that_serves_the_context_host() {
    // TS also checks `instanceof GiteaProvider`; `create` returns an `Arc<dyn
    // HostingProviderPort>`, so the id and the host stand for the type.
    let port = GiteaProviderFactory::new().create(context("git.example.test"));
    assert_eq!(port.id(), "gitea");
    assert!(port.matches("git.example.test"));
}

#[test]
fn a_custom_id_e_g_forgejo_can_be_set_on_a_direct_instance() {
    let p = GiteaProvider::new(
        context("x.test"),
        GiteaProviderOptions {
            id: Some("forgejo".to_owned()),
            ..GiteaProviderOptions::default()
        },
    );
    assert_eq!(p.id(), "forgejo");
}
