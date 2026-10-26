//! CI status and pull request templates of the Azure DevOps provider (port of `ci.ts`).

use std::collections::HashSet;

use gitaverse_hosting_common::js::encode_uri_component;
use gitaverse_hosting_common::json::JsonExt;
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{HostedCiCheck, HostedCiStatus, HostedPrTemplate, HostedRepoId};
use serde_json::Value;

use crate::api::not_found;
use crate::mappers::{build_ci_status, map_build, map_commit_status};
use crate::provider::AzureProvider;
use crate::remote_path::{AzureLocation, repo_api_url, repo_web_url};
use crate::transport::AzureRequest;
use crate::util::locale_compare;

/// Template files probed in the default branch (case as Azure documents them).
pub(crate) const TEMPLATE_PATHS: [&str; 5] = [
    "/.azuredevops/pull_request_template.md",
    "/.vsts/pull_request_template.md",
    "/.github/pull_request_template.md",
    "/docs/pull_request_template.md",
    "/pull_request_template.md",
];
/// Folder of named templates.
pub(crate) const TEMPLATE_FOLDER: &str = "/.azuredevops/pull_request_template";
const MAX_TEMPLATES: usize = 20;
const MAX_TEMPLATE_BYTES: u64 = 256 * 1024;
const BUILDS: u32 = 100;

/// `^[0-9a-f]{40}$` (case-insensitive).
fn is_full_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `/\.md$/i`.
fn is_markdown(path: &str) -> bool {
    path.len() >= 3
        && path
            .get(path.len() - 3..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".md"))
}

impl AzureProvider {
    /// Resolves `reference` to a commit: a bare name is a branch first, then a tag; `refs/...`
    /// names are used as they are.
    async fn resolve_ref(
        &self,
        loc: &AzureLocation,
        reference: &str,
        c: &CallOptions,
    ) -> Result<String> {
        let candidates = if reference.starts_with("refs/") {
            vec![reference.to_owned()]
        } else {
            vec![
                format!("refs/heads/{reference}"),
                format!("refs/tags/{reference}"),
            ]
        };
        for full in candidates {
            // `filter` is a prefix match (`heads/main` also lists `heads/main-2`), so page
            // through.
            let req = AzureRequest::get(format!("{}/refs", repo_api_url(loc)))
                .query("filter", full.strip_prefix("refs/").unwrap_or(&full))
                .query("$top", 1000);
            let refs = self.api.values(req, c).await?;
            let oid = refs
                .iter()
                .find(|r| r.str("name") == Some(full.as_str()))
                .and_then(|r| r.str("objectId"));
            if let Some(oid) = oid {
                return Ok(oid.to_owned());
            }
        }
        Err(not_found(&format!("the ref {reference}")))
    }

    pub(crate) async fn ci(
        &self,
        repo: &HostedRepoId,
        reference: &str,
        c: &CallOptions,
    ) -> Result<HostedCiStatus> {
        let loc = self.api.loc(repo)?;
        let sha = if is_full_sha(reference) {
            reference.to_owned()
        } else {
            self.resolve_ref(&loc, reference, c).await?
        }
        .to_lowercase();
        let statuses = self
            .api
            .object(
                &AzureRequest::get(format!(
                    "{}/commits/{}/statuses",
                    repo_api_url(&loc),
                    encode_uri_component(&sha)
                ))
                .query("latestOnly", true),
                c,
            )
            .await?;
        let mut checks: Vec<HostedCiCheck> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for s in statuses.objects("value") {
            // Newest first: the first entry per context is the current one.
            if let Some(check) = map_commit_status(s)
                && seen.insert(check.name.clone())
            {
                checks.push(check);
            }
        }
        // Builds are a best-effort addition: a token without build scope still gets statuses.
        let repo_json = self
            .api
            .object(&AzureRequest::get(repo_api_url(&loc)), c)
            .await
            .ok();
        let repo_id = repo_json.as_ref().and_then(|r| r.str("id"));
        if let Some(repo_id) = repo_id {
            let req = AzureRequest::get(format!(
                "{}/{}/_apis/build/builds",
                loc.collection_url,
                encode_uri_component(&loc.project)
            ))
            .query("repositoryId", repo_id)
            .query("repositoryType", "TfsGit")
            .query("queryOrder", "queueTimeDescending")
            .query("$top", BUILDS);
            match self.api.object(&req, c).await {
                Ok(builds) => {
                    let mut latest: HashSet<String> = HashSet::new();
                    for j in builds.objects("value") {
                        if j.str("sourceVersion").map(str::to_lowercase).as_deref()
                            != Some(sha.as_str())
                        {
                            continue;
                        }
                        if let Some(check) = map_build(j)
                            && latest.insert(check.name.clone())
                        {
                            checks.push(check);
                        }
                    }
                }
                Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => {
                    return Err(e);
                }
                Err(e) => tracing::debug!(code = e.code().as_str(), "azure.ci.builds.skipped"),
            }
        }
        let url = format!("{}/commit/{sha}", repo_web_url(&loc));
        Ok(build_ci_status(&sha, checks, Some(url)))
    }

