//! Port of `index.test.ts`: the factory, the OAuth endpoints and the remote path layout.

use gitaverse_kernel::CallOptions;
use gitaverse_ports::{
    HostedRepoId, HttpMethod, OAuthEndpoints, ProviderFactory, RemotePathInput, RemotePathMatch,
    RemoteScheme,
};

use crate::test_harness::{Opts, harness_with, json, run};
use crate::{
    GitlabProviderOptions, RetryPolicy, create_gitlab_provider, gitlab_oauth, gitlab_provider,
    parse_gitlab_remote_path,
};

// --- gitlabProvider factory -----------------------------------------------------------------------

#[test]
fn identifies_itself_and_serves_gitlab_com_without_configuration() {
    let f = gitlab_provider();
    assert_eq!(f.id(), "gitlab");
    assert_eq!(f.display_name(), "GitLab");
    assert_eq!(f.default_hosts(), ["gitlab.com"]);
    assert!(f.matches("gitlab.com"));
    assert!(f.matches("GitLab.com:443"));
    assert!(!f.matches("gitlab.example.com"));
    assert!(!f.matches("notgitlab.com"));
}

#[test]
fn create_returns_a_connection_named_gitlab_for_the_given_host_only() {
    let h = harness_with(Opts {
        host: "Git.Corp".to_owned(),
        ..Opts::default()
    });
    assert_eq!(h.provider.id(), "gitlab");
    assert!(h.provider.matches("git.corp"));
    assert!(!h.provider.matches("gitlab.com"));
}

#[test]
fn options_override_the_retry_policy() {
    let mut opts = Opts::default();
    opts.retry.max_attempts = 1;
    let h = harness_with(opts);
    h.route(HttpMethod::Get, "user", json(503, &serde_json::json!({})));
    let _ = run(h.provider.current_user(&CallOptions::default()));
    assert_eq!(h.requests().len(), 1);
    let five = create_gitlab_provider(GitlabProviderOptions {
        retry: RetryPolicy {
            max_attempts: 5,
            ..RetryPolicy::default()
        },
    });
    assert_eq!(five.id(), "gitlab");
}

// --- OAuth endpoints ------------------------------------------------------------------------------

#[test]
fn gitlab_com_defaults() {
    assert_eq!(
        gitlab_oauth("gitlab.com", None),
        Some(OAuthEndpoints {
            authorize_url: "https://gitlab.com/oauth/authorize".to_owned(),
            token_url: "https://gitlab.com/oauth/token".to_owned(),
            device_authorization_url: Some("https://gitlab.com/oauth/authorize_device".to_owned()),
            scopes: vec!["api".to_owned()],
            scope_separator: None,
            pkce: Some(true),
        })
    );
    assert_eq!(
        gitlab_provider()
            .oauth("gitlab.com", None)
            .and_then(|o| o.pkce),
        Some(true)
    );
}

#[test]
fn self_managed_follows_the_base_url_including_a_relative_root_and_an_api_url() {
    assert_eq!(
        gitlab_oauth("git.corp", Some("https://git.corp/gitlab/"))
            .unwrap()
            .token_url,
        "https://git.corp/gitlab/oauth/token"
    );
    assert_eq!(
        gitlab_oauth("git.corp", Some("https://git.corp/api/v4"))
            .unwrap()
            .authorize_url,
        "https://git.corp/oauth/authorize"
    );
    assert_eq!(
        gitlab_oauth("git.corp:8443", None).unwrap().authorize_url,
        "https://git.corp:8443/oauth/authorize"
    );
}

#[test]
fn invalid_hosts_and_base_urls_have_no_oauth() {
    assert_eq!(gitlab_oauth("bad host", None), None);
    assert_eq!(gitlab_oauth("h", Some("ftp://x")), None);
    assert_eq!(gitlab_oauth("h", Some("https://u:p@x")), None);
}

// --- parseRemotePath ------------------------------------------------------------------------------

fn at(path: &str) -> Option<HostedRepoId> {
    parse_gitlab_remote_path(&RemotePathInput {
        host: "gitlab.com".to_owned(),
        path: path.to_owned(),
        scheme: RemoteScheme::Https,
    })
}

fn id(owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: "gitlab.com".to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn keeps_subgroups_in_the_owner() {
    assert_eq!(at("acme/app"), Some(id("acme", "app")));
    assert_eq!(
        at("acme/platform/team/app"),
        Some(id("acme/platform/team", "app"))
    );
}

#[test]
fn rejects_paths_that_are_no_repository() {
    for p in ["", "solo", "a//b", "../b", "a/./b", "a/.."] {
        assert_eq!(at(p), None, "{p:?}");
    }
}

#[test]
fn is_the_factory_layout() {
    let input = RemotePathInput {
        host: "h".to_owned(),
        path: "a/b/c".to_owned(),
        scheme: RemoteScheme::Ssh,
    };
    match gitlab_provider().parse_remote_path(&input) {
        RemotePathMatch::Repo(id) => assert_eq!(id.owner, "a/b"),
        other => panic!("expected a repository, got {other:?}"),
    }
    let solo = RemotePathInput {
        path: "solo".to_owned(),
        ..input
    };
    assert_eq!(
        gitlab_provider().parse_remote_path(&solo),
        RemotePathMatch::NotARepository
    );
}
