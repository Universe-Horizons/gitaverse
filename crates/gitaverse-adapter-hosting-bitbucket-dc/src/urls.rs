//! URL building and parsing for Bitbucket Data Center: base URLs with context paths, repository
//! paths (port of `urls.ts`).

use gitaverse_hosting_common::js::{encode_uri_component, utf16_len};
use gitaverse_kernel::Result;
use gitaverse_ports::{HostedRepoId, RemotePathInput, RemoteScheme};
use url::Url;

use crate::util::{has_control_char, host_name, invalid, js_trim, normalize_host};

/// REST families of a Data Center server, each below `<root>/rest/<family>/1.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiFamily {
    /// `/rest/api/1.0`.
    Api,
    /// `/rest/ssh/1.0`.
    Ssh,
    /// `/rest/build-status/1.0`.
    Build,
    /// `/rest/branch-utils/1.0`.
    BranchUtils,
    /// The server root (servlets).
    Root,
}

/// The resolved server location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBase {
    /// `https://host[:port][/context]` without trailing slash; the web UI lives here.
    pub root: String,
}

/// Removes a trailing `/rest`, `/rest/api`, `/rest/latest`, `/rest/api/1.0`, ... (ASCII case
/// insensitive), TS `restSuffix`.
fn strip_rest_suffix(path: &str) -> &str {
    let lower = path.to_ascii_lowercase();
    let mut candidates = vec!["/rest".to_owned()];
    for family in ["api", "latest"] {
        candidates.push(format!("/rest/{family}"));
        for version in ["1.0", "latest"] {
            candidates.push(format!("/rest/{family}/{version}"));
        }
    }
    candidates
        .iter()
        .filter(|c| lower.ends_with(c.as_str()))
        .map(String::len)
        .max()
        .and_then(|len| path.get(..path.len() - len))
        .unwrap_or(path)
}

/// Resolves the server root from the configured base URL (web or REST URL, with or without a
/// context path such as `/bitbucket`) or, when absent, from the host name over HTTPS.
/// Credentials embedded in the URL are dropped; only `http:` and `https:` are accepted.
///
/// # Errors
///
/// `InvalidArgument` for a base URL that does not parse or is not `http(s)`.
pub fn resolve_server_base(host: &str, base_url: Option<&str>) -> Result<ServerBase> {
    let raw = match base_url.map(js_trim) {
        Some(b) if !b.is_empty() => b.to_owned(),
        _ => format!("https://{host}"),
    };
    let Ok(u) = Url::parse(&raw) else {
        return invalid(
            "bitbucketDc.baseUrl",
            "The Bitbucket base URL is not a valid URL.",
        );
    };
    if u.scheme() != "https" && u.scheme() != "http" {
        return invalid(
            "bitbucketDc.baseUrl.scheme",
            "The Bitbucket base URL must be http(s).",
        );
    }
    let mut path = String::with_capacity(u.path().len());
    for c in u.path().chars() {
        if !(c == '/' && path.ends_with('/')) {
            path.push(c);
        }
    }
    let path = strip_rest_suffix(path.trim_end_matches('/'));
    let host = u.host_str().unwrap_or_default();
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    Ok(ServerBase {
        root: format!("{}://{host}{port}{path}", u.scheme()),
    })
}

/// Absolute URL of `path` (starts with `/`) in `family`.
pub(crate) fn family_url(root: &str, family: ApiFamily, path: &str) -> String {
    match family {
        ApiFamily::Api => format!("{root}/rest/api/1.0{path}"),
        ApiFamily::Ssh => format!("{root}/rest/ssh/1.0{path}"),
        ApiFamily::Build => format!("{root}/rest/build-status/1.0{path}"),
        ApiFamily::BranchUtils => format!("{root}/rest/branch-utils/1.0{path}"),
        ApiFamily::Root => format!("{root}{path}"),
    }
}

/// Query string of the defined values, keys in order; `None` values skipped.
pub(crate) fn query_string(q: &[(String, Option<String>)]) -> String {
    let parts: Vec<String> = q
        .iter()
        .filter_map(|(k, v)| {
            v.as_ref()
                .map(|v| format!("{}={}", encode_uri_component(k), encode_uri_component(v)))
        })
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

/// A project key / repository slug / user name usable as one URL path segment.
pub(crate) fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && utf16_len(s) <= 255
        && !s.contains('/')
        && !s.contains('\\')
        && s != "."
        && s != ".."
        && !has_control_char(s)
}

/// `/projects/<key>/repos/<slug>` for a validated id.
///
/// # Errors
///
/// `InvalidArgument` when the owner or the name is not a valid segment.
pub(crate) fn repo_path(id: &HostedRepoId) -> Result<String> {
    if !valid_segment(&id.owner) || !valid_segment(&id.name) {
        return invalid(
            "bitbucketDc.repo",
            "The repository id is not a valid project key and slug.",
        );
    }
    Ok(format!(
        "/projects/{}/repos/{}",
        encode_uri_component(&id.owner),
        encode_uri_component(&id.name)
    ))
}

/// Removes `user[:password]@` from an absolute URL (clone links of Data Center embed the
/// user); anything that does not parse is returned unchanged.
pub fn strip_userinfo(href: &str) -> String {
    let Ok(mut u) = Url::parse(href) else {
        return href.to_owned();
    };
    if u.username().is_empty() && u.password().is_none() {
        return href.to_owned();
    }
    if u.set_username("").is_err() || u.set_password(None).is_err() {
        return href.to_owned();
    }
    u.to_string()
}

/// Whether `a` and `b` name the same server host, ignoring ports (ssh and https differ).
pub(crate) fn same_server_host(a: &str, b: &str) -> bool {
    host_name(&normalize_host(a)) == host_name(&normalize_host(b))
}

/// Repository named by a remote path: `[context/]scm/<KEY>/<slug>` for HTTP(S) and
/// `<KEY>/<slug>` for ssh / git URLs (`ssh://git@host:7999/KEY/slug.git`). Personal projects
/// use `~user` as the key. Anything else is not a Data Center repository (`None`).
pub fn parse_dc_remote_path(input: &RemotePathInput) -> Option<HostedRepoId> {
    let segs: Vec<&str> = input.path.split('/').collect();
    if segs.iter().any(|s| s.is_empty()) {
        return None;
    }
    match input.scheme {
        RemoteScheme::Https | RemoteScheme::Http => {
            let i = segs.len().checked_sub(3)?;
            let marker = segs.get(i)?;
            if marker.to_lowercase() != "scm" {
                return None;
            }
            id_of(&input.host, segs.get(i + 1)?, segs.get(i + 2)?)
        }
        RemoteScheme::Ssh | RemoteScheme::Git => match segs.as_slice() {
            [owner, name] => id_of(&input.host, owner, name),
            _ => None,
        },
    }
}

fn id_of(host: &str, owner: &str, name: &str) -> Option<HostedRepoId> {
    (valid_segment(owner) && valid_segment(name)).then(|| HostedRepoId {
        host: host.to_owned(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests;
