//! `GithubProviderFactory`: the `ProviderFactory` of GitHub.com, GitHub Enterprise Cloud and
//! GitHub Enterprise Server (port of `factory.ts`).

use std::sync::Arc;

use gitaverse_ports::{HostingProviderPort, OAuthEndpoints, ProviderContext, ProviderFactory};

use crate::config::{is_dot_com, is_ghe_cloud, normalize_host, resolve_endpoints};
use crate::provider::GithubProvider;

/// OAuth scopes: repositories and pull requests, organisation membership, SSH key upload.
pub const GITHUB_SCOPES: [&str; 3] = ["repo", "read:org", "write:public_key"];

/// The GitHub provider factory (TS `githubProvider`).
#[derive(Debug, Clone)]
pub struct GithubProviderFactory {
    default_hosts: Vec<String>,
}

impl Default for GithubProviderFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl GithubProviderFactory {
    /// The factory; it serves `github.com` without configuration.
    pub fn new() -> Self {
        Self {
            default_hosts: vec!["github.com".to_owned()],
        }
    }
}

impl ProviderFactory for GithubProviderFactory {
    fn id(&self) -> &'static str {
        "github"
    }

    fn display_name(&self) -> &'static str {
        "GitHub"
    }

    fn default_hosts(&self) -> &[String] {
        &self.default_hosts
    }

    /// github.com (and its aliases) and GitHub Enterprise Cloud (`*.ghe.com`); self-hosted
    /// servers need an account.
    fn matches(&self, host: &str) -> bool {
        let h = normalize_host(host);
        is_dot_com(&h) || is_ghe_cloud(&h)
    }

    /// The web OAuth endpoints of the installation (authorization code with PKCE and the
    /// device flow); `None` for an invalid configuration.
    fn oauth(&self, host: &str, base_url: Option<&str>) -> Option<OAuthEndpoints> {
        let web = resolve_endpoints(host, base_url).ok()?.web;
        Some(OAuthEndpoints {
            authorize_url: format!("{web}/login/oauth/authorize"),
            token_url: format!("{web}/login/oauth/access_token"),
            device_authorization_url: Some(format!("{web}/login/device/code")),
            scopes: GITHUB_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
            scope_separator: None,
            pkce: Some(true),
        })
    }

    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        Arc::new(GithubProvider::new(ctx))
    }
}
