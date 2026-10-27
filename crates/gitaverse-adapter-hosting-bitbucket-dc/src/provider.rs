//! The `HostingProviderPort` for Bitbucket Data Center / Server (REST 1.0), port of
//! `provider.ts`.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_lite::future::zip;
use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace, utf16_len};
use gitaverse_hosting_common::json::JsonExt;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result, Secret};
use gitaverse_ports::{
    ClockPort, HostedAffiliation, HostedCiStatus, HostedDiffSide, HostedForkSpec, HostedIssue,
    HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedMergeMethod, HostedMergeResult,
    HostedMergeSpec, HostedPage, HostedPageQuery, HostedPrQuery, HostedPrSpec, HostedPrState,
    HostedPrStateFilter, HostedPrTemplate, HostedPullRequest, HostedRepo, HostedRepoId,
    HostedRepoQuery, HostedRepoSpec, HostedReview, HostedReviewEvent, HostedReviewSpec,
    HostedSshKey, HostedUser, HostingForks, HostingIssues, HostingProviderPort,
    HostingPullRequests, HttpMethod, ProviderContext, TokenSource,
};
use serde_json::{Map, Value, json};

use crate::client::{DcClient, DcRequest, RetryOptions};
use crate::mappers::{
    DcUser, MapContext, build_ci_status, map_ci_check, map_pull_request, map_repo, map_user,
    mergeable_of,
};
use crate::urls::{ApiFamily, repo_path, same_server_host, valid_segment};
use crate::util::{
    MAX_SAFE_INTEGER, Malformed, Mapped, dc_error, guard, has_control_char, invalid,
    js_number_string, js_trim, opt_str, req_arr, req_rec, req_str, truncate, unsupported,
};

/// Provider id of this adapter.
pub const PROVIDER_ID: &str = "bitbucketDc";

const DEFAULT_PER_PAGE: u32 = 25;
const MAX_PER_PAGE: u32 = 100;
const MAX_DIFF_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TEMPLATE_BYTES: u64 = 256 * 1024;
const ME_TTL: Duration = Duration::from_mins(1);
const MAX_CI_PAGES: usize = 5;
/// Deadline of each rollback request (they run without the caller's cancellation).
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(10);

/// `(path, name)` of the pull request templates, in lookup order.
const TEMPLATE_PATHS: [(&str, &str); 4] = [
    ("pull_request_template.md", "default"),
    (
        ".bitbucket/pull_request_template.md",
        ".bitbucket/pull_request_template.md",
    ),
    (
        ".github/pull_request_template.md",
        ".github/pull_request_template.md",
    ),
    (
        "docs/pull_request_template.md",
        "docs/pull_request_template.md",
    ),
];

/// TS `/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i`.
fn is_full_sha(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// TS `sshKeyFormat`:
/// `^(?:ssh-[a-z0-9]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/]+={0,3}(?: [^\r\n]*)?$`.
fn is_ssh_public_key(key: &str) -> bool {
    let Some((kind, rest)) = key.split_once(' ') else {
        return false;
    };
    let lower_alnum = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    let kind_ok = if let Some(t) = kind.strip_prefix("ssh-") {
        lower_alnum(t)
    } else if let Some(t) = kind.strip_prefix("ecdsa-sha2-nistp") {
        !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
    } else if let Some(t) = kind.strip_prefix("sk-") {
        !t.is_empty()
            && t.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'@' | b'.' | b'-')
            })
    } else {
        false
    };
    if !kind_ok {
        return false;
    }
    let (data, comment) = match rest.split_once(' ') {
        Some((d, c)) => (d, Some(c)),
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

fn clamp_per_page(n: Option<u32>) -> u32 {
    n.map_or(DEFAULT_PER_PAGE, |n| n.clamp(1, MAX_PER_PAGE))
}

/// A cursor is the numeric `start` offset the server handed out; anything else is refused.
fn cursor_start(cursor: Option<&str>) -> Result<Option<u32>> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    if !(1..=9).contains(&cursor.len()) || !cursor.bytes().all(|b| b.is_ascii_digit()) {
        return invalid("bitbucketDc.cursor", "The page cursor is not valid.");
    }
    cursor
        .parse()
        .map(Some)
        .or_else(|_| invalid("bitbucketDc.cursor", "The page cursor is not valid."))
}

fn valid_number(n: u64) -> Result<u64> {
    if n > 0 && n <= MAX_SAFE_INTEGER {
        Ok(n)
    } else {
        invalid(
            "bitbucketDc.number",
            "The pull request number must be a positive integer.",
        )
    }
}

fn valid_ref_name(name: &str, what: &str) -> Result<String> {
    let t = js_trim(name);
    if t.is_empty() || utf16_len(t) > 1024 || has_control_char(t) || t.starts_with('-') {
        return invalid(
            "bitbucketDc.ref",
            format!("The {what} is not a valid branch name."),
        );
    }
    Ok(t.to_owned())
}

fn full_ref(branch: &str) -> String {
    if branch.starts_with("refs/") {
        branch.to_owned()
    } else {
        format!("refs/heads/{branch}")
    }
}

fn invalid_owner<T>() -> Result<T> {
    invalid("bitbucketDc.owner", "The project key is not valid.")
}

