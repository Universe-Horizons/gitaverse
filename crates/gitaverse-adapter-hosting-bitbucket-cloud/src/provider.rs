//! The Bitbucket Cloud 2.0 implementation of `HostingProviderPort` (TS `provider.ts`).

use std::collections::BTreeSet;
use std::future::Future;
use std::time::Duration;

use gitaverse_hosting_common::js::{decode_utf8, encode_uri_component, utf16_prefix};
use gitaverse_hosting_common::json::{JsonExt, JsonObject, parse_json};
use gitaverse_hosting_common::web::search_params;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result, TimerSource,
};
use gitaverse_ports::{
    HostedAffiliation, HostedCiStatus, HostedDiffSide, HostedForkSpec, HostedIssue,
    HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedIssueState, HostedIssueStateFilter,
    HostedMergeMethod, HostedMergeResult, HostedMergeSpec, HostedPage, HostedPageQuery,
    HostedPrQuery, HostedPrSpec, HostedPrState, HostedPrStateFilter, HostedPrTemplate,
    HostedPullRequest, HostedRepo, HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReview,
    HostedReviewEvent, HostedReviewSpec, HostedSshKey, HostedUser, HostingForks, HostingIssues,
    HostingProviderPort, HostingPullRequests, HttpMethod, ProviderContext,
};
use serde_json::{Value, json};

use crate::api::{ApiRequest, BitbucketApi, DEFAULT_API_BASE, MAX_DIFF_BYTES};
use crate::errors::error_from_response;
use crate::json::{MAX_SAFE_INTEGER, number_text};
use crate::mappers::{map_ci_status, map_issue, map_pull_request, map_repo, map_user};
use crate::syntax::{
    fail, is_account_id, is_full_sha, is_sha_like, is_ssh_public_key, is_uuid_ref, js_trim, quote,
    segment, sha_matches, slug_of,
};

/// The factory id of this provider.
pub const PROVIDER_ID: &str = "bitbucketCloud";
/// Hosts served without configuration.
pub const DEFAULT_HOSTS: [&str; 2] = ["bitbucket.org", "www.bitbucket.org"];

const DEFAULT_PER_PAGE: u32 = 30;
const MAX_PER_PAGE: u32 = 100;
const MAX_INTERNAL_PAGES: usize = 10;
const MERGE_POLL: Duration = Duration::from_secs(1);
const MERGE_POLL_MAX: u32 = 60;
/// Deadline of the clean-up requests of a failed review (TS `{ timeoutMs: 10_000 }`).
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(10);

const OPEN_ISSUE_STATES: [&str; 3] = ["new", "open", "on hold"];
const CLOSED_ISSUE_STATES: [&str; 5] = ["resolved", "duplicate", "invalid", "wontfix", "closed"];

fn per_page(page: &HostedPageQuery) -> u32 {
    page.per_page
        .map_or(DEFAULT_PER_PAGE, |n| n.clamp(1, MAX_PER_PAGE))
}

fn unsupported(key: &'static str, fallback: &'static str, feature: &str) -> AppError {
    fail(
        ErrorCode::Unsupported,
        key,
        fallback,
        &[("feature", feature.into())],
    )
}

fn no_labels() -> AppError {
    unsupported(
        "hosting.bitbucketCloud.noLabels",
        "Bitbucket Cloud has no labels.",
        "labels",
    )
}

fn no_pr_labels() -> AppError {
    unsupported(
        "hosting.bitbucketCloud.noLabels",
        "Bitbucket Cloud pull requests have no labels.",
        "labels",
    )
}

fn no_assignees() -> AppError {
    unsupported(
        "hosting.bitbucketCloud.noAssignees",
        "Bitbucket Cloud pull requests have no assignees.",
        "assignees",
    )
}

fn empty_title() -> AppError {
    fail(
        ErrorCode::InvalidArgument,
        "hosting.bitbucketCloud.emptyTitle",
        "The title is empty.",
        &[],
    )
}

fn bad_name() -> AppError {
    fail(
        ErrorCode::InvalidArgument,
        "hosting.bitbucketCloud.badName",
        "The repository name is empty.",
        &[],
    )
}

/// `error` with `extra` details added to a copy of `from`'s details (TS
/// `{ ...from.details, ...extra }`).
fn with_details_of(mut error: AppError, from: &AppError) -> AppError {
    let details = from.details();
    if let Some(path) = details.path() {
        error = error.with_path(path);
    }
    for (key, value) in details.extra() {
        error = error.with_detail(key.clone(), value.clone());
    }
    error
}

/// A Bitbucket Cloud connection (TS `BitbucketCloudProvider`).
pub struct BitbucketCloudProvider {
    host: String,
    hosts: BTreeSet<String>,
    api: BitbucketApi,
}

impl std::fmt::Debug for BitbucketCloudProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BitbucketCloudProvider")
            .field("host", &self.host)
            .field("api", &self.api.root())
            .finish_non_exhaustive()
    }
}

impl BitbucketCloudProvider {
    /// A connection for `ctx` (`ctx.base_url` overrides the API root).
    pub fn new(ctx: &ProviderContext) -> Self {
        let api = BitbucketApi::new(ctx, ctx.base_url.as_deref().unwrap_or(DEFAULT_API_BASE));
        let mut hosts: BTreeSet<String> = DEFAULT_HOSTS.iter().map(|h| (*h).to_owned()).collect();
        hosts.insert(ctx.host.to_lowercase());
        Self {
            host: ctx.host.clone(),
            hosts,
            api,
        }
    }