    /// One template file, `None` when it does not exist or is too large.
    async fn read_template(
        &self,
        loc: &AzureLocation,
        path: &str,
        c: &CallOptions,
    ) -> Result<Option<String>> {
        let mut req = AzureRequest::get(format!("{}/items", repo_api_url(loc)))
            .query("path", path)
            .query("$format", "text")
            .query("includeContent", true);
        req.accept = Some("text/plain");
        req.max_response_bytes = Some(MAX_TEMPLATE_BYTES);
        req.accept_statuses = vec![404];
        match self.api.send(&req, c).await {
            Ok(reply) if reply.status == 404 => Ok(None),
            Ok(reply) => Ok(Some(reply.text())),
            // An oversized template is skipped, not fatal.
            Err(e)
                if e.code() == ErrorCode::Io && e.details().get("maxResponseBytes").is_some() =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub(crate) async fn pr_templates(
        &self,
        repo: &HostedRepoId,
        c: &CallOptions,
    ) -> Result<Vec<HostedPrTemplate>> {
        let loc = self.api.loc(repo)?;
        let mut out: Vec<HostedPrTemplate> = Vec::new();
        for path in TEMPLATE_PATHS {
            if let Some(body) = self.read_template(&loc, path, c).await? {
                // The first location found wins as the default.
                out.push(HostedPrTemplate {
                    name: "default".to_owned(),
                    body,
                });
                break;
            }
        }
        let mut folder_req = AzureRequest::get(format!("{}/items", repo_api_url(&loc)))
            .query("scopePath", TEMPLATE_FOLDER)
            .query("recursionLevel", "oneLevel");
        folder_req.accept_statuses = vec![404];
        let folder = self.api.send(&folder_req, c).await?;
        if folder.status != 404 {
            let json = folder.json();
            let mut files: Vec<String> = json
                .as_ref()
                .filter(|j| j.is_object())
                .map(|j| j.objects("value"))
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.get("isFolder") != Some(&Value::Bool(true)))
                .filter_map(|e| e.str("path"))
                .filter(|p| is_markdown(p))
                .map(str::to_owned)
                .collect();
            files.sort_by(|a, b| locale_compare(a, b));
            for path in files {
                if out.len() >= MAX_TEMPLATES {
                    break;
                }
                let Some(body) = self.read_template(&loc, &path, c).await? else {
                    continue;
                };
                let name = path.rsplit('/').next().unwrap_or(&path);
                let is_default =
                    name.to_lowercase() == "default.md" && !out.iter().any(|t| t.name == "default");
                out.push(HostedPrTemplate {
                    name: if is_default {
                        "default".to_owned()
                    } else {
                        name.to_owned()
                    },
                    body,
                });
            }
        }
        // `default` first, then by name.
        out.sort_by(|a, b| match (a.name == "default", b.name == "default") {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (false, false) => locale_compare(&a.name, &b.name),
        });
        Ok(out)
    }
}