fn state_name(state: HostedPrState) -> &'static str {
    match state {
        HostedPrState::Open => "open",
        HostedPrState::Closed => "closed",
        HostedPrState::Merged => "merged",
    }
}

fn is_cancel_or_timeout(e: &AppError) -> bool {
    matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// The same error marked partial, with how many comments were posted and rolled back.
fn with_posted(e: &AppError, posted: usize, rolled_back: usize) -> AppError {
    e.clone()
        .with_detail("partial", posted > 0)
        .with_detail("postedComments", posted)
        .with_detail("rolledBackComments", rolled_back)
        .with_cause(e)
}

fn no_issues<T>() -> Result<T> {
    unsupported(
        "issues",
        "Bitbucket Data Center has no issue tracker; link Jira instead.",
    )
}

/// A comment posted during a review: its id and version (needed to delete it again).
struct Posted {
    id: String,
    version: f64,
}

/// The cached account of a token.
struct Me {
    user: DcUser,
    token: Option<Secret>,
    at: Duration,
}

/// A mapper of one listing item.
type ItemMapper<T> = fn(Option<&Value>, &MapContext) -> Mapped<T>;

/// One connection to a Data Center server.
///
/// Deviations from TypeScript are listed in the crate's `PARITY.md`: issues are `Unsupported`
/// (Data Center has no tracker), `create_repo` with `initialize` and `pull_requests().list`
/// with `assignee` are `Unsupported`, and labels and assignees of a new pull request are
/// dropped.
pub struct BitbucketDcProvider {
    host: String,
    client: DcClient,
    token: Arc<dyn TokenSource>,
    clock: Arc<dyn ClockPort>,
    me: Mutex<Option<Me>>,
}

impl std::fmt::Debug for BitbucketDcProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BitbucketDcProvider")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl BitbucketDcProvider {
    /// A connection for `ctx` with the backoff `retry`.
    pub fn new(ctx: ProviderContext, retry: RetryOptions) -> Self {
        let client = DcClient::new(
            Arc::clone(&ctx.http),
            Arc::clone(&ctx.clock),
            Arc::clone(&ctx.token),
            &ctx.host,
            ctx.base_url.as_deref(),
            retry,
        );
        Self {
            host: ctx.host,
            client,
            token: ctx.token,
            clock: ctx.clock,
            me: Mutex::new(None),
        }
    }

    fn map_ctx(&self) -> Result<MapContext> {
        Ok(MapContext {
            host: self.host.clone(),
            root: self.client.root()?,
        })
    }

    fn cached_me(&self, token: Option<&Secret>) -> Option<DcUser> {
        let guard = self.me.lock().unwrap_or_else(PoisonError::into_inner);
        let cached = guard.as_ref()?;
        let fresh = self.clock.monotonic().saturating_sub(cached.at) < ME_TTL;
        (cached.token.as_ref() == token && fresh).then(|| cached.user.clone())
    }

    /// Account of the token via the application-links "whoami" servlet, then its user record.
    async fn whoami(&self, opts: &CallOptions) -> Result<DcUser> {
        opts.cancel.check()?;
        let mc = self.map_ctx()?;
        let token = self.token.token(opts).await?;
        if let Some(user) = self.cached_me(token.as_ref()) {
            return Ok(user);
        }
        if token.is_none() {
            return Err(dc_error(
                ErrorCode::AuthFailed,
                "bitbucketDc.anonymous",
                "Not signed in to Bitbucket (no access token).",
                None,
            ));
        }
        let req = DcRequest::get("/plugins/servlet/applinks/whoami")
            .family(ApiFamily::Root)
            .text(4096);
        let res = self.client.send(&req, opts).await?;
        let raw = res
            .headers
            .get("x-ausername")
            .cloned()
            .unwrap_or_else(|| js_trim(&res.text).to_owned());
        let name = crate::util::decode_uri_component(&raw).unwrap_or(raw);
        if name.is_empty()
            || !valid_segment(&name)
            || name.contains(is_js_whitespace)
            || name.starts_with('<')
        {
            return Err(dc_error(
                ErrorCode::AuthFailed,
                "bitbucketDc.whoami",
                "Bitbucket did not recognise the access token.",
                None,
            ));
        }
        let mut user = DcUser {
            slug: name.to_lowercase(),
            login: name.clone(),
            name: None,
            avatar_url: None,
        };
        let detail = DcRequest::get(format!("/users/{}", encode_uri_component(&name)));
        match self.client.json(&detail, opts).await {
            Ok(v) => {
                if let Ok(mapped) = map_user(Some(&v), &mc, "user") {
                    user = mapped;
                }
            }
            Err(e) if is_cancel_or_timeout(&e) => return Err(e),
            Err(_) => {}
        }
        *self.me.lock().unwrap_or_else(PoisonError::into_inner) = Some(Me {
            user: user.clone(),
            token,
            at: self.clock.monotonic(),
        });
        Ok(user)
    }

    async fn current_user_impl(&self, opts: &CallOptions) -> Result<HostedUser> {
        Ok(self.whoami(opts).await?.to_hosted())
    }

    /// GET of a paginated `values` listing mapped item by item.
    async fn list<T>(
        &self,
        path: String,
        query: Vec<(String, Option<String>)>,
        page: &HostedPageQuery,
        what: &str,
        map: ItemMapper<T>,
        opts: &CallOptions,
    ) -> Result<HostedPage<T>> {
        let mc = self.map_ctx()?;
        let start = cursor_start(page.cursor.as_deref())?;
        let mut req = DcRequest::get(path);
        req.query = query;
        let req = req
            .query("limit", Some(clamp_per_page(page.per_page).to_string()))
            .query("start", start.map(|s| s.to_string()));
        let res = self.client.json(&req, opts).await?;
        guard(
            what,
            (|| {
                let body = req_rec(Some(&res), what)?;
                let values = req_arr(body.get("values"), &format!("{what}.values"))?;
                let next = body.num("nextPageStart");
                let last = body.bool("isLastPage") != Some(false);
                let items = values
                    .iter()
                    .map(|v| map(Some(v), &mc))
                    .collect::<Mapped<Vec<T>>>()?;
                let next_cursor = match next {
                    Some(n) if !last && n >= 0.0 => Some(js_number_string(n.floor())),
                    _ => None,
                };
                Ok(HostedPage { items, next_cursor })
            })(),
        )
    }

    async fn personal_project(&self, opts: &CallOptions) -> Result<String> {
        Ok(format!("~{}", self.whoami(opts).await?.login))
    }

    async fn repos_impl(
        &self,
        query: &HostedRepoQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        opts.cancel.check()?;
        let mut owner = query.owner.clone();
        if owner.is_none() && query.affiliation == Some(HostedAffiliation::Mine) {
            owner = Some(self.personal_project(opts).await?);
        }
        let search = query.search.as_deref().map(js_trim);
        if let Some(owner) = owner {
            if !valid_segment(&owner) {
                return invalid_owner();
            }
            let page = self
                .list(
                    format!("/projects/{}/repos", encode_uri_component(&owner)),
                    Vec::new(),
                    &query.page,
                    "repository list",
                    map_repo,
                    opts,
                )
                .await?;
            let Some(search) = search.filter(|s| !s.is_empty()) else {
                return Ok(page);
            };
            // The project listing has no name filter; narrow the page here.
            let needle = search.to_lowercase();
            return Ok(HostedPage {
                items: page
                    .items
                    .into_iter()
                    .filter(|r| r.id.name.to_lowercase().contains(&needle))
                    .collect(),
                next_cursor: page.next_cursor,
            });
        }
        let name = search.filter(|s| !s.is_empty()).map(str::to_owned);
        self.list(
            "/repos".to_owned(),
            vec![("name".to_owned(), name)],
            &query.page,
            "repository list",
            map_repo,
            opts,
        )
        .await
    }

    async fn default_branch(&self, path: &str, opts: &CallOptions) -> Result<Option<String>> {
        match self
            .client
            .json(&DcRequest::get(format!("{path}/branches/default")), opts)
            .await
        {
            // A repository without commits has no default branch (404); other errors are not
            // fatal here.
            Err(e) if is_cancel_or_timeout(&e) || e.code() == ErrorCode::AuthFailed => Err(e),
            Err(_) => Ok(None),
            Ok(v) => Ok(opt_str(v.as_object(), "displayId").map(str::to_owned)),
        }
    }

    async fn repo_impl(&self, id: &HostedRepoId, opts: &CallOptions) -> Result<HostedRepo> {
        opts.cancel.check()?;
        let path = repo_path(id)?;
        let mc = self.map_ctx()?;
        let res = self
            .client
            .json(&DcRequest::get(path.as_str()), opts)
            .await?;
        let mut repo = guard("repository", map_repo(Some(&res), &mc))?;
        repo.default_branch = self.default_branch(&path, opts).await?;
        Ok(repo)
    }

    async fn fork_list(
        &self,
        repo: &HostedRepoId,
        page: &HostedPageQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        self.list(
            format!("{path}/forks"),
            Vec::new(),
            page,
            "fork list",
            map_repo,
            opts,
        )
        .await
    }

    async fn fork_create(
        &self,
        repo: &HostedRepoId,
        spec: &HostedForkSpec,
        opts: &CallOptions,
    ) -> Result<HostedRepo> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        let mc = self.map_ctx()?;
        let project = match &spec.owner {
            Some(o) => o.clone(),
            None => self.personal_project(opts).await?,
        };
        if !valid_segment(&project) {
            return invalid_owner();
        }
        let name = spec.name.as_deref().map(js_trim);
        if let Some(n) = name
            && (n.is_empty() || has_control_char(n) || utf16_len(n) > 128)
        {
            return invalid("bitbucketDc.name", "The fork name is not valid.");
        }
        let mut body = Map::new();
        if let Some(n) = name {
            body.insert("name".into(), json!(n));
        }
        body.insert("project".into(), json!({ "key": project }));
        let req = DcRequest::new(HttpMethod::Post, path).body(Value::Object(body));
        let res = self.client.json(&req, opts).await?;
        guard("repository", map_repo(Some(&res), &mc))
    }

    async fn create_repo_impl(
        &self,
        spec: &HostedRepoSpec,
        opts: &CallOptions,
    ) -> Result<HostedRepo> {
        opts.cancel.check()?;
        let name = js_trim(&spec.name);
        if name.is_empty() || utf16_len(name) > 128 || has_control_char(name) {
            return invalid("bitbucketDc.name", "The repository name is not valid.");
        }
        if spec.initialize {
            return unsupported(
                "initializeRepository",
                "Bitbucket Data Center cannot create an initial commit through its REST API.",
            );
        }
        let mc = self.map_ctx()?;
        let project = match &spec.owner {
            Some(o) => o.clone(),
            None => self.personal_project(opts).await?,
        };
        if !valid_segment(&project) {
            return invalid_owner();
        }
        let mut body = Map::new();
        body.insert("name".into(), json!(name));
        body.insert("scmId".into(), json!("git"));
        body.insert("forkable".into(), json!(true));
        body.insert("public".into(), json!(!spec.private));
        if let Some(d) = spec.description.as_deref().map(js_trim)
            && !d.is_empty()
        {
            body.insert("description".into(), json!(d));
        }
        let req = DcRequest::new(
            HttpMethod::Post,
            format!("/projects/{}/repos", encode_uri_component(&project)),
        )
        .body(Value::Object(body));
        let res = self.client.json(&req, opts).await?;
        guard("repository", map_repo(Some(&res), &mc))
    }

    async fn get_pr(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<(HostedPullRequest, Value)> {
        let path = repo_path(repo)?;
        let n = valid_number(number)?;
        let mc = self.map_ctx()?;
        let res = self
            .client
            .json(&DcRequest::get(format!("{path}/pull-requests/{n}")), opts)
            .await?;
        let pr = guard("pull request", map_pull_request(Some(&res), &mc))?;
        Ok((pr, res))
    }

    async fn pr_list(
        &self,
        repo: &HostedRepoId,
        query: &HostedPrQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedPullRequest>> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        if query.assignee.is_some() {
            return unsupported(
                "assignee",
                "Bitbucket Data Center pull requests have no assignees.",
            );
        }
        let state = match query.state.unwrap_or(HostedPrStateFilter::Open) {
            HostedPrStateFilter::Open => "OPEN",
            HostedPrStateFilter::Closed => "DECLINED",
            HostedPrStateFilter::Merged => "MERGED",
            HostedPrStateFilter::All => "ALL",
        };
        let mut q: Vec<(String, Option<String>)> = vec![
            ("state".into(), Some(state.into())),
            ("order".into(), Some("NEWEST".into())),
        ];
        if let Some(base) = &query.base {
            let b = valid_ref_name(base, "base branch")?;
            q.push(("at".into(), Some(full_ref(&b))));
        }
        if let Some(search) = query.search.as_deref().map(js_trim)
            && !search.is_empty()
        {
            q.push(("filterText".into(), Some(search.to_owned())));
        }
        let mut index = 1;
        for (role, user) in [("AUTHOR", &query.author), ("REVIEWER", &query.reviewer)] {
            let Some(user) = user else { continue };
            if !valid_segment(user) {
                return invalid("bitbucketDc.user", "The user name is not valid.");
            }
            q.push((format!("role.{index}"), Some(role.into())));
            q.push((format!("username.{index}"), Some(user.clone())));
            index += 1;
        }
        let page = self
            .list(
                format!("{path}/pull-requests"),
                q,
                &query.page,
                "pull request list",
                map_pull_request,
                opts,
            )
            .await?;
        let Some(head) = &query.head else {
            return Ok(page);
        };
        // Data Center cannot filter by source branch: narrow the page (which may then be
        // short).
        let (owner, branch) = match head.split_once(':') {
            Some((o, b)) => (Some(o.to_lowercase()), b),
            None => (None, head.as_str()),
        };
        Ok(HostedPage {
            items: page
                .items
                .into_iter()
                .filter(|p| {
                    p.head.ref_name == branch
                        && owner.as_ref().is_none_or(|o| {
                            p.head
                                .repo
                                .as_ref()
                                .is_some_and(|r| r.owner.to_lowercase() == *o)
                        })
                })
                .collect(),
            next_cursor: page.next_cursor,
        })
    }

    async fn pr_get(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<HostedPullRequest> {
        opts.cancel.check()?;
        let (pr, raw) = self.get_pr(repo, number, opts).await?;
        if pr.state != HostedPrState::Open
            || pr.mergeable.is_some()
            || mergeable_of(raw.obj("properties")).is_some()
        {
            return Ok(pr);
        }
        // The mergeability check is a separate call; failing it only leaves `mergeable`
        // unknown.
        let path = repo_path(repo)?;
        let merge = self
            .client
            .json(
                &DcRequest::get(format!("{path}/pull-requests/{}/merge", pr.number)),
                opts,
            )
            .await;
        let body = match merge {
            Ok(v) => v,
            Err(e) if is_cancel_or_timeout(&e) => return Err(e),
            Err(_) => return Ok(pr),
        };
        let mergeable = match body.str("outcome") {
            Some("CLEAN") => Some(true),
            Some("CONFLICTED") => Some(false),
            _ => body.bool("conflicted").map(|c| !c),
        };
        Ok(HostedPullRequest { mergeable, ..pr })
    }

    async fn pr_create(
        &self,
        repo: &HostedRepoId,
        spec: &HostedPrSpec,
        opts: &CallOptions,
    ) -> Result<HostedPullRequest> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        let mc = self.map_ctx()?;
        let title = js_trim(&spec.title);
        if title.is_empty() || utf16_len(title) > 255 || has_control_char(&title.replace('\t', ""))
        {
            return invalid(
                "bitbucketDc.title",
                "The pull request title is empty or too long.",
            );
        }
        let head = valid_ref_name(&spec.head.branch, "head branch")?;
        let base = valid_ref_name(&spec.base, "base branch")?;
        let head_ident = match &spec.head.repo {
            Some(r) => {
                repo_path(r)?;
                r
            }
            None => repo,
        };
        if spec.reviewers.iter().any(|r| !valid_segment(r)) {
            return invalid("bitbucketDc.reviewer", "A reviewer name is not valid.");
        }
        let side = |id: &HostedRepoId, branch: &str| {
            json!({
                "id": full_ref(branch),
                "repository": { "slug": id.name, "project": { "key": id.owner } },
            })
        };
        // Labels and assignees have no Data Center equivalent and are dropped.
        let mut body = Map::new();
        body.insert("title".into(), json!(title));
        body.insert("description".into(), json!(spec.body));
        body.insert("state".into(), json!("OPEN"));
        body.insert("fromRef".into(), side(head_ident, &head));
        body.insert("toRef".into(), side(repo, &base));
        body.insert(
            "reviewers".into(),
            Value::Array(
                spec.reviewers
                    .iter()
                    .map(|name| json!({ "user": { "name": name } }))
                    .collect(),
            ),
        );
        if spec.draft {
            body.insert("draft".into(), json!(true));
        }
        let req = DcRequest::new(HttpMethod::Post, format!("{path}/pull-requests"))
            .body(Value::Object(body));
        let res = self.client.json(&req, opts).await?;
        guard("pull request", map_pull_request(Some(&res), &mc))
    }

    async fn pr_merge(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedMergeSpec,
        opts: &CallOptions,
    ) -> Result<HostedMergeResult> {
        opts.cancel.check()?;
        let (pr, raw) = self.get_pr(repo, number, opts).await?;
        if pr.state != HostedPrState::Open {
            return Err(dc_error(
                ErrorCode::PreconditionFailed,
                "bitbucketDc.notOpen",
                format!("Pull request #{} is not open.", pr.number),
                None,
            )
            .with_detail("reason", "notMergeable")
            .with_detail("state", state_name(pr.state)));
        }
        if pr.draft {
            return Err(dc_error(
                ErrorCode::PreconditionFailed,
                "bitbucketDc.draft",
                "A draft pull request cannot be merged.",
                None,
            )
            .with_detail("reason", "draft"));
        }
        if let Some(expected) = &spec.expected_head_sha
            && expected.to_lowercase() != pr.head.sha.to_lowercase()
        {
            return Err(dc_error(
                ErrorCode::PreconditionFailed,
                "bitbucketDc.headChanged",
                "The pull request head moved.",
                None,
            )
            .with_detail("reason", "headChanged")
            .with_detail("expected", expected.as_str())
            .with_detail("actual", pr.head.sha.as_str()));
        }
        let Some(version) = raw.num("version") else {
            return Err(dc_error(
                ErrorCode::Io,
                "bitbucketDc.malformed",
                "Bitbucket sent a pull request without a version.",
                None,
            ));
        };
        let path = repo_path(repo)?;
        let strategy_id = match spec.method {
            HostedMergeMethod::Merge => "no-ff",
            HostedMergeMethod::Squash => "squash",
            HostedMergeMethod::Rebase => "rebase-ff-only",
        };
        let message = [spec.title.as_deref(), spec.message.as_deref()]
            .into_iter()
            .flatten()
            .map(js_trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut body = Map::new();
        body.insert("strategyId".into(), json!(strategy_id));
        if !message.is_empty() {
            body.insert("message".into(), json!(message));
        }
        let req = DcRequest::new(
            HttpMethod::Post,
            format!("{path}/pull-requests/{}/merge", pr.number),
        )
        .query("version", Some(js_number_string(version)))
        .body(Value::Object(body));
        let res = self.client.json(&req, opts).await?;
        let merged = guard(
            "merge",
            (|| {
                let body = req_rec(Some(&res), "pullRequest")?;
                let done = req_str(body, "state", "pullRequest")? == "MERGED";
                let sha = opt_str(
                    body.obj("properties").and_then(|p| p.obj("mergeCommit")),
                    "id",
                );
                Ok(HostedMergeResult {
                    merged: done,
                    sha: sha.filter(|_| done).map(str::to_owned),
                })
            })(),
        )?;
        if merged.merged && spec.delete_branch == Some(true) && pr.head.repo.is_some() {
            self.delete_source_branch(&pr, opts).await;
        }
        Ok(merged)
    }

    /// Best effort: a failure to delete the merged source branch never fails the merge.
    async fn delete_source_branch(&self, pr: &HostedPullRequest, opts: &CallOptions) {
        let Some(src) = &pr.head.repo else {
            return;
        };
        if !valid_segment(&src.owner) || !valid_segment(&src.name) {
            return;
        }
        let req = DcRequest::new(
            HttpMethod::Delete,
            format!(
                "/projects/{}/repos/{}/branches",
                encode_uri_component(&src.owner),
                encode_uri_component(&src.name)
            ),
        )
        .family(ApiFamily::BranchUtils)
        .body(json!({ "name": full_ref(&pr.head.ref_name), "dryRun": false }));
        if let Err(e) = self.client.send(&req, opts).await {
            tracing::warn!(
                code = e.code().as_str(),
                "bitbucketDc could not delete the source branch"
            );
        }
    }

    /// Best effort: deletes the comments already posted, newest first, so a failed review
    /// leaves nothing behind. Deliberately without the caller's cancellation: a cancelled
    /// review still cleans up. Reports how many were posted and how many were removed again.
    async fn rollback(
        &self,
        base: &str,
        posted: &[Posted],
        cause: &AppError,
        unidentified: usize,
    ) -> AppError {
        let mut removed = 0;
        let opts = CallOptions {
            timeout: Some(ROLLBACK_TIMEOUT),
            ..CallOptions::default()
        };
        for c in posted.iter().rev() {
            let req = DcRequest::new(
                HttpMethod::Delete,
                format!("{base}/comments/{}", encode_uri_component(&c.id)),
            )
            .query("version", Some(js_number_string(c.version)));
            if self.client.send(&req, &opts).await.is_ok() {
                removed += 1;
            }
        }
        let total = posted.len() + unidentified;
        if removed < total {
            tracing::warn!(
                posted = total,
                removed,
                "bitbucketDc could not roll back all review comments"
            );
        }
        with_posted(cause, total, removed)
    }

    /// Posts one comment; on failure returns the error and how many comments were created
    /// but cannot be removed (1 when the answer carries no id).
    async fn post_comment(
        &self,
        base: &str,
        payload: Value,
        opts: &CallOptions,
    ) -> std::result::Result<Posted, (AppError, usize)> {
        let req = DcRequest::new(HttpMethod::Post, format!("{base}/comments")).body(payload);
        let res = self.client.json(&req, opts).await.map_err(|e| (e, 0))?;
        let comment = guard(
            "comment",
            (|| {
                let rec = req_rec(Some(&res), "comment")?;
                let id = match rec.get("id") {
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(s)) => s.clone(),
                    _ => return Err(Malformed::new("comment.id")),
                };
                Ok(Posted {
                    id,
                    version: rec.num("version").unwrap_or(0.0),
                })
            })(),
        );
        // The comment was created but its id is unreadable: posted, yet not removable.
        comment.map_err(|e| (e, 1))
    }

    async fn pr_review(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedReviewSpec,
        opts: &CallOptions,
    ) -> Result<HostedReview> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        let n = valid_number(number)?;
        let body = js_trim(&spec.body);
        if spec.event == HostedReviewEvent::Comment && body.is_empty() && spec.comments.is_empty() {
            return invalid(
                "bitbucketDc.review",
                "A comment review needs a body or line comments.",
            );
        }
        if spec
            .comments
            .iter()
            .any(|c| js_trim(&c.path).is_empty() || has_control_char(&c.path) || c.line < 1)
        {
            return invalid(
                "bitbucketDc.comment",
                "A line comment needs a file path and a line number.",
            );
        }
        let root = self.client.root()?;
        let base = format!("{path}/pull-requests/{n}");
        let me = if spec.event == HostedReviewEvent::Comment {
            None
        } else {
            Some(self.whoami(opts).await?)
        };
        let mut posted: Vec<Posted> = Vec::new();
        let mut payloads = Vec::new();
        if !body.is_empty() {
            payloads.push(json!({ "text": body }));
        }
        for c in &spec.comments {
            let text = match &c.suggestion {
                None => c.body.clone(),
                Some(s) => format!(
                    "{}\n\n```suggestion\n{}\n```",
                    c.body,
                    s.replace("\r\n", "\n")
                ),
            };
            let right = c.side == HostedDiffSide::Right;
            payloads.push(json!({
                "text": text,
                "anchor": {
                    "path": c.path,
                    "line": c.line,
                    "lineType": if right { "ADDED" } else { "REMOVED" },
                    "fileType": if right { "TO" } else { "FROM" },
                    "diffType": "EFFECTIVE",
                },
            }));
        }
        for payload in payloads {
            match self.post_comment(&base, payload, opts).await {
                Ok(p) => posted.push(p),
                Err((e, unidentified)) => {
                    return Err(self.rollback(&base, &posted, &e, unidentified).await);
                }
            }
        }
        let web_url = format!(
            "{root}/projects/{}/repos/{}/pull-requests/{n}/overview",
            encode_uri_component(&repo.owner),
            encode_uri_component(&repo.name)
        );
        if let Some(me) = me {
            let approve = spec.event == HostedReviewEvent::Approve;
            let status = if approve { "APPROVED" } else { "NEEDS_WORK" };
            let req = DcRequest::new(
                HttpMethod::Put,
                format!("{base}/participants/{}", encode_uri_component(&me.slug)),
            )
            .body(json!({ "user": { "name": me.login }, "approved": approve, "status": status }));
            if let Err(e) = self.client.json(&req, opts).await {
                return Err(self.rollback(&base, &posted, &e, 0).await);
            }
            let id = posted
                .first()
                .map_or_else(|| format!("participant:{}", me.slug), |p| p.id.clone());
            return Ok(HostedReview {
                id,
                state: spec.event,
                web_url: Some(web_url),
            });
        }
        let first = posted.first().map(|p| p.id.clone());
        Ok(HostedReview {
            web_url: Some(match &first {
                None => web_url,
                Some(id) => format!("{web_url}?commentId={}", encode_uri_component(id)),
            }),
            id: first.unwrap_or_default(),
            state: HostedReviewEvent::Comment,
        })
    }

    async fn pr_diff(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<String> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        let n = valid_number(number)?;
        let req = DcRequest::get(format!("{path}/pull-requests/{n}.diff")).text(MAX_DIFF_BYTES);
        Ok(self.client.send(&req, opts).await?.text)
    }

    async fn ci_status_impl(
        &self,
        repo: &HostedRepoId,
        reference: &str,
        opts: &CallOptions,
    ) -> Result<HostedCiStatus> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        let root = self.client.root()?;
        let target = js_trim(reference);
        if target.is_empty()
            || utf16_len(target) > 1024
            || has_control_char(target)
            || target.starts_with('-')
        {
            return invalid("bitbucketDc.ref", "The commit or branch name is not valid.");
        }
        let mut sha = target.to_owned();
        if !is_full_sha(target) {
            let req = DcRequest::get(format!("{path}/commits"))
                .query("until", Some(target.to_owned()))
                .query("limit", Some("1".to_owned()));
            let res = self.client.json(&req, opts).await?;
            let resolved = guard(
                "commit list",
                (|| {
                    let values = req_arr(
                        req_rec(Some(&res), "commits")?.get("values"),
                        "commits.values",
                    )?;
                    let Some(first) = values.first() else {
                        return Ok(None);
                    };
                    let rec = first
                        .as_object()
                        .ok_or_else(|| Malformed::new("commit.id is missing"))?;
                    Ok(Some(req_str(rec, "id", "commit")?.to_owned()))
                })(),
            )?;
            let Some(resolved) = resolved else {
                return Err(dc_error(
                    ErrorCode::NotFound,
                    "bitbucketDc.noCommit",
                    format!("No commit found for {}.", truncate(target, 80)),
                    None,
                ));
            };
            sha = resolved;
        }
        let mut checks = Vec::new();
        let mut start: Option<f64> = None;
        for _ in 0..MAX_CI_PAGES {
            let req = DcRequest::get(format!(
                "/commits/{}",
                encode_uri_component(&sha.to_lowercase())
            ))
            .family(ApiFamily::Build)
            .query("limit", Some("100".to_owned()))
            .query("start", start.map(js_number_string));
            let res = self.client.json(&req, opts).await?;
            let (items, next) = guard(
                "build status",
                (|| {
                    let body = req_rec(Some(&res), "buildStatus")?;
                    let items = req_arr(body.get("values"), "buildStatus.values")?
                        .iter()
                        .map(map_ci_check)
                        .collect::<Mapped<Vec<_>>>()?;
                    let next = if body.bool("isLastPage") == Some(false) {
                        body.num("nextPageStart")
                    } else {
                        None
                    };
                    Ok((items, next))
                })(),
            )?;
            checks.extend(items);
            start = next;
            if start.is_none() {
                break;
            }
        }
        let web = format!(
            "{root}/projects/{}/repos/{}/commits/{}",
            encode_uri_component(&repo.owner),
            encode_uri_component(&repo.name),
            encode_uri_component(&sha)
        );
        Ok(build_ci_status(&sha, checks, web))
    }

    async fn template(
        &self,
        path: &str,
        file: &str,
        name: &str,
        opts: &CallOptions,
    ) -> Result<Option<HostedPrTemplate>> {
        let raw = file
            .split('/')
            .map(encode_uri_component)
            .collect::<Vec<_>>()
            .join("/");
        let req = DcRequest::get(format!("{path}/raw/{raw}")).text(MAX_TEMPLATE_BYTES);
        match self.client.send(&req, opts).await {
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
            Ok(res) if js_trim(&res.text).is_empty() => Ok(None),
            Ok(res) => Ok(Some(HostedPrTemplate {
                name: name.to_owned(),
                body: res.text,
            })),
        }
    }

    async fn templates_impl(
        &self,
        repo: &HostedRepoId,
        opts: &CallOptions,
    ) -> Result<Vec<HostedPrTemplate>> {
        opts.cancel.check()?;
        let path = repo_path(repo)?;
        let [(p0, n0), (p1, n1), (p2, n2), (p3, n3)] = TEMPLATE_PATHS;
        // All four lookups run at once (TS `Promise.all`); the first error in lookup order wins.
        let ((a, b), (c, d)) = zip(
            zip(
                self.template(&path, p0, n0, opts),
                self.template(&path, p1, n1, opts),
            ),
            zip(
                self.template(&path, p2, n2, opts),
                self.template(&path, p3, n3, opts),
            ),
        )
        .await;
        let mut out = Vec::new();
        for found in [a, b, c, d] {
            if let Some(t) = found? {
                out.push(t);
            }
        }
        Ok(out)
    }

    async fn upload_ssh_key_impl(
        &self,
        title: &str,
        public_key: &str,
        opts: &CallOptions,
    ) -> Result<HostedSshKey> {
        opts.cancel.check()?;
        let label = js_trim(title);
        let key = js_trim(public_key);
        if label.is_empty() || utf16_len(label) > 255 || has_control_char(label) {
            return invalid(
                "bitbucketDc.sshKey.title",
                "The SSH key title is empty or too long.",
            );
        }
        if !is_ssh_public_key(key) || utf16_len(key) > 16_384 {
            return invalid(
                "bitbucketDc.sshKey.format",
                "The text is not an OpenSSH public key.",
            );
        }
        let req = DcRequest::new(HttpMethod::Post, "/keys")
            .family(ApiFamily::Ssh)
            .body(json!({ "text": key, "label": label }));
        let res = self.client.json(&req, opts).await?;
        guard(
            "ssh key",
            (|| {
                let body = req_rec(Some(&res), "sshKey")?;
                let id = match body.get("id") {
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(s)) => s.clone(),
                    _ => return Err(Malformed::new("sshKey.id")),
                };
                Ok(HostedSshKey {
                    id,
                    title: body.str("label").unwrap_or(label).to_owned(),
                })
            })(),
        )
    }
}

