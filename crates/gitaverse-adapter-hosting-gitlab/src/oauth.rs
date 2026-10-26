//! OAuth 2 endpoints of GitLab (authorization code with PKCE, device authorization grant) and
//! the remote path layout. Port of `oauth.ts`.

use gitaverse_ports::{HostedRepoId, OAuthEndpoints, RemotePathInput};

use crate::urls::{split_full_path, web_base};

/// Scopes GitLab's connection needs: the REST API (merge requests, issues, keys).
pub const GITLAB_SCOPES: [&str; 1] = ["api"];

/// The endpoints below the instance's web root; `None` for an invalid host or base URL.
pub fn gitlab_oauth(host: &str, base_url: Option<&str>) -> Option<OAuthEndpoints> {
    let web = web_base(host, base_url)?;
    Some(OAuthEndpoints {
        authorize_url: format!("{web}/oauth/authorize"),
        token_url: format!("{web}/oauth/token"),
        device_authorization_url: Some(format!("{web}/oauth/authorize_device")),
        scopes: GITLAB_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
        scope_separator: None,
        pkce: Some(true),
    })
}

/// Subgroups make the owner several segments (`group/sub/project`): everything before the
/// last segment. A path with fewer than two segments, or an empty or dot segment, names no
/// repository (`None`).
pub fn parse_gitlab_remote_path(input: &RemotePathInput) -> Option<HostedRepoId> {
    let mut segments = input.path.split('/');
    let count = input.path.split('/').count();
    if count < 2 || segments.any(|s| s.is_empty() || s == "." || s == "..") {
        return None;
    }
    split_full_path(&input.host, &input.path)
}
