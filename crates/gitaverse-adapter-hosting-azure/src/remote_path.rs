//! Azure DevOps naming (port of `remote-path.ts`): which hosts belong to the service, how remote
//! paths map to `{ host, owner: "<organisation>/<project>", name }` and where a repository lives
//! in the REST API.
//!
//! Owner layout: `org/project` on Azure DevOps Services (`dev.azure.com`) and
//! `collection/project` on Azure DevOps Server (the collection's virtual directory comes from
//! `ProviderContext::base_url`).

use gitaverse_hosting_common::js::encode_uri_component;
use gitaverse_ports::{HostedRepoId, RemotePathInput, RemoteScheme};

use crate::util::{decode_uri_component, js_trim};

/// The canonical hosted-service host every legacy spelling is normalised to.
pub(crate) const AZURE_HOST: &str = "dev.azure.com";

/// Labels of `*.visualstudio.com` that are Microsoft sites, not organisations.
const RESERVED_VS_LABELS: [&str; 10] = [
    "code",
    "marketplace",
    "www",
    "docs",
    "learn",
    "azure",
    "app",
    "login",
    "vsblob",
    "visualstudio",
];

/// Lower-cases `host` and drops the default HTTPS port.
pub(crate) fn normalize_host_name(host: &str) -> String {
    let lower = js_trim(host).to_lowercase();
    match lower.strip_suffix(":443") {
        Some(stripped) => stripped.to_owned(),
        None => lower,
    }
}

/// The organisation of a legacy `https://<org>.visualstudio.com` host, if `host` is one.
pub(crate) fn visual_studio_org(host: &str) -> Option<String> {
    let h = normalize_host_name(host);
    let label = h.strip_suffix(".visualstudio.com")?;
    let mut bytes = label.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let rest_ok = bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !first_ok || !rest_ok || RESERVED_VS_LABELS.contains(&label) || label == "vs-ssh" {
        return None;
    }
    Some(label.to_owned())
}

/// Whether `host` is an Azure DevOps Services host (any spelling a remote may use).
pub fn is_azure_cloud_host(host: &str) -> bool {
    let h = normalize_host_name(host);
    h == AZURE_HOST
        || h == "ssh.dev.azure.com"
        || h == "vs-ssh.visualstudio.com"
        || visual_studio_org(&h).is_some()
}

/// The decoded, non-empty segments of `path`; `None` when one is malformed, `.`, `..` or holds
/// a separator once decoded.
fn clean(path: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for raw in path.split('/') {
        if raw.is_empty() {
            continue;
        }
        let d = decode_uri_component(raw)?;
        if d == "." || d == ".." || d.contains('/') || d.contains('\\') {
            return None;
        }
        out.push(d);
    }
    Some(out)
}

fn repo_id(host: &str, org: &str, project: &str, name: &str) -> Option<HostedRepoId> {
    if org.is_empty() || project.is_empty() || name.is_empty() {
        return None;
    }
    Some(HostedRepoId {
        host: host.to_owned(),
        owner: format!("{org}/{project}"),
        name: name.to_owned(),
    })
}

/// The repository a remote path names.
///
/// Accepts `org/project/_git/repo`, `org/_git/repo` (project named like the repository),
/// `v3/org/project/repo` (SSH), legacy `<org>.visualstudio.com` paths with or without
/// `DefaultCollection`, and `[vdir/]collection/project/_git/repo` on Azure DevOps Server.
pub fn parse_azure_remote_path(input: &RemotePathInput) -> Option<HostedRepoId> {
    let segments = clean(&input.path)?;
    let first = segments.first()?;
    let host = normalize_host_name(&input.host);
    let cloud = is_azure_cloud_host(&host);
    let seg = |i: usize| segments.get(i).map_or("", String::as_str);

    if input.scheme == RemoteScheme::Ssh || first == "v3" {
        // ssh.dev.azure.com:v3/<org>/<project>/<repo>
        if first == "v3" && segments.len() == 4 && cloud {
            return repo_id(AZURE_HOST, seg(1), seg(2), seg(3));
        }
        if !segments.iter().any(|s| s == "_git") {
            return None;
        }
    }

    let git = segments.iter().position(|s| s == "_git")?;
    if segments.len() != git + 2 {
        return None;
    }
    let name = seg(git + 1);
    let before = segments.get(..git).unwrap_or_default();

    if let Some(vs_org) = visual_studio_org(&host) {
        let rest = match before.split_first() {
            Some((head, tail)) if head.to_lowercase() == "defaultcollection" => tail,
            _ => before,
        };
        if rest.len() > 1 {
            return None;
        }
        let project = rest.first().map_or(name, String::as_str);
        return repo_id(AZURE_HOST, &vs_org, project, name);
    }
    if host == AZURE_HOST || host == "ssh.dev.azure.com" {
        if before.len() > 2 || before.is_empty() {
            return None;
        }
        let project = before.get(1).map_or(name, String::as_str);
        return repo_id(AZURE_HOST, seg(0), project, name);
    }
    // Azure DevOps Server: the last two segments before `_git` are collection and project.
    let (collection, project) = match before {
        [] => return None,
        [only] => (only.as_str(), name),
        [.., collection, project] => (collection.as_str(), project.as_str()),
    };
    repo_id(&host, collection, project, name)
}

/// Where a repository's REST API and web pages live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AzureLocation {
    /// `https://dev.azure.com/<org>` or `<base_url>/<collection>`; no trailing slash.
    pub(crate) collection_url: String,
    /// Organisation (collection).
    pub(crate) org: String,
    /// Project.
    pub(crate) project: String,
    /// Repository name (or id).
    pub(crate) repo: String,
}

/// Splits `owner` into organisation (collection) and project; `None` unless exactly two
/// non-blank parts.
pub(crate) fn split_owner(owner: &str) -> Option<(String, String)> {
    let mut parts = owner.split('/');
    let (Some(org), Some(project), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    if js_trim(org).is_empty() || js_trim(project).is_empty() {
        return None;
    }
    Some((org.to_owned(), project.to_owned()))
}

/// Removes trailing slashes.
pub(crate) fn trim_base(url: &str) -> &str {
    url.trim_end_matches('/')
}

/// The collection URL of `org` under `root`.
pub(crate) fn collection_url(root: &str, org: &str) -> String {
    format!("{}/{}", trim_base(root), encode_uri_component(org))
}

/// Resolves `id` against the connection's root (`base_url` or the hosted service).
pub(crate) fn locate(id: &HostedRepoId, root: &str) -> Option<AzureLocation> {
    let (org, project) = split_owner(&id.owner)?;
    if js_trim(&id.name).is_empty() {
        return None;
    }
    Some(AzureLocation {
        collection_url: collection_url(root, &org),
        org,
        project,
        repo: id.name.clone(),
    })
}

/// `…/<project>` base of project-scoped APIs.
pub(crate) fn project_url(loc: &AzureLocation) -> String {
    format!(
        "{}/{}",
        loc.collection_url,
        encode_uri_component(&loc.project)
    )
}

/// `…/<project>/_apis/git/repositories/<repo>`.
pub(crate) fn repo_api_url(loc: &AzureLocation) -> String {
    format!(
        "{}/_apis/git/repositories/{}",
        project_url(loc),
        encode_uri_component(&loc.repo)
    )
}

/// The repository's page in the browser.
pub(crate) fn repo_web_url(loc: &AzureLocation) -> String {
    format!(
        "{}/_git/{}",
        project_url(loc),
        encode_uri_component(&loc.repo)
    )
}