    // -----------------------------------------------------------------------------------------
    // helpers
    // -----------------------------------------------------------------------------------------

    /// Runs one public operation under the caller's token and, when `o.timeout` is set, one
    /// deadline spanning every request, retry wait and merge poll of the operation (`Timeout`
    /// once it elapses). The timeout is still passed on, so each HTTP request is bounded too.
    async fn bounded<T, F, Fut>(&self, o: &CallOptions, run: F) -> Result<T>
    where
        F: FnOnce(CallOptions) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let Some(timeout) = o.timeout else {
            return run(o.clone()).await;
        };
        let timers: &dyn TimerSource = self.api.clock();
        let deadline = CancellationToken::with_timeout(timers, timeout);
        let linked = CancellationToken::linked(&[&o.cancel, deadline.token()]);
        let inner = CallOptions {
            cancel: linked.token().clone(),
            ..o.clone()
        };
        let result = run(inner).await;
        match result {
            Err(e) if e.code() == ErrorCode::Cancelled && deadline.token().is_cancelled() => {
                Err(deadline.token().reason().unwrap_or(e))
            }
            other => other,
        }
    }

    fn repo_path(&self, id: &HostedRepoId) -> Result<String> {
        if !self.matches_host(&id.host) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "hosting.bitbucketCloud.foreignHost",
                "The repository is not on Bitbucket Cloud.",
                &[("host", id.host.as_str().into())],
            ));
        }
        let ws = segment(&id.owner, "workspace")?;
        let slug = segment(&id.name, "repository")?;
        Ok(format!("/repositories/{ws}/{slug}"))
    }

    fn matches_host(&self, host: &str) -> bool {
        self.hosts.contains(&host.to_lowercase())
    }

    fn check_number(n: u64) -> Result<u64> {
        if n > 0 && n <= MAX_SAFE_INTEGER {
            Ok(n)
        } else {
            Err(fail(
                ErrorCode::InvalidArgument,
                "hosting.bitbucketCloud.badNumber",
                "The number {n} is not valid.",
                &[("n", n.to_string().into())],
            ))
        }
    }

    async fn object(&self, url: &str, o: &CallOptions) -> Result<JsonObject> {
        match self.api.json(&ApiRequest::get(url), o).await? {
            Value::Object(map) => Ok(map),
            _ => Err(BitbucketApi::parse_error(
                HttpMethod::Get,
                url,
                Some("a non-object response"),
            )),
        }
    }

    async fn write(
        &self,
        method: HttpMethod,
        url: &str,
        body: Option<&Value>,
        o: &CallOptions,
    ) -> Result<JsonObject> {
        Ok(match self.api.send(method, url, body, o).await? {
            Some(Value::Object(map)) => map,
            _ => JsonObject::new(),
        })
    }

    async fn list<T>(
        &self,
        path: &str,
        mut query: Vec<(&str, String)>,
        page: &HostedPageQuery,
        map: impl Fn(&JsonObject) -> Option<T>,
        o: &CallOptions,
    ) -> Result<HostedPage<T>> {
        let url = if let Some(cursor) = &page.cursor {
            if !self.api.is_api_url(cursor) {
                return Err(fail(
                    ErrorCode::InvalidArgument,
                    "hosting.bitbucketCloud.badCursor",
                    "The page cursor is not valid.",
                    &[],
                ));
            }
            cursor.clone()
        } else {
            query.push(("pagelen", per_page(page).to_string()));
            self.api.url(path, &query)
        };
        let res = self.object(&url, o).await?;
        let items = res.objects("values").into_iter().filter_map(map).collect();
        let next = res.str("next");
        if let Some(next) = next
            && !self.api.is_api_url(next)
        {
            return Err(BitbucketApi::parse_error(
                HttpMethod::Get,
                &url,
                Some("a foreign pagination link"),
            ));
        }
        Ok(HostedPage {
            items,
            next_cursor: next.map(str::to_owned),
        })
    }

    async fn all_pages(&self, url: String, o: &CallOptions) -> Result<Vec<JsonObject>> {
        let mut out = Vec::new();
        let mut next = Some(url);
        for _ in 0..MAX_INTERNAL_PAGES {
            let Some(url) = next.take() else {
                break;
            };
            let page = self.object(&url, o).await?;
            out.extend(page.objects("values").into_iter().cloned());
            next = page
                .str("next")
                .filter(|link| self.api.is_api_url(link))
                .map(str::to_owned);
        }
        Ok(out)
    }

    fn repo_record(&self, url: &str, o: &JsonObject) -> Result<HostedRepo> {
        map_repo(&self.host, o).ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Get, url, None))
    }

    /// The reference Bitbucket wants for a user named by login, uuid or account id. `memo` holds
    /// the workspace member list across the logins of one operation, so it is fetched at most
    /// once. A nickname match wins; a display name is used only when exactly one member carries
    /// it.
    async fn user_ref(
        &self,
        workspace: &str,
        login: &str,
        memo: &mut Option<Vec<JsonObject>>,
        o: &CallOptions,
    ) -> Result<Value> {
        if is_uuid_ref(login) {
            return Ok(json!({ "uuid": login }));
        }
        if is_account_id(login) {
            return Ok(json!({ "account_id": login }));
        }
        let ws = segment(workspace, "workspace")?;
        if memo.is_none() {
            let url = self.api.url(
                &format!("/workspaces/{ws}/members"),
                &[("pagelen", MAX_PER_PAGE.to_string())],
            );
            *memo = Some(self.all_pages(url, o).await?);
        }
        let members: &[JsonObject] = memo.as_deref().unwrap_or_default();
        let wanted = login.to_lowercase();
        let users: Vec<Option<&JsonObject>> = members.iter().map(|m| m.obj("user")).collect();
        let by_nick = users.iter().flatten().find(|u| {
            u.str("nickname")
                .is_some_and(|n| n.to_lowercase() == wanted)
        });
        let by_name: Vec<&&JsonObject> = users
            .iter()
            .flatten()
            .filter(|u| {
                u.str("display_name")
                    .is_some_and(|n| n.to_lowercase() == wanted)
            })
            .collect();
        let user = by_nick.or(if by_name.len() == 1 {
            by_name.first().copied()
        } else {
            None
        });
        if let Some(account) = user.and_then(|u| u.str("account_id")) {
            return Ok(json!({ "account_id": account }));
        }
        if let Some(uuid) = user.and_then(|u| u.str("uuid")) {
            return Ok(json!({ "uuid": uuid }));
        }
        Err(fail(
            ErrorCode::InvalidArgument,
            "hosting.bitbucketCloud.unknownUser",
            "No member \"{login}\" in workspace {workspace}.",
            &[
                ("login", utf16_prefix(login, 80).into()),
                ("workspace", workspace.into()),
            ],
        ))
    }

    /// The signed-in user's personal workspace slug (`username`; it can differ from the
    /// nickname).
    async fn personal_workspace(&self, o: &CallOptions) -> Result<String> {
        let url = self.api.url("/user", &[]);
        let me = self.object(&url, o).await?;
        match me.str("username").filter(|u| !u.is_empty()) {
            Some(username) => Ok(username.to_owned()),
            None => map_user(Some(&me))
                .map(|u| u.login)
                .ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Get, &url, None)),
        }
    }

    // -----------------------------------------------------------------------------------------
    // users and repositories
    // -----------------------------------------------------------------------------------------

    async fn current_user_impl(&self, o: &CallOptions) -> Result<HostedUser> {
        if self.api.token(o).await?.is_none() {
            return Err(AppError::new(
                ErrorCode::AuthFailed,
                Message::new(
                    "hosting.bitbucketCloud.anonymous",
                    "No credentials: sign in to Bitbucket Cloud first.",
                ),
            ));
        }
        let url = self.api.url("/user", &[]);
        let res = self.object(&url, o).await?;
        map_user(Some(&res)).ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Get, &url, None))
    }

    async fn repos_impl(
        &self,
        query: &HostedRepoQuery,
        o: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let path = match &query.owner {
            Some(owner) => format!("/repositories/{}", segment(owner, "workspace")?),
            None => "/repositories".to_owned(),
        };
        let role = if query.affiliation == Some(HostedAffiliation::Mine) {
            "owner"
        } else {
            "member"
        };
        let mut params = vec![("role", role.to_owned())];
        if let Some(search) = query.search.as_deref().filter(|s| !s.is_empty()) {
            params.push(("q", format!("name ~ {}", quote(search))));
        }
        params.push(("sort", "-updated_on".to_owned()));
        self.list(&path, params, &query.page, |x| map_repo(&self.host, x), o)
            .await
    }

    async fn repo_impl(&self, id: &HostedRepoId, o: &CallOptions) -> Result<HostedRepo> {
        let path = self.repo_path(id)?;
        let url = self.api.url(&path, &[]);
        let res = self.object(&url, o).await?;
        self.repo_record(&url, &res)
    }

    async fn forks_list_impl(
        &self,
        repo: &HostedRepoId,
        page: &HostedPageQuery,
        o: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let path = self.repo_path(repo)?;
        self.list(
            &format!("{path}/forks"),
            Vec::new(),
            page,
            |x| map_repo(&self.host, x),
            o,
        )
        .await
    }

    async fn forks_create_impl(
        &self,
        repo: &HostedRepoId,
        spec: &HostedForkSpec,
        o: &CallOptions,
    ) -> Result<HostedRepo> {
        let path = self.repo_path(repo)?;
        let mut body = serde_json::Map::new();
        if let Some(name) = &spec.name {
            if slug_of(name).is_empty() {
                return Err(bad_name());
            }
            body.insert("name".to_owned(), json!(name));
        }
        if let Some(owner) = &spec.owner {
            segment(owner, "workspace")?;
            body.insert("workspace".to_owned(), json!({ "slug": owner }));
        }
        let url = self.api.url(&format!("{path}/forks"), &[]);
        let created = self
            .write(HttpMethod::Post, &url, Some(&Value::Object(body)), o)
            .await?;
        self.repo_record(&url, &created)
    }

    async fn create_repo_impl(&self, spec: &HostedRepoSpec, o: &CallOptions) -> Result<HostedRepo> {
        let slug = slug_of(&spec.name);
        if slug.is_empty() {
            return Err(bad_name());
        }
        let owner = match &spec.owner {
            Some(owner) => owner.clone(),
            None => self.personal_workspace(o).await?,
        };
        let path = self.repo_path(&HostedRepoId {
            host: self.host.clone(),
            owner,
            name: slug,
        })?;
        let url = self.api.url(&path, &[]);
        let name = js_trim(&spec.name);
        let body = json!({
            "scm": "git",
            "name": name,
            "is_private": spec.private,
            "description": spec.description.as_deref().unwrap_or_default(),
        });
        let created = self.write(HttpMethod::Post, &url, Some(&body), o).await?;
        let repo = self.repo_record(&url, &created)?;
        if !spec.initialize {
            return Ok(repo);
        }
        let readme = format!("# {name}\n");
        let form = search_params([
            ("README.md", readme.as_str()),
            ("message", "Initial commit"),
        ]);
        let mut init = ApiRequest::new(HttpMethod::Post, self.api.url(&format!("{path}/src"), &[]));
        init.body = Some(form);
        init.content_type = Some("application/x-www-form-urlencoded");
        if let Err(e) = self.api.ok(&init, o).await {
            // The repository exists; tell the caller so it is not created twice.
            let error = AppError::new(
                e.code(),
                Message::new(
                    "hosting.bitbucketCloud.initFailed",
                    "The repository was created but its initial commit failed.",
                ),
            )
            .retryable(false);
            return Err(with_details_of(error, &e)
                .with_detail("partial", true)
                .with_detail("repoCreated", true)
                .with_detail("webUrl", repo.web_url.as_str())
                .with_cause(&e));
        }
        Ok(repo)
    }

    // -----------------------------------------------------------------------------------------
    // pull requests
    // -----------------------------------------------------------------------------------------

    async fn prs_list_impl(
        &self,
        repo: &HostedRepoId,
        query: &HostedPrQuery,
        o: &CallOptions,
    ) -> Result<HostedPage<HostedPullRequest>> {
        let path = self.repo_path(repo)?;
        if query.assignee.is_some() {
            return Err(no_assignees());
        }
        let states: &[&str] = match query.state.unwrap_or(HostedPrStateFilter::Open) {
            HostedPrStateFilter::Open => &["OPEN"],
            HostedPrStateFilter::Merged => &["MERGED"],
            HostedPrStateFilter::Closed => &["DECLINED", "SUPERSEDED"],
            HostedPrStateFilter::All => &["OPEN", "MERGED", "DECLINED", "SUPERSEDED"],
        };
        let mut clauses = Vec::new();
        if let Some(author) = &query.author {
            clauses.push(format!("author.nickname = {}", quote(author)));
        }
        if let Some(reviewer) = &query.reviewer {
            clauses.push(format!("reviewers.nickname = {}", quote(reviewer)));
        }
        if let Some(head) = &query.head {
            let branch = head.split_once(':').map_or(head.as_str(), |(_, b)| b);
            clauses.push(format!("source.branch.name = {}", quote(branch)));
        }
        if let Some(base) = &query.base {
            clauses.push(format!("destination.branch.name = {}", quote(base)));
        }
        if let Some(search) = query.search.as_deref().filter(|s| !s.is_empty()) {
            clauses.push(format!("title ~ {}", quote(search)));
        }
        let mut params: Vec<(&str, String)> =
            states.iter().map(|s| ("state", (*s).to_owned())).collect();
        if !clauses.is_empty() {
            params.push(("q", clauses.join(" AND ")));
        }
        params.push(("sort", "-updated_on".to_owned()));
        self.list(
            &format!("{path}/pullrequests"),
            params,
            &query.page,
            |x| map_pull_request(&self.host, x),
            o,
        )
        .await
    }

    async fn prs_get_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        o: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let n = Self::check_number(number)?;
        let path = self.repo_path(repo)?;
        let url = self.api.url(&format!("{path}/pullrequests/{n}"), &[]);
        let res = self.object(&url, o).await?;
        let pr = map_pull_request(&self.host, &res)
            .ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Get, &url, None))?;
        Ok(self.with_full_sha(pr, o).await)
    }

    async fn prs_create_impl(
        &self,
        repo: &HostedRepoId,
        spec: &HostedPrSpec,
        o: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let path = self.repo_path(repo)?;
        if js_trim(&spec.title).is_empty() {
            return Err(empty_title());
        }
        if js_trim(&spec.head.branch).is_empty() || js_trim(&spec.base).is_empty() {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "hosting.bitbucketCloud.emptyBranch",
                "The head and base branches are required.",
                &[],
            ));
        }
        if !spec.labels.is_empty() {
            return Err(no_pr_labels());
        }
        if !spec.assignees.is_empty() {
            return Err(no_assignees());
        }
        let mut reviewers = Vec::new();
        let mut memo = None;
        for login in &spec.reviewers {
            reviewers.push(self.user_ref(&repo.owner, login, &mut memo, o).await?);
        }
        let mut source = json!({ "branch": { "name": spec.head.branch } });
        if let Some(head_repo) = &spec.head.repo {
            self.repo_path(head_repo)?;
            source["repository"] =
                json!({ "full_name": format!("{}/{}", head_repo.owner, head_repo.name) });
        }
        let url = self.api.url(&format!("{path}/pullrequests"), &[]);
        let body = json!({
            "title": spec.title,
            "description": spec.body,
            "draft": spec.draft,
            "source": source,
            "destination": { "branch": { "name": spec.base } },
            "reviewers": reviewers,
        });
        let res = self.write(HttpMethod::Post, &url, Some(&body), o).await?;
        let pr = map_pull_request(&self.host, &res)
            .ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Post, &url, None))?;
        Ok(self.with_full_sha(pr, o).await)
    }

    async fn prs_merge_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedMergeSpec,
        o: &CallOptions,
    ) -> Result<HostedMergeResult> {
        let n = Self::check_number(number)?;
        let path = self.repo_path(repo)?;
        let pr_url = self.api.url(&format!("{path}/pullrequests/{n}"), &[]);
        let current = self.object(&pr_url, o).await?;
        let pr = map_pull_request(&self.host, &current)
            .ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Get, &pr_url, None))?;
        if pr.state != HostedPrState::Open {
            let state = serde_json::to_value(pr.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            return Err(fail(
                ErrorCode::PreconditionFailed,
                "hosting.bitbucketCloud.notOpen",
                "The pull request is not open.",
                &[("reason", "notMergeable".into()), ("state", state.into())],
            ));
        }
        if pr.draft {
            return Err(fail(
                ErrorCode::PreconditionFailed,
                "hosting.bitbucketCloud.draft",
                "The pull request is a draft.",
                &[("reason", "draft".into())],
            ));
        }
        if let Some(expected) = &spec.expected_head_sha
            && !sha_matches(&pr.head.sha, expected)
        {
            return Err(fail(
                ErrorCode::PreconditionFailed,
                "hosting.bitbucketCloud.headChanged",
                "The pull request head moved.",
                &[("reason", "headChanged".into())],
            ));
        }
        let strategy = match spec.method {
            HostedMergeMethod::Squash => "squash",
            HostedMergeMethod::Rebase => "rebase_merge",
            HostedMergeMethod::Merge => "merge_commit",
        };
        let mut body = json!({
            "type": "pullrequest",
            "merge_strategy": strategy,
            "close_source_branch": spec.delete_branch == Some(true),
        });
        let message = [spec.title.as_deref(), spec.message.as_deref()]
            .into_iter()
            .flatten()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if !message.is_empty() {
            body["message"] = json!(message);
        }
        let url = format!("{pr_url}/merge");
        let mut req = ApiRequest::new(HttpMethod::Post, url.as_str());
        req.body = Some(body.to_string());
        req.content_type = Some("application/json");
        let res = self.api.raw(&req, o).await?;
        if res.status == 202 {
            return self
                .await_merge(res.headers.get("location").map(String::as_str), &url, o)
                .await;
        }
        if (200..300).contains(&res.status) {
            return Ok(merge_result(parse_json(&res.body).as_ref()));
        }
        let what = format!("POST {pr_url}/merge");
        let mapped = error_from_response(&res, self.api.now_ms(), &what);
        if matches!(res.status, 400 | 409 | 412) {
            let error = AppError::new(ErrorCode::PreconditionFailed, mapped.message().clone());
            return Err(with_details_of(error, &mapped).with_detail("reason", "notMergeable"));
        }
        Err(mapped)
    }

    async fn await_merge(
        &self,
        location: Option<&str>,
        merge_url: &str,
        o: &CallOptions,
    ) -> Result<HostedMergeResult> {
        let Some(location) = location else {
            return Ok(HostedMergeResult {
                merged: false,
                sha: None,
            });
        };
        let Some(status) = url::Url::parse(merge_url)
            .ok()
            .and_then(|base| base.join(location).ok())
            .map(String::from)
        else {
            return Err(BitbucketApi::parse_error(
                HttpMethod::Post,
                merge_url,
                Some("a bad task link"),
            ));
        };
        if !self.api.is_api_url(&status) {
            return Err(BitbucketApi::parse_error(
                HttpMethod::Post,
                merge_url,
                Some("a foreign task link"),
            ));
        }
        for _ in 0..MERGE_POLL_MAX {
            self.api.sleep(MERGE_POLL, o).await?;
            let res = self.object(&status, o).await?;
            match res.str("task_status") {
                Some("SUCCESS") => {
                    let result = res.get("merge_result").filter(|v| v.is_object());
                    return Ok(merge_result(result));
                }
                Some("FAILED" | "ERROR") => {
                    return Err(fail(
                        ErrorCode::PreconditionFailed,
                        "hosting.bitbucketCloud.mergeFailed",
                        "Bitbucket Cloud could not merge the pull request.",
                        &[("reason", "notMergeable".into())],
                    ));
                }
                _ => {}
            }
        }
        Err(AppError::timeout(MERGE_POLL * MERGE_POLL_MAX))
    }

    async fn prs_review_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedReviewSpec,
        o: &CallOptions,
    ) -> Result<HostedReview> {
        let n = Self::check_number(number)?;
        let path = self.repo_path(repo)?;
        if spec.event == HostedReviewEvent::Comment
            && js_trim(&spec.body).is_empty()
            && spec.comments.is_empty()
        {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "hosting.bitbucketCloud.emptyReview",
                "The review has no text and no comments.",
                &[],
            ));
        }
        if spec
            .comments
            .iter()
            .any(|c| c.path.is_empty() || c.line < 1)
        {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "hosting.bitbucketCloud.badComment",
                "A line comment needs a path and a line >= 1.",
                &[],
            ));
        }
        let pr = format!("{path}/pullrequests/{n}");
        let mut posted: Vec<String> = Vec::new();
        let mut first: Option<JsonObject> = None;

        let mut outcome: Result<()> = Ok(());
        for c in &spec.comments {
            let text = match &c.suggestion {
                None => c.body.clone(),
                Some(s) => format!("{}\n\n```suggestion\n{s}\n```", c.body),
            };
            let side = if c.side == HostedDiffSide::Left {
                "from"
            } else {
                "to"
            };
            let mut inline = serde_json::Map::new();
            inline.insert("path".to_owned(), json!(c.path));
            inline.insert(side.to_owned(), json!(c.line));
            outcome = self
                .post_comment(
                    &pr,
                    &text,
                    Some(Value::Object(inline)),
                    &mut posted,
                    &mut first,
                    o,
                )
                .await;
            if outcome.is_err() {
                break;
            }
        }
        if outcome.is_ok() && !js_trim(&spec.body).is_empty() {
            outcome = self
                .post_comment(&pr, &spec.body, None, &mut posted, &mut first, o)
                .await;
        }
        if outcome.is_ok() && spec.event != HostedReviewEvent::Comment {
            let action = if spec.event == HostedReviewEvent::Approve {
                "approve"
            } else {
                "request-changes"
            };
            let url = self.api.url(&format!("{pr}/{action}"), &[]);
            outcome = self.write(HttpMethod::Post, &url, None, o).await.map(drop);
        }
        if let Err(cause) = outcome {
            return Err(self.rollback(&pr, &posted, &cause).await);
        }
        let link = first
            .as_ref()
            .and_then(|f| f.obj("links"))
            .and_then(|l| l.obj("html"))
            .and_then(|h| h.str("href"))
            .map(str::to_owned);
        let id = first
            .as_ref()
            .and_then(|f| number_text(f, "id"))
            .unwrap_or_else(|| review_event_name(spec.event).to_owned());
        Ok(HostedReview {
            id,
            state: spec.event,
            web_url: link,
        })
    }

    async fn post_comment(
        &self,
        pr: &str,
        content: &str,
        inline: Option<Value>,
        posted: &mut Vec<String>,
        first: &mut Option<JsonObject>,
        o: &CallOptions,
    ) -> Result<()> {
        let mut body = json!({ "content": { "raw": content } });
        if let Some(inline) = inline {
            body["inline"] = inline;
        }
        let url = self.api.url(&format!("{pr}/comments"), &[]);
        let res = self.write(HttpMethod::Post, &url, Some(&body), o).await?;
        if let Some(id) = number_text(&res, "id") {
            posted.push(id);
        }
        if first.is_none() {
            *first = Some(res);
        }
        Ok(())
    }

    /// Deletes the comments a failed review posted and reports the failure with
    /// `details.partial`. Deliberately without the caller's token: a cancelled review must
    /// still clean up.
    async fn rollback(&self, pr: &str, posted: &[String], cause: &AppError) -> AppError {
        let mut removed: u64 = 0;
        let cleanup = CallOptions {
            timeout: Some(ROLLBACK_TIMEOUT),
            ..CallOptions::default()
        };
        for id in posted.iter().rev() {
            let mut req = ApiRequest::new(
                HttpMethod::Delete,
                self.api.url(&format!("{pr}/comments/{id}"), &[]),
            );
            req.retry = Some(false);
            if let Ok(res) = self.api.raw(&req, &cleanup).await
                && (200..300).contains(&res.status)
            {
                removed += 1;
            }
        }
        let error =
            AppError::new(cause.code(), cause.message().clone()).retryable(cause.is_retryable());
        with_details_of(error, cause)
            .with_detail("partial", true)
            .with_detail("commentsPosted", posted.len())
            .with_detail("commentsRolledBack", removed)
            .with_cause(cause)
    }

    async fn prs_diff_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        o: &CallOptions,
    ) -> Result<String> {
        let n = Self::check_number(number)?;
        let path = self.repo_path(repo)?;
        let mut req = ApiRequest::get(self.api.url(&format!("{path}/pullrequests/{n}/diff"), &[]));
        req.accept = Some("text/plain, */*");
        req.max_bytes = Some(MAX_DIFF_BYTES);
        let res = self.api.ok(&req, o).await?;
        Ok(decode_utf8(&res.body))
    }

    async fn with_full_sha(&self, pr: HostedPullRequest, o: &CallOptions) -> HostedPullRequest {
        let sha = pr.head.sha.clone();
        if sha.len() >= 40 || sha.is_empty() {
            return pr;
        }
        let Some(head_repo) = &pr.head.repo else {
            return pr;
        };
        let Ok(path) = self.repo_path(head_repo) else {
            return pr;
        };
        let url = self.api.url(
            &format!("{path}/commit/{}", encode_uri_component(&sha)),
            &[],
        );
        let full = self
            .object(&url, o)
            .await
            .ok()
            .and_then(|res| res.str("hash").map(str::to_owned));
        match full {
            Some(full) if is_full_sha(&full) && sha_matches(&full, &sha) => {
                let mut pr = pr;
                pr.head.sha = full;
                pr
            }
            _ => pr,
        }
    }

    // -----------------------------------------------------------------------------------------
    // issues
    // -----------------------------------------------------------------------------------------

    async fn issues_list_impl(
        &self,
        repo: &HostedRepoId,
        query: &HostedIssueQuery,
        o: &CallOptions,
    ) -> Result<HostedPage<HostedIssue>> {
        let path = self.repo_path(repo)?;
        if !query.labels.is_empty() {
            return Err(no_labels());
        }
        let mut clauses = Vec::new();
        let states: Option<&[&str]> = match query.state.unwrap_or(HostedIssueStateFilter::Open) {
            HostedIssueStateFilter::Open => Some(&OPEN_ISSUE_STATES),
            HostedIssueStateFilter::Closed => Some(&CLOSED_ISSUE_STATES),
            HostedIssueStateFilter::All => None,
        };
        if let Some(states) = states {
            let set: Vec<String> = states
                .iter()
                .map(|s| format!("state = {}", quote(s)))
                .collect();
            clauses.push(format!("({})", set.join(" OR ")));
        }
        if let Some(assignee) = &query.assignee {
            clauses.push(format!("assignee.nickname = {}", quote(assignee)));
        }
        if let Some(author) = &query.author {
            clauses.push(format!("reporter.nickname = {}", quote(author)));
        }
        if let Some(search) = query.search.as_deref().filter(|s| !s.is_empty()) {
            clauses.push(format!("title ~ {}", quote(search)));
        }
        let mut params = Vec::new();
        if !clauses.is_empty() {
            params.push(("q", clauses.join(" AND ")));
        }
        params.push(("sort", "-updated_on".to_owned()));
        self.list(
            &format!("{path}/issues"),
            params,
            &query.page,
            |x| map_issue(&self.host, repo, x),
            o,
        )
        .await
    }

    async fn issues_get_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        o: &CallOptions,
    ) -> Result<HostedIssue> {
        let n = Self::check_number(number)?;
        let path = self.repo_path(repo)?;
        let url = self.api.url(&format!("{path}/issues/{n}"), &[]);
        let res = self.object(&url, o).await?;
        self.issue_record(repo, &url, &res)
    }

    async fn issues_create_impl(
        &self,
        repo: &HostedRepoId,
        spec: &HostedIssueSpec,
        o: &CallOptions,
    ) -> Result<HostedIssue> {
        let path = self.repo_path(repo)?;
        if js_trim(&spec.title).is_empty() {
            return Err(empty_title());
        }
        if !spec.labels.is_empty() {
            return Err(no_labels());
        }
        let mut body = json!({ "title": spec.title, "content": { "raw": spec.body } });
        if let Some(assignee) = self.assignee(repo, &spec.assignees, o).await? {
            body["assignee"] = assignee;
        }
        let url = self.api.url(&format!("{path}/issues"), &[]);
        let res = self.write(HttpMethod::Post, &url, Some(&body), o).await?;
        self.issue_record(repo, &url, &res)
    }

    async fn issues_update_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        patch: &HostedIssuePatch,
        o: &CallOptions,
    ) -> Result<HostedIssue> {
        let n = Self::check_number(number)?;
        let path = self.repo_path(repo)?;
        if patch
            .title
            .as_deref()
            .is_some_and(|t| js_trim(t).is_empty())
        {
            return Err(empty_title());
        }
        if patch.labels.as_ref().is_some_and(|l| !l.is_empty()) {
            return Err(no_labels());
        }
        let mut body = serde_json::Map::new();
        if let Some(title) = &patch.title {
            body.insert("title".to_owned(), json!(title));
        }
        if let Some(text) = &patch.body {
            body.insert("content".to_owned(), json!({ "raw": text }));
        }
        if let Some(state) = patch.state {
            let state = if state == HostedIssueState::Closed {
                "resolved"
            } else {
                "open"
            };
            body.insert("state".to_owned(), json!(state));
        }
        if let Some(assignees) = &patch.assignees {
            let assignee = self.assignee(repo, assignees, o).await?;
            body.insert("assignee".to_owned(), assignee.unwrap_or(Value::Null));
        }
        let url = self.api.url(&format!("{path}/issues/{n}"), &[]);
        let res = if body.is_empty() {
            self.object(&url, o).await?
        } else {
            self.write(HttpMethod::Put, &url, Some(&Value::Object(body)), o)
                .await?
        };
        self.issue_record(repo, &url, &res)
    }

    async fn assignee(
        &self,
        repo: &HostedRepoId,
        logins: &[String],
        o: &CallOptions,
    ) -> Result<Option<Value>> {
        match logins {
            [] => Ok(None),
            [login] => {
                let mut memo = None;
                self.user_ref(&repo.owner, login, &mut memo, o)
                    .await
                    .map(Some)
            }
            _ => Err(unsupported(
                "hosting.bitbucketCloud.singleAssignee",
                "Bitbucket Cloud issues have one assignee.",
                "multipleAssignees",
            )),
        }
    }

    fn issue_record(&self, repo: &HostedRepoId, url: &str, o: &JsonObject) -> Result<HostedIssue> {
        map_issue(&self.host, repo, o)
            .ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Get, url, None))
    }

    // -----------------------------------------------------------------------------------------
    // CI, templates, keys
    // -----------------------------------------------------------------------------------------

    async fn ci_status_impl(
        &self,
        repo: &HostedRepoId,
        reference: &str,
        o: &CallOptions,
    ) -> Result<HostedCiStatus> {
        let path = self.repo_path(repo)?;
        let sha = if is_sha_like(reference) {
            reference.to_owned()
        } else {
            let name = reference
                .strip_prefix("refs/heads/")
                .or_else(|| reference.strip_prefix("refs/tags/"))
                .unwrap_or(reference);
            if name.is_empty() || name.split('/').any(|p| matches!(p, "" | "." | "..")) {
                return Err(fail(
                    ErrorCode::InvalidArgument,
                    "hosting.bitbucketCloud.badRef",
                    "The ref \"{ref}\" is not valid.",
                    &[("ref", utf16_prefix(reference, 80).into())],
                ));
            }
            let encoded = name
                .split('/')
                .map(encode_uri_component)
                .collect::<Vec<_>>()
                .join("/");
            let branch_url = self
                .api
                .url(&format!("{path}/refs/branches/{encoded}"), &[]);
            let resolved = match self.object(&branch_url, o).await {
                Err(e) if e.code() == ErrorCode::NotFound => {
                    let tag_url = self.api.url(&format!("{path}/refs/tags/{encoded}"), &[]);
                    self.object(&tag_url, o).await?
                }
                other => other?,
            };
            let Some(hash) = resolved.obj("target").and_then(|t| t.str("hash")) else {
                return Err(BitbucketApi::parse_error(
                    HttpMethod::Get,
                    &self.api.url(&format!("{path}/refs"), &[]),
                    None,
                ));
            };
            hash.to_owned()
        };
        let statuses = self
            .all_pages(
                self.api.url(
                    &format!("{path}/commit/{}/statuses", encode_uri_component(&sha)),
                    &[("pagelen", MAX_PER_PAGE.to_string())],
                ),
                o,
            )
            .await?;
        let refs: Vec<&JsonObject> = statuses.iter().collect();
        let page = format!(
            "https://{}/{}/{}/commits/{sha}",
            self.host, repo.owner, repo.name
        );
        Ok(map_ci_status(&sha, &refs, &page))
    }

    async fn upload_ssh_key_impl(
        &self,
        title: &str,
        public_key: &str,
        o: &CallOptions,
    ) -> Result<HostedSshKey> {
        let label = js_trim(title);
        if label.is_empty() || label.contains(['\r', '\n']) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "hosting.bitbucketCloud.badKeyTitle",
                "The key title must be one non-empty line.",
                &[],
            ));
        }
        let key = js_trim(public_key);
        if !is_ssh_public_key(key) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "hosting.bitbucketCloud.badKey",
                "The text is not a single OpenSSH public key.",
                &[],
            ));
        }
        let me_url = self.api.url("/user", &[]);
        let me = self.object(&me_url, o).await?;
        let Some(account) = me.str("account_id").or_else(|| me.str("uuid")) else {
            return Err(BitbucketApi::parse_error(HttpMethod::Get, &me_url, None));
        };
        let url = self.api.url(
            &format!("/users/{}/ssh-keys", encode_uri_component(account)),
            &[],
        );
        let res = self
            .write(
                HttpMethod::Post,
                &url,
                Some(&json!({ "key": key, "label": label })),
                o,
            )
            .await?;
        let id = res
            .str("uuid")
            .map(str::to_owned)
            .or_else(|| number_text(&res, "id"))
            .ok_or_else(|| BitbucketApi::parse_error(HttpMethod::Post, &url, None))?;
        Ok(HostedSshKey {
            id,
            title: res.str("label").unwrap_or(label).to_owned(),
        })
    }
}