impl HostingProviderPort for BitbucketDcProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn matches(&self, host: &str) -> bool {
        same_server_host(host, &self.host)
    }

    fn current_user<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>> {
        Box::pin(self.current_user_impl(opts))
    }

    fn repos<'a>(
        &'a self,
        query: &'a HostedRepoQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.repos_impl(query, opts))
    }

    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.repo_impl(id, opts))
    }

    fn forks(&self) -> &dyn HostingForks {
        self
    }

    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.create_repo_impl(spec, opts))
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
        Box::pin(self.ci_status_impl(repo, reference, opts))
    }

    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(self.templates_impl(repo, opts))
    }

    fn upload_ssh_key<'a>(
        &'a self,
        title: &'a str,
        public_key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>> {
        Box::pin(self.upload_ssh_key_impl(title, public_key, opts))
    }
}

impl HostingForks for BitbucketDcProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        page: &'a HostedPageQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.fork_list(repo, page, opts))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.fork_create(repo, spec, opts))
    }
}

impl HostingPullRequests for BitbucketDcProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedPrQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(self.pr_list(repo, query, opts))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.pr_get(repo, number, opts))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.pr_create(repo, spec, opts))
    }

    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(self.pr_merge(repo, number, spec, opts))
    }

    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(self.pr_review(repo, number, spec, opts))
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(self.pr_diff(repo, number, opts))
    }
}

