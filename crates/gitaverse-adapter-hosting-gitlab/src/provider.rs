//! `HostingProviderPort` over the GitLab REST API v4 (GitLab.com and self-managed). Port of
//! `provider.ts`.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace, utf16_len};
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    HostedAffiliation, HostedCiStatus, HostedDiffSide, HostedForkSpec, HostedIssue,
    HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedIssueState, HostedIssueStateFilter,
    HostedMergeMethod, HostedMergeResult, HostedMergeSpec, HostedPage, HostedPageQuery,
    HostedPrQuery, HostedPrSpec, HostedPrStateFilter, HostedPrTemplate, HostedPullRequest,
    HostedRepo, HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReview, HostedReviewEvent,
    HostedReviewSpec, HostedSshKey, HostedUser, HostingForks, HostingIssues, HostingProviderPort,
    HostingPullRequests, HttpMethod,
};
use serde_json::{Map, Value};

use crate::client::{ApiRequest, ApiResponse, GitlabClient};
use crate::errors::{RawResponse, bad_payload, gitlab_error, invalid};
use crate::mappers::{
    MAX_SAFE_INTEGER, MrContext, PayloadError, ResolvedSource, fork_source_id, js_number_text,
    map_ci_status, map_issue, map_list, map_merge_request, map_repo, map_template, map_user,
    mapped, render_change, strip_draft_prefix,
};
use crate::urls::{Query, check_repo_id, next_cursor, page_params, project_path};

const MAX_TEMPLATES: usize = 20;
const MAX_STATUS_PAGES: usize = 5;
const MAX_FORK_LOOKUPS: usize = 20;
const MAX_USER_LOOKUPS: usize = 50;
const SOURCE_TTL: Duration = Duration::from_mins(5);
const SOURCE_CACHE_MAX: usize = 200;
const REBASE_POLLS: usize = 20;
const REBASE_POLL: Duration = Duration::from_secs(1);

/// The factory id of this provider.
pub(crate) const GITLAB_ID: &str = "gitlab";

#[expect(
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "builds an optional query value in place"
)]
fn some(value: impl ToString) -> Option<String> {
    Some(value.to_string())
}

fn page_of<T>(items: Vec<T>, res: &ApiResponse) -> HostedPage<T> {
    HostedPage {
        items,
        next_cursor: next_cursor(&res.headers),
    }
}

/// A positive safe integer (TS `positive`; Rust numbers are never fractional or negative).
fn positive(n: u64, what: NumberKind) -> Result<u64> {
    let max = u64::try_from(MAX_SAFE_INTEGER).unwrap_or(u64::MAX);
    if n > 0 && n <= max {
        return Ok(n);
    }
    Err(match what {
        NumberKind::Issue => invalid(
            "hosting.gitlab.badNumber",
            "The issue number must be a positive integer.",
        ),
        NumberKind::MergeRequest => invalid(
            "hosting.gitlab.badNumber",
            "The merge request number must be a positive integer.",
        ),
    })
}

#[derive(Debug, Clone, Copy)]
enum NumberKind {
    Issue,
    MergeRequest,
}

fn same_repo_id(a: &HostedRepoId, b: &HostedRepoId) -> bool {
    a.owner.to_lowercase() == b.owner.to_lowercase()
        && a.name.to_lowercase() == b.name.to_lowercase()
}

/// Labels as GitLab's comma-separated list.
fn comma_labels(labels: &[String]) -> Result<String> {
    if labels
        .iter()
        .any(|l| l.contains(',') || l.trim_matches(is_js_whitespace).is_empty())
    {
        return Err(invalid(
            "hosting.gitlab.badLabel",
            "Labels must not be empty or contain commas.",
        ));
    }
    Ok(labels.join(","))
}

/// A Markdown fence longer than every backtick run of `text` (at least three backticks).
fn fence(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

fn is_blank(text: &str) -> bool {
    text.trim_matches(is_js_whitespace).is_empty()
}

/// TS `sshKeyPattern`:
/// `^(?:ssh-[a-z0-9-]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/]+={0,3}(?: [^\r\n]*)?$`.
fn is_ssh_public_key(key: &str) -> bool {
    let Some((kind, rest)) = key.split_once(' ') else {
        return false;
    };
    let tail_ok =
        |tail: &str, allowed: &dyn Fn(u8) -> bool| !tail.is_empty() && tail.bytes().all(allowed);
    let kind_ok = if let Some(tail) = kind.strip_prefix("ssh-") {
        tail_ok(tail, &|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
        })
    } else if let Some(tail) = kind.strip_prefix("ecdsa-sha2-nistp") {
        tail_ok(tail, &|b| b.is_ascii_digit())
    } else if let Some(tail) = kind.strip_prefix("sk-") {
        tail_ok(tail, &|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'@' | b'.' | b'-')
        })
    } else {
        false
    };
    if !kind_ok {
        return false;
    }
    let (data, comment) = match rest.split_once(' ') {
        Some((data, comment)) => (data, Some(comment)),
        None => (rest, None),
    };
    let body = data.trim_end_matches('=');
    let padding = data.len() - body.len();
    let data_ok = !body.is_empty()
        && padding <= 3
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
    data_ok && comment.is_none_or(|c| !c.contains(['\r', '\n']))
}

fn has_control(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'))
}

/// The id of the note a discussion or note answer created.
fn note_id(json: &Value) -> Option<String> {
    let o = json.as_object()?;
    let note = match o.get("notes").and_then(Value::as_array) {
        None => o,
        Some(notes) => notes.last()?.as_object()?,
    };
    note.get("id")
        .and_then(Value::as_number)
        .map(js_number_text)
}

