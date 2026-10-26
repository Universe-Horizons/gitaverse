//! Port of `index.test.ts`: the provider factory.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;

use gitaverse_adapter_hosting_bitbucket_cloud::BitbucketCloudFactory;
use gitaverse_ports::{ProviderFactory, RemotePathInput, RemotePathMatch, RemoteScheme};
use support::{FakeBitbucket, connect, repo};

#[test]
fn describes_itself() {
    let f = BitbucketCloudFactory::new();
    assert_eq!(f.id(), "bitbucketCloud");
    assert_eq!(f.display_name(), "Bitbucket Cloud");
    assert_eq!(f.default_hosts(), ["bitbucket.org"]);
}

#[test]
fn claims_bitbucket_org_hosts_only_case_insensitively() {
    let f = BitbucketCloudFactory::new();
    assert!(f.matches("Bitbucket.org"));
    assert!(f.matches("www.bitbucket.org"));
    for h in [
        "bitbucket.example.com",
        "evilbitbucket.org",
        "bitbucket.org.evil",
        "github.com",
        "",
    ] {
        assert!(!f.matches(h), "{h}");
    }
}

#[test]
fn parses_owner_name_remote_paths_only() {
    let f = BitbucketCloudFactory::new();
    let parse = |path: &str| {
        f.parse_remote_path(&RemotePathInput {
            host: "bitbucket.org".into(),
            path: path.into(),
            scheme: RemoteScheme::Https,
        })
    };
    assert_eq!(parse("acme/app"), RemotePathMatch::Repo(repo()));
    for p in [
        "acme", "a/b/c", "", "/app", "acme/", "../app", "acme/..", "./x",
    ] {
        assert_eq!(parse(p), RemotePathMatch::NotARepository, "{p}");
    }
}

#[test]
fn offers_oauth_endpoints_for_bitbucket_org_without_device_flow_nothing_for_other_hosts() {
    let f = BitbucketCloudFactory::new();
    let o = f.oauth("bitbucket.org", None).unwrap();
    assert_eq!(
        o.authorize_url,
        "https://bitbucket.org/site/oauth2/authorize"
    );
    assert_eq!(
        o.token_url,
        "https://bitbucket.org/site/oauth2/access_token"
    );
    assert_eq!(o.device_authorization_url, None);
    assert!(o.scopes.iter().any(|s| s == "pullrequest:write"));
    assert_eq!(f.oauth("example.com", None), None);
}

#[test]
fn creates_independent_connections() {
    let w = FakeBitbucket::new();
    let a = connect(&w).provider;
    let b = connect(&w).provider;
    assert!(!Arc::ptr_eq(&a, &b));
    assert_eq!(a.id(), "bitbucketCloud");
}