/// Data Center has no tracker: every call is `Unsupported` (`details.feature: issues`), without
/// a request and before checking cancellation, as in TypeScript.
impl HostingIssues for BitbucketDcProvider {
    fn list<'a>(
        &'a self,
        _repo: &'a HostedRepoId,
        _query: &'a HostedIssueQuery,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(std::future::ready(no_issues()))
    }

    fn get<'a>(
        &'a self,
        _repo: &'a HostedRepoId,
        _number: u64,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(std::future::ready(no_issues()))
    }

    fn create<'a>(
        &'a self,
        _repo: &'a HostedRepoId,
        _spec: &'a HostedIssueSpec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(std::future::ready(no_issues()))
    }

    fn update<'a>(
        &'a self,
        _repo: &'a HostedRepoId,
        _number: u64,
        _patch: &'a HostedIssuePatch,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(std::future::ready(no_issues()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_key_format_matches_the_ts_expression() {
        for ok in [
            "ssh-ed25519 AAAA user@host",
            "ssh-rsa AAAA==",
            "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTY=",
            "sk-ssh-ed25519@openssh.com AAAAGnNr",
            "ssh-rsa AAAA a comment with  spaces",
        ] {
            assert!(is_ssh_public_key(ok), "{ok}");
        }
        for bad in [
            "not a key",
            "ssh-rsa",
            "ssh-rsa ",
            "ssh-RSA AAAA",
            "ssh-rsa AAAA====",
            "ssh-rsa ====",
            "ssh-rsa AAAA x\ny",
            "ssh-ed25519 AAAA\u{0} x",
            "ecdsa-sha2-nistp AAAA",
        ] {
            assert!(!is_ssh_public_key(bad), "{bad:?}");
        }
    }

    #[test]
    fn cursors_and_page_sizes() {
        assert_eq!(cursor_start(None).unwrap(), None);
        assert_eq!(cursor_start(Some("4")).unwrap(), Some(4));
        for bad in ["abc", "-1", "1; DROP", "1e9", "99999999999", ""] {
            assert!(cursor_start(Some(bad)).is_err(), "{bad}");
        }
        assert_eq!(clamp_per_page(None), 25);
        assert_eq!(clamp_per_page(Some(0)), 1);
        assert_eq!(clamp_per_page(Some(100_000)), 100);
        assert!(is_full_sha(&"B".repeat(40)));
        assert!(!is_full_sha("abc"));
    }
}
