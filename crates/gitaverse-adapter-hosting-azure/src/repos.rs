//! Repository, fork and repository-creation operations of the Azure DevOps provider (port of
//! `repos.ts`).

use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace, utf16_len};
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    HostedForkSpec, HostedPage, HostedPageQuery, HostedRepo, HostedRepoId, HostedRepoQuery,
    HostedRepoSpec, HostingForks, HttpMethod,
};
use serde_json::{Map, Value, json};

use crate::api::{bad_response, invalid, slice_by_cursor};
use crate::mappers::map_repo;
use crate::provider::{AzureProvider, scoped};
use crate::remote_path::{AzureLocation, collection_url, repo_api_url, split_owner};
use crate::transport::AzureRequest;
use crate::util::{js_trim, locale_compare};

const ZERO_OID: &str = "0000000000000000000000000000000000000000";
/// Organisations enumerated when a listing names no owner.
const MAX_ORGANIZATIONS: usize = 50;

/// `[\\/:*?"<>|;#$*{},+=[\]]`.
fn is_forbidden_name_char(c: char) -> bool {
    matches!(
        c,
        '\\' | '/'
            | ':'
            | '*'
            | '?'
            | '"'
            | '<'
            | '>'
            | '|'
            | ';'
            | '#'
            | '$'
            | '{'
            | '}'
            | ','
            | '+'
            | '='
            | '['
            | ']'
    )
}

/// Validates a repository name against Azure's rules: not empty, no reserved characters, no
/// leading or trailing space or period, at most 64 characters, no control characters.
///
/// # Errors
///
/// `InvalidArgument` (`details.name`) for a name Azure refuses.
pub(crate) fn validate_repo_name(name: &str) -> Result<()> {
    let first_bad = name
        .chars()
        .next()
        .is_some_and(|c| is_js_whitespace(c) || c == '.');
    let last_bad = name
        .chars()
        .next_back()
        .is_some_and(|c| is_js_whitespace(c) || c == '.');
    let bad = js_trim(name).is_empty()
        || utf16_len(name) > 64
        || name.chars().any(is_forbidden_name_char)
        || first_bad
        || last_bad
        || name.chars().any(|c| c <= '\u{1f}');
    if bad {
        return Err(invalid(
            "hosting.azure.repoName",
            "The repository name is not valid on Azure DevOps.",
        )
        .with_detail("name", name));
    }
    Ok(())
}

impl AzureProvider {
    fn map_all(&self, values: &[JsonObject], org: &str) -> Vec<HostedRepo> {
        values
            .iter()
            .filter_map(|j| map_repo(j, org, &self.api.env))
            .collect()
    }

    /// Organisations (collections) the user belongs to; cloud: accounts API, server:
    /// collections.
    async fn organizations(&self, c: &CallOptions) -> Result<Vec<String>> {
        let me = self.api.connection(&self.api.root, c).await?;
        let (req, key) = if self.api.cloud {
            (
                AzureRequest::get("https://app.vssps.visualstudio.com/_apis/accounts")
                    .query("memberId", &me.user_id),
                "accountName",
            )
        } else {
            (
                AzureRequest::get(format!("{}/_apis/projectCollections", self.api.root)),
                "name",
            )
        };
        let values = self.api.values(req, c).await?;
        Ok(values
            .iter()
            .filter_map(|a| a.str(key).map(str::to_owned))
            .take(MAX_ORGANIZATIONS)
            .collect())
    }