fn review_event_name(event: HostedReviewEvent) -> &'static str {
    match event {
        HostedReviewEvent::Approve => "approve",
        HostedReviewEvent::RequestChanges => "requestChanges",
        HostedReviewEvent::Comment => "comment",
    }
}

/// TS `#mergeResult`: a non-object counts as merged; otherwise `state` decides when present.
fn merge_result(json: Option<&Value>) -> HostedMergeResult {
    let Some(o) = json.and_then(Value::as_object) else {
        return HostedMergeResult {
            merged: true,
            sha: None,
        };
    };
    HostedMergeResult {
        merged: o.str("state").is_none_or(|s| s == "MERGED"),
        sha: o
            .obj("merge_commit")
            .and_then(|m| m.str("hash"))
            .map(str::to_owned),
    }
}

// ---------------------------------------------------------------------------------------------
// Port traits
// ---------------------------------------------------------------------------------------------

impl HostingProviderPort for BitbucketCloudProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn matches(&self, host: &str) -> bool {
        self.matches_host(host)
    }

    fn current_user<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>> {
        Box::pin(self.bounded(
            opts,
            move |o| async move { self.current_user_impl(&o).await },
        ))
    }

    fn repos<'a>(
        &'a self,
        query: &'a HostedRepoQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.bounded(
            opts,
            move |o| async move { self.repos_impl(query, &o).await },
        ))
    }

    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.bounded(opts, move |o| async move { self.repo_impl(id, &o).await }))
    }

    fn forks(&self) -> &dyn HostingForks {
        self
    }

    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.create_repo_impl(spec, &o).await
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
        Box::pin(self.bounded(opts, move |o| async move {
            self.ci_status_impl(repo, reference, &o).await
        }))
    }

    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        // Bitbucket Cloud exposes no pull request template through its API.
        Box::pin(std::future::ready(self.repo_path(repo).map(|_| Vec::new())))
    }

    fn upload_ssh_key<'a>(
        &'a self,
        title: &'a str,
        public_key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.upload_ssh_key_impl(title, public_key, &o).await
        }))
    }
}

impl HostingForks for BitbucketCloudProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        page: &'a HostedPageQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.forks_list_impl(repo, page, &o).await
        }))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.forks_create_impl(repo, spec, &o).await
        }))
    }
}

impl HostingPullRequests for BitbucketCloudProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedPrQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.prs_list_impl(repo, query, &o).await
        }))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.prs_get_impl(repo, number, &o).await
        }))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.prs_create_impl(repo, spec, &o).await
        }))
    }

    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.prs_merge_impl(repo, number, spec, &o).await
        }))
    }

    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.prs_review_impl(repo, number, spec, &o).await
        }))
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.prs_diff_impl(repo, number, &o).await
        }))
    }
}

impl HostingIssues for BitbucketCloudProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedIssueQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.issues_list_impl(repo, query, &o).await
        }))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.issues_get_impl(repo, number, &o).await
        }))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedIssueSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.issues_create_impl(repo, spec, &o).await
        }))
    }

    fn update<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        patch: &'a HostedIssuePatch,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.bounded(opts, move |o| async move {
            self.issues_update_impl(repo, number, patch, &o).await
        }))
    }
}