/// The id of an object payload when it is a JSON number (TS `typeof id === 'number'`).
fn number_id(json: &Value) -> Option<Value> {
    json.get("id").filter(|v| v.is_number()).cloned()
}

fn head_changed() -> AppError {
    gitlab_error(
        ErrorCode::PreconditionFailed,
        Message::new(
            "hosting.gitlab.headChanged",
            "The merge request head changed since it was reviewed.",
        ),
    )
    .with_detail("reason", "headChanged")
}

fn create_error(res: &RawResponse) -> Option<AppError> {
    (res.status == 409).then(|| {
        gitlab_error(
            ErrorCode::PreconditionFailed,
            Message::new(
                "hosting.gitlab.alreadyExists",
                "An open merge request already exists for this branch pair.",
            ),
        )
        .with_detail("status", 409_u32)
        .with_detail("reason", "alreadyExists")
    })
}

fn merge_error(res: &RawResponse) -> Option<AppError> {
    (res.status == 409).then(|| head_changed().with_detail("status", 409_u32))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A connection to one GitLab instance (GitLab.com or self-managed).
///
/// The fork source repositories of merge requests are cached for five minutes (at most 200
/// projects), as in TypeScript.
pub struct GitlabProvider {
    client: GitlabClient,
    host: String,
    sources: Mutex<HashMap<u64, (Duration, ResolvedSource)>>,
}

impl std::fmt::Debug for GitlabProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitlabProvider")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl GitlabProvider {
    /// A connection over `client` (whose context names the host).
    pub fn new(client: GitlabClient) -> Self {
        let host = client.host().to_lowercase();
        Self {
            client,
            host,
            sources: Mutex::new(HashMap::new()),
        }
    }

    fn repo_page(&self, res: &ApiResponse) -> Result<HostedPage<HostedRepo>> {
        let items = map_list(res.json(), "projects", |e| map_repo(e, &self.host))?;
        Ok(page_of(items, res))
    }

    fn web_clone_url(&self, repo: &HostedRepoId) -> String {
        let web = self
            .client
            .bases()
            .map_or_else(|_| format!("https://{}", self.host), |b| b.web.clone());
        format!("{web}/{}/{}.git", repo.owner, repo.name)
    }

    // -----------------------------------------------------------------------------------------
    // Users and repositories
    // -----------------------------------------------------------------------------------------

    async fn current_user_in(&self, scope: &CallOptions) -> Result<HostedUser> {
        let r = self
            .client
            .call(&ApiRequest::get("user").require_auth(), scope)
            .await?;
        mapped("user", || map_user(r.json()))
    }

    async fn repos_in(
        &self,
        query: &HostedRepoQuery,
        scope: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let page = page_params(&query.page)?;
        let mut q: Query = page.query();
        q.extend([
            ("order_by", some("last_activity_at")),
            ("sort", some("desc")),
            ("search", query.search.clone()),
            ("simple", some(false)),
        ]);
        let mut path = "projects".to_owned();
        if let Some(owner) = &query.owner {
            check_repo_id(&HostedRepoId {
                host: self.host.clone(),
                owner: owner.clone(),
                name: "x".to_owned(),
            })?;
            let enc = encode_uri_component(owner);
            let mut group_query = q.clone();
            group_query.push(("include_subgroups", some(true)));
            let group = self
                .client
                .call(
                    &ApiRequest::get(format!("groups/{enc}/projects")).query(group_query),
                    scope,
                )
                .await;
            match group {
                Ok(res) => return self.repo_page(&res),
                Err(e) if e.code() != ErrorCode::NotFound => return Err(e),
                Err(_) => {}
            }
            path = format!("users/{enc}/projects");
        } else if query.affiliation == Some(HostedAffiliation::Member) {
            q.push(("membership", some(true)));
        } else {
            q.push(("owned", some(true)));
        }
        let r = self
            .client
            .call(&ApiRequest::get(path).query(q), scope)
            .await?;
        self.repo_page(&r)
    }

    async fn repo_in(&self, id: &HostedRepoId, scope: &CallOptions) -> Result<HostedRepo> {
        let p = project_path(id)?;
        let r = self.client.call(&ApiRequest::get(p), scope).await?;
        mapped("project", || map_repo(r.json(), &self.host))
    }

    async fn forks_list_in(
        &self,
        repo: &HostedRepoId,
        page: &HostedPageQuery,
        scope: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let p = project_path(repo)?;
        let pp = page_params(page)?;
        let mut q = pp.query();
        q.push(("order_by", some("last_activity_at")));
        let r = self
            .client
            .call(&ApiRequest::get(format!("{p}/forks")).query(q), scope)
            .await?;
        self.repo_page(&r)
    }

    async fn forks_create_in(
        &self,
        repo: &HostedRepoId,
        spec: &HostedForkSpec,
        scope: &CallOptions,
    ) -> Result<HostedRepo> {
        let p = project_path(repo)?;
        let mut body = Map::new();
        if let Some(owner) = &spec.owner {
            body.insert("namespace_path".into(), owner.clone().into());
        }
        if let Some(name) = &spec.name {
            if is_blank(name) {
                return Err(invalid(
                    "hosting.gitlab.badName",
                    "The fork name must not be empty.",
                ));
            }
            body.insert("name".into(), name.clone().into());
            body.insert("path".into(), name.clone().into());
        }
        let r = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Post, format!("{p}/fork")).body(body.into()),
                scope,
            )
            .await?;
        mapped("project", || map_repo(r.json(), &self.host))
    }

    async fn create_repo_in(
        &self,
        spec: &HostedRepoSpec,
        scope: &CallOptions,
    ) -> Result<HostedRepo> {
        if is_blank(&spec.name) {
            return Err(invalid(
                "hosting.gitlab.badName",
                "The repository name must not be empty.",
            ));
        }
        let mut body = Map::new();
        body.insert("name".into(), spec.name.clone().into());
        body.insert("path".into(), spec.name.clone().into());
        body.insert(
            "visibility".into(),
            (if spec.private { "private" } else { "public" }).into(),
        );
        body.insert("initialize_with_readme".into(), spec.initialize.into());
        if let Some(description) = &spec.description {
            body.insert("description".into(), description.clone().into());
        }
        if let Some(owner) = &spec.owner {
            let ns = self
                .client
                .call(
                    &ApiRequest::get(format!("namespaces/{}", encode_uri_component(owner))),
                    scope,
                )
                .await?;
            let id =
                number_id(ns.json()).ok_or_else(|| bad_payload("Unexpected GitLab namespace."))?;
            body.insert("namespace_id".into(), id);
        }
        let r = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Post, "projects").body(body.into()),
                scope,
            )
            .await?;
        mapped("project", || map_repo(r.json(), &self.host))
    }

    // -----------------------------------------------------------------------------------------
    // Merge requests
    // -----------------------------------------------------------------------------------------

    async fn pr_list_in(
        &self,
        repo: &HostedRepoId,
        query: &HostedPrQuery,
        scope: &CallOptions,
    ) -> Result<HostedPage<HostedPullRequest>> {
        let p = project_path(repo)?;
        let pp = page_params(&query.page)?;
        let state = match query.state.unwrap_or(HostedPrStateFilter::Open) {
            HostedPrStateFilter::Open => "opened",
            HostedPrStateFilter::Closed => "closed",
            HostedPrStateFilter::Merged => "merged",
            HostedPrStateFilter::All => "all",
        };
        // `owner:branch` filters by branch name only.
        let source_branch = query
            .head
            .as_deref()
            .map(|h| h.split_once(':').map_or(h, |(_, branch)| branch).to_owned());
        let mut q = pp.query();
        q.extend([
            ("state", some(state)),
            ("order_by", some("updated_at")),
            ("sort", some("desc")),
            ("author_username", query.author.clone()),
            ("assignee_username", query.assignee.clone()),
            ("reviewer_username", query.reviewer.clone()),
            ("source_branch", source_branch),
            ("target_branch", query.base.clone()),
            ("search", query.search.clone()),
        ]);
        let r = self
            .client
            .call(
                &ApiRequest::get(format!("{p}/merge_requests")).query(q),
                scope,
            )
            .await?;
        let Some(list) = r.json().as_array() else {
            return Err(bad_payload("Unexpected GitLab merge requests: not a list."));
        };
        let sources = self.resolve_sources(list, scope).await?;
        let items = map_list(r.json(), "merge requests", |e| {
            self.map_mr(e, repo, &sources, None)
        })?;
        Ok(page_of(items, &r))
    }

    async fn pr_get_in(
        &self,
        repo: &HostedRepoId,
        number: u64,
        scope: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let mr = self.fetch_mr(repo, number, scope).await?;
        let approvals = self.approvals(repo, number, scope).await?;
        self.map_one(&mr, repo, scope, approvals.as_ref()).await
    }

    async fn fetch_mr(
        &self,
        repo: &HostedRepoId,
        number: u64,
        scope: &CallOptions,
    ) -> Result<Value> {
        let p = project_path(repo)?;
        let n = positive(number, NumberKind::MergeRequest)?;
        let r = self
            .client
            .call(&ApiRequest::get(format!("{p}/merge_requests/{n}")), scope)
            .await?;
        match r.json {
            Some(v @ Value::Object(_)) => Ok(v),
            _ => Err(bad_payload("Unexpected GitLab merge request.")),
        }
    }

    /// Approvals are best effort: a failure other than a cancellation only loses `approved`.
    async fn approvals(
        &self,
        repo: &HostedRepoId,
        number: u64,
        scope: &CallOptions,
    ) -> Result<Option<JsonObject>> {
        let p = project_path(repo)?;
        match self
            .client
            .call(
                &ApiRequest::get(format!("{p}/merge_requests/{number}/approvals")),
                scope,
            )
            .await
        {
            Ok(r) => Ok(r.json().as_object().cloned()),
            Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => Err(e),
            Err(_) => Ok(None),
        }
    }

    async fn map_one(
        &self,
        mr: &Value,
        repo: &HostedRepoId,
        scope: &CallOptions,
        approvals: Option<&JsonObject>,
    ) -> Result<HostedPullRequest> {
        let sources = self
            .resolve_sources(std::slice::from_ref(mr), scope)
            .await?;
        mapped("merge request", || {
            self.map_mr(mr, repo, &sources, approvals)
        })
    }

    fn map_mr(
        &self,
        x: &Value,
        base: &HostedRepoId,
        sources: &HashMap<u64, ResolvedSource>,
        approvals: Option<&JsonObject>,
    ) -> std::result::Result<HostedPullRequest, PayloadError> {
        let source = fork_source_id(x).and_then(|id| sources.get(&id.key));
        let base_clone_url = self.web_clone_url(base);
        map_merge_request(
            x,
            &MrContext {
                base,
                base_clone_url: &base_clone_url,
                source,
                approvals,
            },
        )
    }

    /// Resolves the repositories of fork head sides (one lookup per distinct project, cached).
    async fn resolve_sources(
        &self,
        mrs: &[Value],
        scope: &CallOptions,
    ) -> Result<HashMap<u64, ResolvedSource>> {
        let mut out: HashMap<u64, ResolvedSource> = HashMap::new();
        let now = self.client_now();
        let mut lookups = 0;
        for mr in mrs {
            let Some(id) = fork_source_id(mr) else {
                continue;
            };
            if out.contains_key(&id.key) {
                continue;
            }
            let cached = lock(&self.sources).get(&id.key).cloned();
            if let Some((at, value)) = cached
                && now.saturating_sub(at) < SOURCE_TTL
            {
                out.insert(id.key, value);
                continue;
            }
            if lookups >= MAX_FORK_LOOKUPS {
                out.insert(id.key, ResolvedSource::default());
                continue;
            }
            lookups += 1;
            let value = match self
                .client
                .call(&ApiRequest::get(format!("projects/{}", id.text)), scope)
                .await
            {
                Ok(r) => match mapped("project", || map_repo(r.json(), &self.host)) {
                    Ok(repo) => ResolvedSource {
                        clone_url: Some(repo.https_clone_url),
                        repo: Some(repo.id),
                    },
                    Err(_) => ResolvedSource::default(),
                },
                Err(e) if matches!(e.code(), ErrorCode::NotFound | ErrorCode::AuthFailed) => {
                    ResolvedSource::default()
                }
                Err(e) => return Err(e),
            };
            {
                let mut cache = lock(&self.sources);
                if cache.len() >= SOURCE_CACHE_MAX {
                    cache.clear();
                }
                cache.insert(id.key, (now, value.clone()));
            }
            out.insert(id.key, value);
        }
        Ok(out)
    }

    fn client_now(&self) -> Duration {
        Duration::from_millis(u64::try_from(self.client.now_ms()).unwrap_or(0))
    }

    /// Usernames to ids, in order; an unknown user is `InvalidArgument`.
    async fn user_ids(&self, names: &[String], scope: &CallOptions) -> Result<Vec<Value>> {
        if names.len() > MAX_USER_LOOKUPS {
            return Err(invalid("hosting.gitlab.tooManyUsers", "Too many users."));
        }
        let mut ids = Vec::new();
        for name in names {
            if is_blank(name) {
                return Err(invalid(
                    "hosting.gitlab.badUser",
                    "A user name must not be empty.",
                ));
            }
            let r = self
                .client
                .call(
                    &ApiRequest::get("users").query(vec![("username", some(name))]),
                    scope,
                )
                .await?;
            let wanted = name.to_lowercase();
            let hit = r
                .json()
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .find(|u| {
                    u.str("username")
                        .is_some_and(|n| n.to_lowercase() == wanted)
                });
            let Some(id) = hit.and_then(number_id) else {
                return Err(gitlab_error(
                    ErrorCode::InvalidArgument,
                    Message::new(
                        "hosting.gitlab.unknownUser",
                        "GitLab has no user \"{user}\".",
                    )
                    .with_param("user", name.as_str()),
                )
                .with_detail("user", name.as_str()));
            };
            ids.push(id);
        }
        Ok(ids)
    }

    async fn pr_create_in(
        &self,
        repo: &HostedRepoId,
        spec: &HostedPrSpec,
        scope: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let base = project_path(repo)?;
        if is_blank(&spec.title) {
            return Err(invalid(
                "hosting.gitlab.badTitle",
                "The merge request title must not be empty.",
            ));
        }
        if is_blank(&spec.head.branch) || is_blank(&spec.base) {
            return Err(invalid(
                "hosting.gitlab.badBranch",
                "Head and base branch names must not be empty.",
            ));
        }
        let labels = comma_labels(&spec.labels)?;
        let assignees = self.user_ids(&spec.assignees, scope).await?;
        let reviewers = self.user_ids(&spec.reviewers, scope).await?;
        let title = if spec.draft && strip_draft_prefix(&spec.title).is_none() {
            format!("Draft: {}", spec.title)
        } else {
            spec.title.clone()
        };
        let mut body = Map::new();
        body.insert("source_branch".into(), spec.head.branch.clone().into());
        body.insert("target_branch".into(), spec.base.clone().into());
        body.insert("title".into(), title.into());
        body.insert("description".into(), spec.body.clone().into());
        if !spec.labels.is_empty() {
            body.insert("labels".into(), labels.into());
        }
        if !assignees.is_empty() {
            body.insert("assignee_ids".into(), assignees.into());
        }
        if !reviewers.is_empty() {
            body.insert("reviewer_ids".into(), reviewers.into());
        }
        let mut target = base.clone();
        if let Some(fork) = &spec.head.repo
            && !same_repo_id(fork, repo)
        {
            let src = project_path(fork)?;
            let project = self
                .client
                .call(&ApiRequest::get(base.clone()), scope)
                .await?;
            let target_id = number_id(project.json())
                .ok_or_else(|| bad_payload("Unexpected GitLab project."))?;
            body.insert("target_project_id".into(), target_id);
            target = src;
        }
        let r = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Post, format!("{target}/merge_requests"))
                    .body(body.into())
                    .map_error(create_error),
                scope,
            )
            .await?;
        match &r.json {
            Some(mr @ Value::Object(_)) => self.map_one(mr, repo, scope, None).await,
            _ => Err(bad_payload("Unexpected GitLab merge request.")),
        }
    }

    async fn merge_in(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedMergeSpec,
        scope: &CallOptions,
    ) -> Result<HostedMergeResult> {
        let p = project_path(repo)?;
        let n = positive(number, NumberKind::MergeRequest)?;
        let mut expected = spec.expected_head_sha.as_deref().map(str::to_lowercase);
        if let Some(e) = &expected
            && !((7..=64).contains(&e.len())
                && e.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        {
            return Err(invalid(
                "hosting.gitlab.badSha",
                "expectedHeadSha is not a commit id.",
            ));
        }
        let base = format!("{p}/merge_requests/{n}");
        if spec.method == HostedMergeMethod::Rebase {
            expected = Some(self.rebase(&base, expected.as_deref(), scope).await?);
        } else if let Some(e) = expected.as_deref()
            && e.len() != 40
            && e.len() != 64
        {
            // GitLab compares `sha` exactly: resolve an abbreviated id to the full head first.
            expected = Some(self.check_head(&base, Some(e), scope).await?);
        }
        let message = [spec.title.as_deref(), spec.message.as_deref()]
            .into_iter()
            .flatten()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut body = Map::new();
        if let Some(e) = expected {
            body.insert("sha".into(), e.into());
        }
        if spec.method == HostedMergeMethod::Squash {
            body.insert("squash".into(), true.into());
            if !message.is_empty() {
                body.insert("squash_commit_message".into(), message.into());
            }
        } else if !message.is_empty() {
            body.insert("merge_commit_message".into(), message.into());
        }
        // TS: `if (spec.deleteBranch !== undefined) body.should_remove_source_branch = ...`, so
        // an unset flag keeps the merge request's own "delete source branch" setting.
        if let Some(delete) = spec.delete_branch {
            body.insert("should_remove_source_branch".into(), delete.into());
        }
        let r = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Put, format!("{base}/merge"))
                    .body(body.into())
                    .map_error(merge_error),
                scope,
            )
            .await?;
        let answer = r.json();
        let sha = match answer.get("merge_commit_sha") {
            Some(v) if !v.is_null() => Some(v),
            _ => answer.get("squash_commit_sha"),
        };
        Ok(HostedMergeResult {
            merged: answer.str("state") == Some("merged"),
            sha: sha
                .and_then(Value::as_str)
                .filter(|x| !x.is_empty())
                .map(str::to_owned),
        })
    }

    /// The current head sha (lower case); `headChanged` when it does not start with
    /// `expected`.
    async fn check_head(
        &self,
        base: &str,
        expected: Option<&str>,
        scope: &CallOptions,
    ) -> Result<String> {
        let before = self.client.call(&ApiRequest::get(base), scope).await?;
        match before.json().str("sha") {
            Some(head) if expected.is_none_or(|e| head.to_lowercase().starts_with(e)) => {
                Ok(head.to_lowercase())
            }
            _ => Err(head_changed()),
        }
    }

    /// Rebases the source branch and waits for it; returns the new head sha.
    async fn rebase(
        &self,
        base: &str,
        expected: Option<&str>,
        scope: &CallOptions,
    ) -> Result<String> {
        if expected.is_some() {
            self.check_head(base, expected, scope).await?;
        }
        self.client
            .call(
                &ApiRequest::new(HttpMethod::Put, format!("{base}/rebase"))
                    .body(Value::Object(Map::new())),
                scope,
            )
            .await?;
        for _ in 0..REBASE_POLLS {
            let poll = self
                .client
                .call(
                    &ApiRequest::get(base).query(vec![("include_rebase_in_progress", some(true))]),
                    scope,
                )
                .await?;
            let o = poll.json();
            if o.bool("rebase_in_progress") != Some(true) {
                if let Some(failure) = o.str("merge_error").filter(|f| !f.is_empty()) {
                    return Err(gitlab_error(
                        ErrorCode::PreconditionFailed,
                        Message::new(
                            "hosting.gitlab.rebaseFailed",
                            "GitLab could not rebase: {failure}",
                        )
                        .with_param("failure", failure),
                    )
                    .with_detail("reason", "notMergeable"));
                }
                return o
                    .str("sha")
                    .map(str::to_lowercase)
                    .ok_or_else(|| bad_payload("Unexpected GitLab merge request."));
            }
            self.client.sleep(REBASE_POLL, scope).await?;
        }
        Err(gitlab_error(
            ErrorCode::PreconditionFailed,
            Message::new(
                "hosting.gitlab.rebaseInProgress",
                "GitLab is still rebasing the merge request.",
            ),
        )
        .with_detail("reason", "rebaseInProgress")
        .retryable(true))
    }

    async fn review_in(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedReviewSpec,
        scope: &CallOptions,
    ) -> Result<HostedReview> {
        let p = project_path(repo)?;
        let n = positive(number, NumberKind::MergeRequest)?;
        if spec.event == HostedReviewEvent::RequestChanges {
            return Err(gitlab_error(
                ErrorCode::Unsupported,
                Message::new(
                    "hosting.gitlab.unsupported",
                    "GitLab has no REST endpoint to request changes.",
                ),
            )
            .with_detail("feature", "review.requestChanges"));
        }
        let text = spec.body.trim_matches(is_js_whitespace);
        if spec.event == HostedReviewEvent::Comment && text.is_empty() && spec.comments.is_empty() {
            return Err(invalid(
                "hosting.gitlab.emptyReview",
                "A comment review needs a body or line comments.",
            ));
        }
        for c in &spec.comments {
            if c.path.is_empty() || c.line < 1 {
                return Err(invalid(
                    "hosting.gitlab.badComment",
                    "A line comment needs a path and a line number of 1 or more.",
                ));
            }
            if c.suggestion.is_some() && c.side == HostedDiffSide::Left {
                return Err(invalid(
                    "hosting.gitlab.badComment",
                    "A suggestion can only change the new (right) side.",
                ));
            }
        }
        let mr = self.fetch_mr(repo, n, scope).await?;
        let web_url = mr.str("web_url").map(str::to_owned);
        let base = format!("{p}/merge_requests/{n}");
        let mut last_note: Option<String> = None;
        let mut posted: u64 = 0;
        let refs = mr.obj("diff_refs");
        if !spec.comments.is_empty()
            && !refs.is_some_and(|r| r.str("head_sha").is_some() && r.str("base_sha").is_some())
        {
            return Err(gitlab_error(
                ErrorCode::PreconditionFailed,
                Message::new(
                    "hosting.gitlab.noDiffRefs",
                    "The merge request has no diff yet.",
                ),
            )
            .with_detail("reason", "noDiff"));
        }
        for c in &spec.comments {
            let mut body = c.body.clone();
            if let Some(suggestion) = &c.suggestion {
                let f = fence(suggestion);
                body = format!("{body}\n\n{f}suggestion:-0+0\n{suggestion}\n{f}");
            }
            let field = |k: &str| {
                refs.and_then(|r| r.get(k))
                    .filter(|v| !v.is_null())
                    .cloned()
            };
            let mut position = Map::new();
            position.insert("position_type".into(), "text".into());
            if let Some(v) = field("base_sha") {
                position.insert("base_sha".into(), v);
            }
            if let Some(v) = field("start_sha").or_else(|| field("base_sha")) {
                position.insert("start_sha".into(), v);
            }
            if let Some(v) = field("head_sha") {
                position.insert("head_sha".into(), v);
            }
            position.insert("old_path".into(), c.path.clone().into());
            position.insert("new_path".into(), c.path.clone().into());
            let line_key = if c.side == HostedDiffSide::Left {
                "old_line"
            } else {
                "new_line"
            };
            position.insert(line_key.into(), c.line.into());
            let mut payload = Map::new();
            payload.insert("body".into(), body.into());
            payload.insert("position".into(), position.into());
            let r = self
                .client
                .call(
                    &ApiRequest::new(HttpMethod::Post, format!("{base}/discussions"))
                        .body(payload.into()),
                    scope,
                )
                .await
                .map_err(|e| e.with_detail("postedComments", posted))?;
            posted += 1;
            last_note = note_id(r.json()).or(last_note);
        }
        if !text.is_empty() {
            let mut payload = Map::new();
            payload.insert("body".into(), spec.body.clone().into());
            let r = self
                .client
                .call(
                    &ApiRequest::new(HttpMethod::Post, format!("{base}/notes"))
                        .body(payload.into()),
                    scope,
                )
                .await
                .map_err(|e| e.with_detail("postedComments", posted))?;
            last_note = note_id(r.json()).or(last_note);
        }
        if spec.event == HostedReviewEvent::Approve {
            self.client
                .call(
                    &ApiRequest::new(HttpMethod::Post, format!("{base}/approve"))
                        .body(Value::Object(Map::new())),
                    scope,
                )
                .await
                .map_err(|e| {
                    e.with_detail("postedComments", posted)
                        .with_detail("postedSummary", !text.is_empty())
                })?;
        }
        let review_url = web_url.map(|url| match &last_note {
            Some(note) => format!("{url}#note_{note}"),
            None => url,
        });
        Ok(HostedReview {
            id: last_note.unwrap_or_else(|| format!("approve:{n}")),
            state: spec.event,
            web_url: review_url,
        })
    }

    async fn diff_in(
        &self,
        repo: &HostedRepoId,
        number: u64,
        scope: &CallOptions,
    ) -> Result<String> {
        let p = project_path(repo)?;
        let n = positive(number, NumberKind::MergeRequest)?;
        let base = format!("{p}/merge_requests/{n}");
        match self
            .client
            .call(&ApiRequest::get(format!("{base}/raw_diffs")).text(), scope)
            .await
        {
            Ok(raw) => return Ok(raw.text),
            Err(e) if e.code() != ErrorCode::NotFound => return Err(e),
            Err(_) => {}
        }
        // Older GitLab has no raw_diffs (or the merge request is unknown): /changes tells
        // which.
        let changes = self
            .client
            .call(&ApiRequest::get(format!("{base}/changes")), scope)
            .await?;
        let Some(list) = changes.json().get("changes").and_then(Value::as_array) else {
            return Err(bad_payload("Unexpected GitLab changes: no list."));
        };
        mapped("changes", || {
            list.iter()
                .map(render_change)
                .collect::<std::result::Result<String, _>>()
        })
    }

    // -----------------------------------------------------------------------------------------
    // Issues
    // -----------------------------------------------------------------------------------------

    async fn issue_list_in(
        &self,
        repo: &HostedRepoId,
        query: &HostedIssueQuery,
        scope: &CallOptions,
    ) -> Result<HostedPage<HostedIssue>> {
        let p = project_path(repo)?;
        let pp = page_params(&query.page)?;
        let labels = if query.labels.is_empty() {
            None
        } else {
            Some(comma_labels(&query.labels)?)
        };
        let state = match query.state.unwrap_or(HostedIssueStateFilter::Open) {
            HostedIssueStateFilter::Open => "opened",
            HostedIssueStateFilter::Closed => "closed",
            HostedIssueStateFilter::All => "all",
        };
        let mut q = pp.query();
        q.extend([
            ("state", some(state)),
            ("order_by", some("updated_at")),
            ("sort", some("desc")),
            ("assignee_username", query.assignee.clone()),
            ("author_username", query.author.clone()),
            ("labels", labels),
            ("search", query.search.clone()),
        ]);
        let r = self
            .client
            .call(&ApiRequest::get(format!("{p}/issues")).query(q), scope)
            .await?;
        let items = map_list(r.json(), "issues", map_issue)?;
        Ok(page_of(items, &r))
    }

    async fn issue_get_in(
        &self,
        repo: &HostedRepoId,
        number: u64,
        scope: &CallOptions,
    ) -> Result<HostedIssue> {
        let p = project_path(repo)?;
        let n = positive(number, NumberKind::Issue)?;
        let r = self
            .client
            .call(&ApiRequest::get(format!("{p}/issues/{n}")), scope)
            .await?;
        mapped("issue", || map_issue(r.json()))
    }

    async fn issue_create_in(
        &self,
        repo: &HostedRepoId,
        spec: &HostedIssueSpec,
        scope: &CallOptions,
    ) -> Result<HostedIssue> {
        let p = project_path(repo)?;
        if is_blank(&spec.title) {
            return Err(invalid(
                "hosting.gitlab.badTitle",
                "The issue title must not be empty.",
            ));
        }
        let labels = comma_labels(&spec.labels)?;
        let ids = self.user_ids(&spec.assignees, scope).await?;
        let mut body = Map::new();
        body.insert("title".into(), spec.title.clone().into());
        body.insert("description".into(), spec.body.clone().into());
        if !spec.labels.is_empty() {
            body.insert("labels".into(), labels.into());
        }
        if !ids.is_empty() {
            body.insert("assignee_ids".into(), ids.into());
        }
        let r = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Post, format!("{p}/issues")).body(body.into()),
                scope,
            )
            .await?;
        mapped("issue", || map_issue(r.json()))
    }

    async fn issue_update_in(
        &self,
        repo: &HostedRepoId,
        number: u64,
        patch: &HostedIssuePatch,
        scope: &CallOptions,
    ) -> Result<HostedIssue> {
        let p = project_path(repo)?;
        let n = positive(number, NumberKind::Issue)?;
        let mut body = Map::new();
        if let Some(title) = &patch.title {
            if is_blank(title) {
                return Err(invalid(
                    "hosting.gitlab.badTitle",
                    "The issue title must not be empty.",
                ));
            }
            body.insert("title".into(), title.clone().into());
        }
        if let Some(text) = &patch.body {
            body.insert("description".into(), text.clone().into());
        }
        if let Some(state) = patch.state {
            let event = match state {
                HostedIssueState::Closed => "close",
                HostedIssueState::Open => "reopen",
            };
            body.insert("state_event".into(), event.into());
        }
        if let Some(labels) = &patch.labels {
            body.insert("labels".into(), comma_labels(labels)?.into());
        }
        if let Some(assignees) = &patch.assignees {
            body.insert(
                "assignee_ids".into(),
                self.user_ids(assignees, scope).await?.into(),
            );
        }
        let r = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Put, format!("{p}/issues/{n}")).body(body.into()),
                scope,
            )
            .await?;
        mapped("issue", || map_issue(r.json()))
    }

    // -----------------------------------------------------------------------------------------
    // CI, templates, SSH keys
    // -----------------------------------------------------------------------------------------

    async fn ci_status_in(
        &self,
        repo: &HostedRepoId,
        reference: &str,
        scope: &CallOptions,
    ) -> Result<HostedCiStatus> {
        let p = project_path(repo)?;
        if is_blank(reference) {
            return Err(invalid(
                "hosting.gitlab.badRef",
                "The ref must not be empty.",
            ));
        }
        let commit = self
            .client
            .call(
                &ApiRequest::get(format!(
                    "{p}/repository/commits/{}",
                    encode_uri_component(reference)
                )),
                scope,
            )
            .await?;
        let sha = commit
            .json()
            .str("id")
            .map(str::to_owned)
            .ok_or_else(|| bad_payload("Unexpected GitLab commit."))?;
        let mut statuses: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_STATUS_PAGES {
            let pp = page_params(&HostedPageQuery {
                cursor: cursor.clone(),
                per_page: Some(100),
            })?;
            let r = self
                .client
                .call(
                    &ApiRequest::get(format!(
                        "{p}/repository/commits/{}/statuses",
                        encode_uri_component(&sha)
                    ))
                    .query(pp.query()),
                    scope,
                )
                .await?;
            if let Some(list) = r.json().as_array() {
                statuses.extend(list.iter().cloned());
            }
            cursor = next_cursor(&r.headers);
            if cursor.is_none() {
                break;
            }
        }
        let pipelines = self
            .client
            .call(
                &ApiRequest::get(format!("{p}/pipelines")).query(vec![
                    ("sha", some(&sha)),
                    ("per_page", some(1)),
                    ("order_by", some("id")),
                    ("sort", some("desc")),
                ]),
                scope,
            )
            .await;
        let pipelines = match pipelines {
            Ok(r) => Some(r),
            Err(e) if matches!(e.code(), ErrorCode::NotFound | ErrorCode::AuthFailed) => None,
            Err(e) => return Err(e),
        };
        let pipeline = pipelines.as_ref().and_then(|r| {
            r.json()
                .as_array()
                .and_then(|list| list.first())
                .and_then(Value::as_object)
        });
        mapped("commit status", || map_ci_status(&sha, &statuses, pipeline))
    }

    async fn templates_in(
        &self,
        repo: &HostedRepoId,
        scope: &CallOptions,
    ) -> Result<Vec<HostedPrTemplate>> {
        let p = project_path(repo)?;
        let list = self
            .client
            .call(
                &ApiRequest::get(format!("{p}/templates/merge_requests"))
                    .query(vec![("per_page", some(100))]),
                scope,
            )
            .await?;
        let keys: Vec<String> = list
            .json()
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|t| t.str("key"))
            .filter(|k| !k.is_empty())
            .take(MAX_TEMPLATES)
            .map(str::to_owned)
            .collect();
        let mut out = Vec::new();
        for key in keys {
            let r = match self
                .client
                .call(
                    &ApiRequest::get(format!(
                        "{p}/templates/merge_requests/{}",
                        encode_uri_component(&key)
                    )),
                    scope,
                )
                .await
            {
                Ok(r) => r,
                Err(e) if e.code() == ErrorCode::NotFound => continue,
                Err(e) => return Err(e),
            };
            out.push(mapped("template", || map_template(&key, r.json()))?);
        }
        Ok(out)
    }

    async fn upload_ssh_key_in(
        &self,
        title: &str,
        public_key: &str,
        scope: &CallOptions,
    ) -> Result<HostedSshKey> {
        let t = title.trim_matches(is_js_whitespace);
        if t.is_empty() || utf16_len(t) > 255 || has_control(t) {
            return Err(invalid(
                "hosting.gitlab.badTitle",
                "The key title must be 1 to 255 printable characters.",
            ));
        }
        let key = public_key.trim_matches(is_js_whitespace);
        if !is_ssh_public_key(key) {
            return Err(invalid(
                "hosting.gitlab.badKey",
                "The public key must be a single OpenSSH line (type base64 [comment]).",
            ));
        }
        let mut body = Map::new();
        body.insert("title".into(), t.into());
        body.insert("key".into(), key.into());
        let r = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Post, "user/keys").body(body.into()),
                scope,
            )
            .await?;
        mapped("ssh key", || {
            let o = r.json();
            let id = match o.get("id") {
                Some(Value::Number(n)) => js_number_text(n),
                Some(Value::String(text)) => text.clone(),
                _ => return Err(PayloadError("no key id".to_owned())),
            };
            Ok(HostedSshKey {
                id,
                title: o.str("title").unwrap_or(t).to_owned(),
            })
        })
    }
}