    pub(crate) async fn list_repos(
        &self,
        query: &HostedRepoQuery,
        c: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let owner = query
            .owner
            .as_deref()
            .map(js_trim)
            .filter(|o| !o.is_empty());
        let mut all: Vec<HostedRepo> = Vec::new();
        if let Some(owner) = owner {
            let parts: Vec<&str> = owner.split('/').collect();
            if parts.len() > 2 || parts.iter().any(|p| js_trim(p).is_empty()) {
                return Err(invalid(
                    "hosting.azure.owner",
                    "The owner must be \"<organization>\" or \"<organization>/<project>\".",
                )
                .with_detail("owner", owner));
            }
            let org = parts.first().copied().unwrap_or_default();
            let base = collection_url(&self.api.root, org);
            let url = match parts.get(1) {
                None => format!("{base}/_apis/git/repositories"),
                Some(project) => format!(
                    "{base}/{}/_apis/git/repositories",
                    encode_uri_component(project)
                ),
            };
            let values = self.api.values(AzureRequest::get(url), c).await?;
            all = self.map_all(&values, org);
        } else {
            for org in self.organizations(c).await? {
                let url = format!(
                    "{}/_apis/git/repositories",
                    collection_url(&self.api.root, &org)
                );
                match self.api.values(AzureRequest::get(url), c).await {
                    Ok(values) => all.extend(self.map_all(&values, &org)),
                    // An organisation the token cannot read (other tenant, narrow scope) is
                    // skipped.
                    Err(e) if matches!(e.code(), ErrorCode::AuthFailed | ErrorCode::NotFound) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        if let Some(needle) = query
            .search
            .as_deref()
            .map(|s| js_trim(s).to_lowercase())
            .filter(|s| !s.is_empty())
        {
            all.retain(|r| r.id.name.to_lowercase().contains(&needle));
        }
        all.sort_by(|a, b| {
            let ka = format!("{}/{}", a.id.owner, a.id.name).to_lowercase();
            let kb = format!("{}/{}", b.id.owner, b.id.name).to_lowercase();
            locale_compare(&ka, &kb)
        });
        slice_by_cursor(all, &query.page)
    }

    pub(crate) async fn fetch_repo(
        &self,
        loc: &AzureLocation,
        c: &CallOptions,
    ) -> Result<HostedRepo> {
        let r = self
            .api
            .object(&AzureRequest::get(repo_api_url(loc)), c)
            .await?;
        map_repo(&r, &loc.org, &self.api.env).ok_or_else(|| bad_response("repository"))
    }

    async fn fork_list(
        &self,
        id: &HostedRepoId,
        page: &HostedPageQuery,
        c: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let loc = self.api.loc(id)?;
        let conn = self.api.connection(&loc.collection_url, c).await?;
        let url = format!(
            "{}/forks/{}",
            repo_api_url(&loc),
            encode_uri_component(&conn.instance_id)
        );
        let values = self.api.values(AzureRequest::get(url), c).await?;
        slice_by_cursor(self.map_all(&values, &loc.org), page)
    }

    async fn fork_create(
        &self,
        id: &HostedRepoId,
        spec: &HostedForkSpec,
        c: &CallOptions,
    ) -> Result<HostedRepo> {
        let loc = self.api.loc(id)?;
        let name = spec.name.as_deref().unwrap_or(&loc.repo);
        validate_repo_name(name)?;
        let project = target_project(spec.owner.as_deref(), &loc.org, &loc.project)?;
        let src = self
            .api
            .object(&AzureRequest::get(repo_api_url(&loc)), c)
            .await?;
        let src_id = src.str("id").ok_or_else(|| bad_response("repository"))?;
        let src_project_id = src.obj("project").and_then(|p| p.str("id"));
        let pid = self
            .api
            .project_id(&loc.collection_url, &project, c)
            .await?;
        let mut parent = Map::new();
        parent.insert("id".into(), Value::from(src_id));
        if let Some(p) = src_project_id {
            parent.insert("project".into(), json!({ "id": p }));
        }
        let req = AzureRequest::new(
            HttpMethod::Post,
            format!("{}/_apis/git/repositories", loc.collection_url),
        )
        .json(json!({
            "name": name,
            "project": { "id": pid },
            "parentRepository": Value::Object(parent),
        }))
        .idempotent(false);
        let created = self.api.object(&req, c).await?;
        map_repo(&created, &loc.org, &self.api.env).ok_or_else(|| bad_response("repository"))
    }

    pub(crate) async fn create_repository(
        &self,
        spec: &HostedRepoSpec,
        c: &CallOptions,
    ) -> Result<HostedRepo> {
        validate_repo_name(&spec.name)?;
        let Some((org, project)) = spec.owner.as_deref().and_then(split_owner) else {
            return Err(invalid(
                "hosting.azure.owner",
                "Creating a repository needs an owner of the form \"<organization>/<project>\".",
            )
            .with_detail("owner", spec.owner.clone().unwrap_or_default()));
        };
        let loc = AzureLocation {
            collection_url: collection_url(&self.api.root, &org),
            org,
            project,
            repo: spec.name.clone(),
        };
        let pid = self
            .api
            .project_id(&loc.collection_url, &loc.project, c)
            .await?;
        // Azure repositories have no description or visibility of their own (the project
        // decides).
        let req = AzureRequest::new(
            HttpMethod::Post,
            format!(
                "{}/{}/_apis/git/repositories",
                loc.collection_url,
                encode_uri_component(&loc.project)
            ),
        )
        .json(json!({ "name": spec.name, "project": { "id": pid } }))
        .idempotent(false);
        let made = self.api.object(&req, c).await?;
        let repo_id = made
            .str("id")
            .ok_or_else(|| bad_response("repository"))?
            .to_owned();
        let created = AzureLocation {
            repo: repo_id,
            ..loc
        };
        if spec.initialize {
            let description = spec.description.as_deref().unwrap_or_default();
            let readme = if description.is_empty() {
                format!("# {}\n", spec.name)
            } else {
                format!("# {}\n\n{description}\n", spec.name)
            };
            let push = AzureRequest::new(
                HttpMethod::Post,
                format!("{}/pushes", repo_api_url(&created)),
            )
            .json(json!({
                "refUpdates": [{ "name": "refs/heads/main", "oldObjectId": ZERO_OID }],
                "commits": [{
                    "comment": "Initial commit",
                    "changes": [{
                        "changeType": "add",
                        "item": { "path": "/README.md" },
                        "newContent": { "content": readme, "contentType": "rawtext" },
                    }],
                }],
            }))
            .idempotent(false);
            if let Err(pushed) = self.api.object(&push, c).await {
                // Roll back: a half-initialised repository the caller never saw would be
                // orphaned. Uncancellable on purpose.
                let undo = AzureRequest::new(HttpMethod::Delete, repo_api_url(&created));
                let rolled_back = self.api.send(&undo, &CallOptions::default()).await.is_ok();
                return Err(with_rolled_back(pushed, rolled_back));
            }
        }
        self.fetch_repo(&created, c).await
    }
}

fn with_rolled_back(error: AppError, rolled_back: bool) -> AppError {
    error.with_detail("rolledBack", rolled_back)
}

/// Target project of a fork: `<org>/<project>` or `<project>` of the same organisation, the
/// source's project when absent.
fn target_project(owner: Option<&str>, org: &str, fallback: &str) -> Result<String> {
    let Some(owner) = owner.filter(|o| !js_trim(o).is_empty()) else {
        return Ok(fallback.to_owned());
    };
    if let Some((split_org, project)) = split_owner(owner) {
        if split_org.to_lowercase() == org.to_lowercase() {
            return Ok(project);
        }
        return Err(invalid(
            "hosting.azure.crossOrg",
            "A fork must stay in the same organization.",
        )
        .with_detail("owner", owner));
    }
    if owner.contains('/') {
        return Err(invalid(
            "hosting.azure.owner",
            "The owner must be \"<organization>/<project>\" or a project name.",
        )
        .with_detail("owner", owner));
    }
    Ok(owner.to_owned())
}

impl HostingForks for AzureProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        page: &'a HostedPageQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.fork_list(repo, page, c)) })
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.fork_create(repo, spec, c)) })
    }
}
