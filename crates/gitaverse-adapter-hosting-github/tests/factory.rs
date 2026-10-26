//! Port of `factory.test.ts`: the `ProviderFactory` and the public API.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

mod support;

use std::sync::Arc;

use futures_lite::future::block_on;
use gitaverse_adapter_hosting_github::{
    Endpoints, GITHUB_SCOPES, GithubProvider, GithubProviderFactory, resolve_endpoints,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{
    HostingProviderPort, HttpClientPort, OAuthEndpoints, ProviderContext, ProviderFactory,
};
use gitaverse_testing::FakeClock;
use serde_json::json;
use support::scripted::{FnToken, ScriptedHttp, json as reply};

const TOKEN: &str = "ghp_FAKEfactorytoken000000000000000000";

fn context(http: &Arc<ScriptedHttp>, base_url: &str) -> ProviderContext {
    ProviderContext {
        http: Arc::clone(http) as Arc<dyn HttpClientPort>,
        clock: Arc::new(FakeClock::new()),
        host: "ghe.example.com".to_owned(),
        base_url: Some(base_url.to_owned()),
        token: Arc::new(FnToken::fixed(Some(TOKEN))),
    }
}

#[test]
fn describes_itself() {
    let f = GithubProviderFactory::new();
    assert_eq!(f.id(), "github");
    assert_eq!(f.display_name(), "GitHub");
    assert_eq!(f.default_hosts(), ["github.com"]);
}

#[test]
fn matches_saas_hosts_without_an_account_not_arbitrary_or_self_hosted_ones() {
    let f = GithubProviderFactory::default();
    for h in [
        "github.com",
        "GITHUB.COM",
        "www.github.com",
        "octocorp.ghe.com",
    ] {
        assert!(f.matches(h), "{h}");
    }
    for h in [
        "gitlab.com",
        "ghe.example.com",
        "github.com.evil.example",
        "notgithub.com",
        "",
    ] {
        assert!(!f.matches(h), "{h}");
    }
}

#[test]
fn oauth_endpoints_github_com_ghes_with_and_without_base_url_ghe_cloud_invalid_config_gives_none() {
    let f = GithubProviderFactory::new();
    assert_eq!(
        f.oauth("github.com", None),
        Some(OAuthEndpoints {
            authorize_url: "https://github.com/login/oauth/authorize".to_owned(),
            token_url: "https://github.com/login/oauth/access_token".to_owned(),
            device_authorization_url: Some("https://github.com/login/device/code".to_owned()),
            scopes: GITHUB_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
            scope_separator: None,
            pkce: Some(true),
        })
    );
    assert_eq!(
        f.oauth("ghe.example.com", None).unwrap().authorize_url,
        "https://ghe.example.com/login/oauth/authorize"
    );
    assert_eq!(
        f.oauth("ghe.example.com", Some("https://ghe.example.com/api/v3"))
            .unwrap()
            .token_url,
        "https://ghe.example.com/login/oauth/access_token"
    );
    assert_eq!(
        f.oauth("x.ghe.com", None).unwrap().device_authorization_url,
        Some("https://x.ghe.com/login/device/code".to_owned())
    );
    assert_eq!(f.oauth("ghe.example.com", Some("ftp://nope")), None);
}

#[test]
fn requests_the_scopes_pull_requests_organisations_and_ssh_key_upload_need() {
    assert_eq!(GITHUB_SCOPES, ["repo", "read:org", "write:public_key"]);
}

#[test]
fn create_builds_a_github_provider_an_invalid_base_url_fails_lazily_with_invalid_argument_and_no_request()
 {
    let http = Arc::new(ScriptedHttp::new(Vec::new()));
    let p = GithubProviderFactory::new().create(context(&http, "gopher://x"));
    assert_eq!(p.id(), "github");
    let r = block_on(p.current_user(&CallOptions::default()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::InvalidArgument);
    assert!(http.requests().is_empty());
}

#[test]
fn a_created_provider_talks_to_the_configured_base() {
    let http = Arc::new(ScriptedHttp::new(vec![reply(
        200,
        &json!({ "login": "octocat" }),
        &[],
    )]));
    let p = GithubProviderFactory::new().create(context(&http, "https://ghe.example.com/git"));
    block_on(p.current_user(&CallOptions::default())).unwrap();
    assert_eq!(
        http.requests()[0].url,
        "https://ghe.example.com/git/api/v3/user"
    );
}

#[test]
fn exports_the_documented_public_api() {
    // TS lists the module's export names; in Rust the compiler checks that each one exists.
    let factory: &dyn ProviderFactory = &GithubProviderFactory::new();
    let http = Arc::new(ScriptedHttp::new(Vec::new()));
    let provider: &dyn HostingProviderPort = &GithubProvider::new(context(&http, "https://h"));
    let endpoints: Endpoints = resolve_endpoints("github.com", None).unwrap();
    assert_eq!(factory.id(), provider.id());
    assert_eq!(endpoints.rest, "https://api.github.com");
    assert_eq!(GITHUB_SCOPES.len(), 3);
}