fn norm_host(host: &str) -> String {
    let lower = host.to_lowercase();
    match lower.strip_suffix(":443") {
        Some(stripped) => stripped.to_owned(),
        None => lower,
    }
}

impl HostingProviderPort for GitlabProvider {
    fn id(&self) -> &str {
        GITLAB_ID
    }

    fn matches(&self, host: &str) -> bool {
        norm_host(host) == norm_host(&self.host)
    }

    fn current_user<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.current_user_in(&scope).await
        }))
    }

    fn repos<'a>(
        &'a self,
        query: &'a HostedRepoQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.repos_in(query, &scope).await
        }))
    }

    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.client.run(
            opts,
            move |scope| async move { self.repo_in(id, &scope).await },
        ))
    }

    fn forks(&self) -> &dyn HostingForks {
        self
    }

    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.create_repo_in(spec, &scope).await
        }))
    }

    fn pull_requests(&self) -> &dyn HostingPullRequests {
        self
    }

    fn issues(&self) -> &dyn HostingIssues {
        self
    }

    fn ci_status<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        reference: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedCiStatus>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.ci_status_in(repo, reference, &scope).await
        }))
    }

    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.templates_in(repo, &scope).await
        }))
    }

    fn upload_ssh_key<'a>(
        &'a self,
        title: &'a str,
        public_key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.upload_ssh_key_in(title, public_key, &scope).await
        }))
    }
}

impl HostingForks for GitlabProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        page: &'a HostedPageQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.forks_list_in(repo, page, &scope).await
        }))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.forks_create_in(repo, spec, &scope).await
        }))
    }
}

impl HostingPullRequests for GitlabProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedPrQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.pr_list_in(repo, query, &scope).await
        }))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.pr_get_in(repo, number, &scope).await
        }))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.pr_create_in(repo, spec, &scope).await
        }))
    }

    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.merge_in(repo, number, spec, &scope).await
        }))
    }

    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.review_in(repo, number, spec, &scope).await
        }))
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.diff_in(repo, number, &scope).await
        }))
    }
}

impl HostingIssues for GitlabProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedIssueQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.issue_list_in(repo, query, &scope).await
        }))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.issue_get_in(repo, number, &scope).await
        }))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedIssueSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.issue_create_in(repo, spec, &scope).await
        }))
    }

    fn update<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        patch: &'a HostedIssuePatch,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.client.run(opts, move |scope| async move {
            self.issue_update_in(repo, number, patch, &scope).await
        }))
    }
}
