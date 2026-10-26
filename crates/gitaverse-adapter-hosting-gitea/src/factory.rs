//! The `ProviderFactory` of Gitea and Forgejo (port of `factory.ts`).

use std::sync::Arc;

use gitaverse_ports::{
    HostedRepoId, HostingProviderPort, OAuthEndpoints, ProviderContext, ProviderFactory,
    RemotePathInput, RemotePathMatch,
};

use crate::config::{normalize_host, resolve_endpoints};
use crate::provider::{GiteaProvider, GiteaProviderOptions};

/// OAuth scopes: the user, repositories, issues and SSH keys.
pub const GITEA_SCOPES: [&str; 4] = ["read:user", "write:repository", "write:issue", "write:user"];

/// `[A-Za-z0-9_.-]+` and not only dots.
fn is_segment(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !s.bytes().all(|b| b == b'.')
}

/// The Gitea / Forgejo plug-in (TS `giteaProvider`). `default_hosts` lists Codeberg (a hosted
/// Forgejo service); every other server is self-hosted and reached through an account with its host (and
/// a base URL for sub-path installs).
#[derive(Debug, Clone)]
pub struct GiteaProviderFactory {
    default_hosts: Vec<String>,
}

impl Default for GiteaProviderFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl GiteaProviderFactory {
    /// The factory; it serves `codeberg.org` without configuration.
    pub fn new() -> Self {
        Self {
            default_hosts: vec!["codeberg.org".to_owned()],
        }
    }
}

impl ProviderFactory for GiteaProviderFactory {
    fn id(&self) -> &'static str {
        "gitea"
    }

    fn display_name(&self) -> &'static str {
        "Gitea / Forgejo"
    }

    fn default_hosts(&self) -> &[String] {
        &self.default_hosts
    }

    fn matches(&self, host: &str) -> bool {
        let h = normalize_host(host);
        self.default_hosts.contains(&h)
    }

    /// `owner/name` of a remote path: the last two segments. Gitea has no deeper layout, so
    /// leading segments are the sub-path of an installation
    /// (`https://example.com/gitea/owner/name.git`).
    fn parse_remote_path(&self, input: &RemotePathInput) -> RemotePathMatch {
        let parts: Vec<&str> = input.path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() < 2 || !parts.iter().all(|p| is_segment(p)) {
            return RemotePathMatch::NotARepository;
        }
        match parts.as_slice() {
            [.., owner, name] => RemotePathMatch::Repo(HostedRepoId {
                host: normalize_host(&input.host),
                owner: (*owner).to_owned(),
                name: (*name).to_owned(),
            }),
            _ => RemotePathMatch::NotARepository,
        }
    }

    /// Authorization code with PKCE against `<web>/login/oauth/*`; Gitea has no device flow.
    /// The OAuth application (client id) is registered per server, so the host supplies it.
    fn oauth(&self, host: &str, base_url: Option<&str>) -> Option<OAuthEndpoints> {
        let eps = resolve_endpoints(host, base_url).ok()?;
        Some(OAuthEndpoints {
            authorize_url: format!("{}/login/oauth/authorize", eps.web),
            token_url: format!("{}/login/oauth/access_token", eps.web),
            device_authorization_url: None,
            scopes: GITEA_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
            scope_separator: None,
            pkce: Some(true),
        })
    }

    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        Arc::new(GiteaProvider::new(ctx, GiteaProviderOptions::default()))
    }
}
