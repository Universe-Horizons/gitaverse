//! The plug-in registered in the provider registry (TS `index.ts`, `bitbucketCloudProvider`).

use std::sync::Arc;

use gitaverse_ports::{
    HostedRepoId, HostingProviderPort, OAuthEndpoints, ProviderContext, ProviderFactory,
    RemotePathInput, RemotePathMatch,
};

use crate::provider::{BitbucketCloudProvider, DEFAULT_HOSTS, PROVIDER_ID};

/// The OAuth scopes the sign-in asks for.
pub const OAUTH_SCOPES: [&str; 7] = [
    "account",
    "repository",
    "repository:write",
    "pullrequest",
    "pullrequest:write",
    "issue",
    "issue:write",
];

/// Builds Bitbucket Cloud connections (TS `bitbucketCloudProvider`).
#[derive(Debug, Clone)]
pub struct BitbucketCloudFactory {
    default_hosts: Vec<String>,
}

impl Default for BitbucketCloudFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl BitbucketCloudFactory {
    /// The factory.
    pub fn new() -> Self {
        Self {
            default_hosts: vec!["bitbucket.org".to_owned()],
        }
    }
}

fn is_default_host(host: &str) -> bool {
    DEFAULT_HOSTS.contains(&host.to_lowercase().as_str())
}

impl ProviderFactory for BitbucketCloudFactory {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn display_name(&self) -> &'static str {
        "Bitbucket Cloud"
    }

    fn default_hosts(&self) -> &[String] {
        &self.default_hosts
    }

    fn matches(&self, host: &str) -> bool {
        is_default_host(host)
    }

    /// `workspace/slug` only; anything else (more or fewer parts, empty or dot segments) names
    /// no repository.
    fn parse_remote_path(&self, input: &RemotePathInput) -> RemotePathMatch {
        let parts: Vec<&str> = input.path.split('/').collect();
        let [owner, name] = parts.as_slice() else {
            return RemotePathMatch::NotARepository;
        };
        if [owner, name].iter().any(|p| matches!(**p, "" | "." | "..")) {
            return RemotePathMatch::NotARepository;
        }
        RemotePathMatch::Repo(HostedRepoId {
            host: input.host.clone(),
            owner: (*owner).to_owned(),
            name: (*name).to_owned(),
        })
    }

    /// The documented authorize and token URLs for `bitbucket.org`; there is no device flow.
    fn oauth(&self, host: &str, _base_url: Option<&str>) -> Option<OAuthEndpoints> {
        is_default_host(host).then(|| OAuthEndpoints {
            authorize_url: "https://bitbucket.org/site/oauth2/authorize".to_owned(),
            token_url: "https://bitbucket.org/site/oauth2/access_token".to_owned(),
            device_authorization_url: None,
            scopes: OAUTH_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
            scope_separator: None,
            pkce: None,
        })
    }

    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        Arc::new(BitbucketCloudProvider::new(&ctx))
    }
}
