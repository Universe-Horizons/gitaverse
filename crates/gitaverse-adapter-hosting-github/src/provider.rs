//! `GithubProvider`: one connection (host, token source) implementing `HostingProviderPort` on
//! the GitHub REST API v3, with the pull request review state and mergeability read through
//! GraphQL (port of `provider.ts`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace};
use gitaverse_hosting_common::json::JsonExt;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    HostedAffiliation, HostedCiStatus, HostedDiffSide, HostedForkSpec, HostedIssue,
    HostedIssuePatch, HostedIssueQuery, HostedIssueSpec, HostedIssueState, HostedIssueStateFilter,
    HostedMergeMethod, HostedMergeResult, HostedMergeSpec, HostedPage, HostedPageQuery,
    HostedPrQuery, HostedPrSpec, HostedPrState, HostedPrStateFilter, HostedPrTemplate,
    HostedPullRequest, HostedRepo, HostedRepoId, HostedRepoQuery, HostedRepoSpec, HostedReview,
    HostedReviewEvent, HostedReviewSpec, HostedReviewState, HostedSshKey, HostedUser, HostingForks,
    HostingIssues, HostingProviderPort, HostingPullRequests, HttpMethod, ProviderContext,
};
use serde_json::{Map, Value, json};

use crate::client::{ApiRequest, GithubClient, RetryPolicy};
use crate::config::{
    Endpoints, check_login, check_number, check_ref, clamp_per_page, encode_path, invalid,
    is_dot_com, js_trim, normalize_host, parse_cursor, repo_path, resolve_endpoints, valid_login,
};
use crate::errors::{Precondition, bad_payload, precondition, text_of};
use crate::mappers::{
    build_ci_status, is_pull_request_entry, map_check_runs, map_issue, map_pr, map_repo,
    map_statuses, map_user, review_state_of, safe_uint,
};

const SEARCH_CONCURRENCY: usize = 5;
const MAX_CHECK_PAGES: u32 = 5;
const MAX_TEMPLATES: usize = 20;

/// How a listing finds its items in a payload (TS `ListOptions.extract`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extract {
    /// The payload is the array.
    Array,
    /// The `items` array of a search payload.
    Items,
    /// The payload array without pull request entries (the issues endpoint lists both).
    ArrayWithoutPullRequests,
}

impl Extract {
    fn apply(self, json: &Value) -> Option<Vec<&Value>> {
        match self {
            Self::Array => json.as_array().map(|a| a.iter().collect()),
            Self::Items => json
                .as_obj()
                .and_then(|o| o.get("items"))
                .and_then(Value::as_array)
                .map(|a| a.iter().collect()),
            Self::ArrayWithoutPullRequests => json
                .as_array()
                .map(|a| a.iter().filter(|x| !is_pull_request_entry(x)).collect()),
        }
    }
}

/// Drops mapped items of a listing (client-side filtering; the page may come back shorter).
type Keep<'k, T> = Option<&'k (dyn Fn(&T) -> bool + Send + Sync)>;

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', ""))
}

/// `s.replace(/[\r\n]+/g, ' ').trim()`.
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_break = false;
    for c in s.chars() {
        if c == '\r' || c == '\n' {
            if !in_break {
                out.push(' ');
            }
            in_break = true;
        } else {
            out.push(c);
            in_break = false;
        }
    }
    js_trim(&out).to_owned()
}

/// Free search text that cannot add search qualifiers: GitHub ORs repeated `repo:`/`user:`
/// qualifiers, so `x repo:other/secret` would widen the scope to another repository. Double
/// quotes are dropped and every word containing `:` is quoted, which GitHub treats as plain
/// text.
pub(crate) fn search_text(s: &str) -> String {
    one_line(&s.replace('"', " "))
        .split(is_js_whitespace)
        .filter(|w| !w.is_empty())
        .map(|w| {
            if w.contains(':') {
                format!("\"{w}\"")
            } else {
                w.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A Markdown suggestion block whose fence is longer than any backtick run inside.
pub(crate) fn suggestion_block(text: &str) -> String {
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
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}suggestion\n{text}\n{fence}")
}

/// `/^(ssh-[a-z0-9-]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/=]+( [^\r\n]*)?$/`.
fn is_ssh_public_key(key: &str) -> bool {
    let Some((kind, rest)) = key.split_once(' ') else {
        return false;
    };
    let all = |s: &str, ok: fn(u8) -> bool| !s.is_empty() && s.bytes().all(ok);
    let kind_ok = kind.strip_prefix("ssh-").is_some_and(|t| {
        all(t, |b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
        })
    }) || kind
        .strip_prefix("ecdsa-sha2-nistp")
        .is_some_and(|t| all(t, |b| b.is_ascii_digit()))
        || kind.strip_prefix("sk-").is_some_and(|t| {
            all(t, |b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'@' | b'.' | b'-')
            })
        });
    if !kind_ok {
        return false;
    }
    let (blob, comment) = match rest.split_once(' ') {
        Some((blob, comment)) => (blob, Some(comment)),
        None => (rest, None),
    };
    all(blob, |b| {
        b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')
    }) && comment.is_none_or(|c| !c.contains(['\r', '\n']))
}

fn is_abort(e: &AppError) -> bool {
    matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// `String(id)` of a JSON number or string id; `None` for anything else.
fn id_string(x: Option<&Value>) -> Option<String> {
    match x? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn merge_method(m: HostedMergeMethod) -> &'static str {
    match m {
        HostedMergeMethod::Merge => "merge",
        HostedMergeMethod::Squash => "squash",
        HostedMergeMethod::Rebase => "rebase",
    }
}

fn review_event(e: HostedReviewEvent) -> &'static str {
    match e {
        HostedReviewEvent::Approve => "APPROVE",
        HostedReviewEvent::RequestChanges => "REQUEST_CHANGES",
        HostedReviewEvent::Comment => "COMMENT",
    }
}

fn issue_state(s: HostedIssueState) -> &'static str {
    match s {
        HostedIssueState::Open => "open",
        HostedIssueState::Closed => "closed",
    }
}

/// One GitHub connection (TS `GithubProvider`).
pub struct GithubProvider {
    client: GithubClient,
    host: String,
}

impl std::fmt::Debug for GithubProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubProvider")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl GithubProvider {
    /// A connection for `ctx.host` (and `ctx.base_url`). An invalid configuration does not
    /// fail here: every call then fails with `InvalidArgument` without touching the network.
    pub fn new(ctx: ProviderContext) -> Self {
        let endpoints = resolve_endpoints(&ctx.host, ctx.base_url.as_deref());
        Self::with_endpoints(ctx, endpoints, RetryPolicy::default())
    }

    pub(crate) fn with_endpoints(
        ctx: ProviderContext,
        endpoints: Result<Endpoints>,
        retry: RetryPolicy,
    ) -> Self {
        let host = normalize_host(&ctx.host);
        Self {
            client: GithubClient::new(ctx.http, ctx.clock, endpoints, ctx.token, retry),
            host,
        }
    }

    // ---- plumbing ------------------------------------------------------------------------

    async fn one<T>(
        &self,
        req: ApiRequest,
        map: impl FnOnce(&Value) -> Result<T>,
        opts: &CallOptions,
    ) -> Result<T> {
        let reply = self.client.call(&req, opts).await?;
        let json = GithubClient::json(&reply, req.what)?;
        map(&json)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the TS #list(path, query, page, what, map, o, opts) helper"
    )]
    async fn list<T>(
        &self,
        path: String,
        mut query: Vec<(&'static str, String)>,
        page: &HostedPageQuery,
        what: &'static str,
        map: impl Fn(&Value) -> Result<T>,
        opts: &CallOptions,
        extract: Extract,
        keep: Keep<'_, T>,
    ) -> Result<HostedPage<T>> {
        let cursor = parse_cursor(page.cursor.as_deref())?;
        query.push(("per_page", clamp_per_page(page.per_page).to_string()));
        query.push(("page", cursor.to_string()));
        let req = ApiRequest::get(path, what).query(query);
        let reply = self.client.call(&req, opts).await?;
        let json = GithubClient::json(&reply, what)?;
        let Some(raw) = extract.apply(&json) else {
            return Err(bad_payload(what, "expected a list"));
        };
        let mut items = Vec::with_capacity(raw.len());
        for x in raw {
            let item = map(x)?;
            if keep.is_none_or(|k| k(&item)) {
                items.push(item);
            }
        }
        Ok(HostedPage {
            items,
            next_cursor: reply.next_page.map(|n| n.to_string()),
        })
    }

    /// Maps `items` with bounded concurrency; the first error wins, order is kept.
    async fn pool<A: Sync, B: Send, F>(items: &[A], f: impl Fn(&A) -> F + Sync) -> Result<Vec<B>>
    where
        F: Future<Output = Result<B>> + Send,
    {
        let next = AtomicUsize::new(0);
        let results: Mutex<Vec<Option<B>>> = Mutex::new((0..items.len()).map(|_| None).collect());
        let failure: Mutex<Option<AppError>> = Mutex::new(None);
        let worker = || async {
            loop {
                if lock(&failure).is_some() {
                    return;
                }
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(item) = items.get(i) else {
                    return;
                };
                match f(item).await {
                    Ok(value) => {
                        if let Some(slot) = lock(&results).get_mut(i) {
                            *slot = Some(value);
                        }
                    }
                    Err(e) => {
                        let mut first = lock(&failure);
                        if first.is_none() {
                            *first = Some(e);
                        }
                    }
                }
            }
        };
        let workers: Vec<Pin<Box<dyn Future<Output = ()> + Send + '_>>> = (0..SEARCH_CONCURRENCY
            .min(items.len()))
            .map(|_| Box::pin(worker()) as Pin<Box<dyn Future<Output = ()> + Send + '_>>)
            .collect();
        join_all(workers).await;
        if let Some(e) = lock(&failure).take() {
            return Err(e);
        }
        let results = std::mem::take(&mut *lock(&results));
        results
            .into_iter()
            .map(|r| {
                r.ok_or_else(|| AppError::internal("a pooled request finished without a result"))
            })
            .collect()
    }

    // ---- users and repositories ----------------------------------------------------------

    async fn current_user_impl(&self, opts: &CallOptions) -> Result<HostedUser> {
        self.one(
            ApiRequest::get("/user", "reading the current user").auth(),
            |x| map_user(Some(x)),
            opts,
        )
        .await
    }

    async fn repos_impl(
        &self,
        query: &HostedRepoQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let what = "listing repositories";
        let host = self.host.as_str();
        let map = |x: &Value| map_repo(Some(x), host);
        let owner = query.owner.as_deref();
        if let Some(owner) = owner {
            check_login(owner, "owner")?;
        }
        let search = query.search.as_deref().map(search_text).unwrap_or_default();
        if !search.is_empty()
            && (query.affiliation == Some(HostedAffiliation::Mine) || owner.is_some())
        {
            let user = match owner {
                Some(owner) => owner.to_owned(),
                None => self.current_user_impl(opts).await?.login,
            };
            return self
                .list(
                    "/search/repositories".to_owned(),
                    vec![
                        ("q", format!("{search} in:name user:{user}")),
                        ("sort", "updated".to_owned()),
                    ],
                    &query.page,
                    what,
                    map,
                    opts,
                    Extract::Items,
                    None,
                )
                .await;
        }
        let needle = query
            .search
            .as_deref()
            .map(|s| one_line(s).to_lowercase())
            .unwrap_or_default();
        let keep_fn = |r: &HostedRepo| {
            r.id.name.to_lowercase().contains(&needle)
                || r.description.to_lowercase().contains(&needle)
        };
        let keep: Keep<'_, HostedRepo> = if needle.is_empty() {
            None
        } else {
            Some(&keep_fn)
        };
        if let Some(owner) = owner {
            let org = self
                .list(
                    format!("/orgs/{}/repos", encode_uri_component(owner)),
                    vec![("type", "all".to_owned()), ("sort", "pushed".to_owned())],
                    &query.page,
                    what,
                    map,
                    opts,
                    Extract::Array,
                    keep,
                )
                .await;
            match org {
                Err(e) if e.code() == ErrorCode::NotFound => {}
                other => return other,
            }
            return self
                .list(
                    format!("/users/{}/repos", encode_uri_component(owner)),
                    vec![("type", "owner".to_owned()), ("sort", "pushed".to_owned())],
                    &query.page,
                    what,
                    map,
                    opts,
                    Extract::Array,
                    keep,
                )
                .await;
        }
        let affiliation = if query.affiliation == Some(HostedAffiliation::Mine) {
            "owner"
        } else {
            "owner,collaborator,organization_member"
        };
        self.list(
            "/user/repos".to_owned(),
            vec![
                ("affiliation", affiliation.to_owned()),
                ("sort", "pushed".to_owned()),
            ],
            &query.page,
            what,
            map,
            opts,
            Extract::Array,
            keep,
        )
        .await
    }

    async fn repo_impl(&self, id: &HostedRepoId, opts: &CallOptions) -> Result<HostedRepo> {
        let p = repo_path(id)?;
        self.one(
            ApiRequest::get(format!("/repos/{p}"), "reading a repository"),
            |x| map_repo(Some(x), &self.host),
            opts,
        )
        .await
    }

    async fn list_forks(
        &self,
        repo: &HostedRepoId,
        page: &HostedPageQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let p = repo_path(repo)?;
        self.list(
            format!("/repos/{p}/forks"),
            vec![("sort", "newest".to_owned())],
            page,
            "listing forks",
            |x| map_repo(Some(x), &self.host),
            opts,
            Extract::Array,
            None,
        )
        .await
    }

    async fn create_fork(
        &self,
        repo: &HostedRepoId,
        spec: &HostedForkSpec,
        opts: &CallOptions,
    ) -> Result<HostedRepo> {
        let p = repo_path(repo)?;
        if let Some(owner) = &spec.owner
            && !valid_login(owner)
        {
            return Err(invalid(Message::new("github.owner", "Invalid fork owner.")));
        }
        if let Some(name) = &spec.name {
            repo_path(&HostedRepoId {
                name: name.clone(),
                ..repo.clone()
            })?;
        }
        let mut body = Map::new();
        if let Some(owner) = &spec.owner {
            body.insert("organization".to_owned(), owner.as_str().into());
        }
        if let Some(name) = &spec.name {
            body.insert("name".to_owned(), name.as_str().into());
        }
        self.one(
            ApiRequest::new(
                HttpMethod::Post,
                format!("/repos/{p}/forks"),
                "forking a repository",
            )
            .json(Value::Object(body))
            .auth(),
            |x| map_repo(Some(x), &self.host),
            opts,
        )
        .await
    }

    async fn create_repo_impl(
        &self,
        spec: &HostedRepoSpec,
        opts: &CallOptions,
    ) -> Result<HostedRepo> {
        repo_path(&HostedRepoId {
            host: self.host.clone(),
            owner: "x".to_owned(),
            name: spec.name.clone(),
        })?;
        if let Some(owner) = &spec.owner
            && !valid_login(owner)
        {
            return Err(invalid(Message::new(
                "github.owner",
                "Invalid repository owner.",
            )));
        }
        let path = match &spec.owner {
            None => "/user/repos".to_owned(),
            Some(owner) => format!("/orgs/{}/repos", encode_uri_component(owner)),
        };
        let mut body = Map::new();
        body.insert("name".to_owned(), spec.name.as_str().into());
        if let Some(description) = &spec.description {
            body.insert("description".to_owned(), description.as_str().into());
        }
        body.insert("private".to_owned(), spec.private.into());
        body.insert("auto_init".to_owned(), spec.initialize.into());
        self.one(
            ApiRequest::new(HttpMethod::Post, path, "creating a repository")
                .json(Value::Object(body))
                .auth()
                .map_error(|res, msg| {
                    (res.status == 422 && msg.fail_text().to_lowercase().contains("already exists"))
                        .then(|| {
                            precondition(
                                Precondition::AlreadyExists,
                                "creating a repository",
                                msg,
                                res.status,
                            )
                        })
                }),
            |x| map_repo(Some(x), &self.host),
            opts,
        )
        .await
    }

    // ---- pull requests -------------------------------------------------------------------

    fn head_filter(repo: &HostedRepoId, head: Option<&str>) -> Result<Option<String>> {
        let Some(head) = head else {
            return Ok(None);
        };
        let (owner, branch) = head.split_once(':').unwrap_or((repo.owner.as_str(), head));
        check_login(owner, "head owner")?;
        check_ref(branch)?;
        Ok(Some(format!("{owner}:{branch}")))
    }

    async fn list_pulls(
        &self,
        repo: &HostedRepoId,
        query: &HostedPrQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedPullRequest>> {
        let what = "listing pull requests";
        let p = repo_path(repo)?;
        let state = query.state.unwrap_or(HostedPrStateFilter::Open);
        for (value, purpose) in [
            (&query.author, "author"),
            (&query.assignee, "assignee"),
            (&query.reviewer, "reviewer"),
        ] {
            if let Some(v) = value {
                check_login(v, purpose)?;
            }
        }
        let head = Self::head_filter(repo, query.head.as_deref())?;
        if let Some(base) = &query.base {
            check_ref(base)?;
        }
        let search = query.search.as_deref().map(search_text).unwrap_or_default();
        let host = self.host.as_str();
        let map = |x: &Value| map_pr(Some(x), host, HostedReviewState::None);

        let needs_search = !search.is_empty()
            || query.author.is_some()
            || query.assignee.is_some()
            || query.reviewer.is_some()
            || state == HostedPrStateFilter::Merged;
        if !needs_search {
            let mut params = vec![
                (
                    "state",
                    match state {
                        HostedPrStateFilter::All => "all",
                        HostedPrStateFilter::Closed => "closed",
                        HostedPrStateFilter::Open | HostedPrStateFilter::Merged => "open",
                    }
                    .to_owned(),
                ),
                ("sort", "created".to_owned()),
                ("direction", "desc".to_owned()),
            ];
            if let Some(head) = &head {
                params.push(("head", head.clone()));
            }
            if let Some(base) = &query.base {
                params.push(("base", base.clone()));
            }
            let not_merged = |pr: &HostedPullRequest| pr.state != HostedPrState::Merged;
            let keep: Keep<'_, HostedPullRequest> = if state == HostedPrStateFilter::Closed {
                Some(&not_merged)
            } else {
                None
            };
            return self
                .list(
                    format!("/repos/{p}/pulls"),
                    params,
                    &query.page,
                    what,
                    map,
                    opts,
                    Extract::Array,
                    keep,
                )
                .await;
        }
        let head_branch = head
            .as_deref()
            .map(|h| h.split(':').nth(1).unwrap_or_default());
        let q = [
            format!("repo:{}/{}", repo.owner, repo.name),
            "is:pr".to_owned(),
            match state {
                HostedPrStateFilter::Open => "is:open",
                HostedPrStateFilter::Closed => "is:closed is:unmerged",
                HostedPrStateFilter::Merged => "is:merged",
                HostedPrStateFilter::All => "",
            }
            .to_owned(),
            query
                .author
                .as_ref()
                .map_or_else(String::new, |a| format!("author:{a}")),
            query
                .assignee
                .as_ref()
                .map_or_else(String::new, |a| format!("assignee:{a}")),
            query
                .reviewer
                .as_ref()
                .map_or_else(String::new, |r| format!("review-requested:{r}")),
            head_branch.map_or_else(String::new, |b| format!("head:{b}")),
            query
                .base
                .as_ref()
                .map_or_else(String::new, |b| format!("base:{b}")),
            search,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        let found = self
            .list(
                "/search/issues".to_owned(),
                vec![
                    ("q", q),
                    ("sort", "created".to_owned()),
                    ("order", "desc".to_owned()),
                ],
                &query.page,
                what,
                |x| {
                    safe_uint(x.as_obj().and_then(|o| o.get("number")))
                        .ok_or_else(|| bad_payload(what, "search result without number"))
                },
                opts,
                Extract::Items,
                None,
            )
            .await?;
        // Search results lack branches and mergeability: fetch each pull request in full.
        let full = Self::pool(&found.items, |&n| self.fetch_pull(&p, n, opts)).await?;
        Ok(HostedPage {
            items: full,
            next_cursor: found.next_cursor,
        })
    }

    async fn fetch_pull(
        &self,
        repo_p: &str,
        number: u64,
        opts: &CallOptions,
    ) -> Result<HostedPullRequest> {
        self.one(
            ApiRequest::get(
                format!("/repos/{repo_p}/pulls/{number}"),
                "reading a pull request",
            ),
            |x| map_pr(Some(x), &self.host, HostedReviewState::None),
            opts,
        )
        .await
    }

    async fn get_pull(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let p = repo_path(repo)?;
        check_number(number)?;
        let reply = self
            .client
            .call(
                &ApiRequest::get(
                    format!("/repos/{p}/pulls/{number}"),
                    "reading a pull request",
                ),
                opts,
            )
            .await?;
        let json = GithubClient::json(&reply, "reading a pull request")?;
        map_pr(Some(&json), &self.host, HostedReviewState::None)?;
        let (review_state, mergeable) = self.graphql_pull_info(repo, number, opts).await?;
        let mut merged = map_pr(Some(&json), &self.host, review_state)?;
        if merged.mergeable.is_none() && mergeable.is_some() {
            merged.mergeable = mergeable;
        }
        Ok(merged)
    }

    /// Review decision and mergeability from GraphQL; best effort (anonymous or failing:
    /// none), except that cancellation and timeouts fail the call.
    async fn graphql_pull_info(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<(HostedReviewState, Option<bool>)> {
        let none = (HostedReviewState::None, None);
        let Ok(url) = self.client.graphql_url() else {
            return Ok(none);
        };
        let req = ApiRequest {
            url: Some(url),
            path: None,
            idempotent: Some(true),
            ..ApiRequest::new(HttpMethod::Post, "", "reading review state")
                .auth()
                .json(json!({
                    "query": "query($o:String!,$n:String!,$num:Int!){repository(owner:$o,name:$n){pullRequest(number:$num){reviewDecision mergeable}}}",
                    "variables": { "o": repo.owner, "n": repo.name, "num": number },
                }))
        };
        let reply = match self.client.call(&req, opts).await {
            Ok(reply) => reply,
            Err(e) if is_abort(&e) => return Err(e),
            Err(e) => {
                tracing::debug!(code = e.code().as_str(), "github.graphql.skipped");
                return Ok(none);
            }
        };
        let json = GithubClient::json(&reply, "reading review state").ok();
        let pr = json.as_ref().and_then(|j| {
            j.as_obj()?
                .obj("data")?
                .obj("repository")?
                .obj("pullRequest")
        });
        let Some(pr) = pr else {
            return Ok(none);
        };
        let mergeable = match pr.str("mergeable") {
            Some("MERGEABLE") => Some(true),
            Some("CONFLICTING") => Some(false),
            _ => None,
        };
        Ok((review_state_of(pr.get("reviewDecision")), mergeable))
    }

    async fn create_pull(
        &self,
        repo: &HostedRepoId,
        spec: &HostedPrSpec,
        opts: &CallOptions,
    ) -> Result<HostedPullRequest> {
        const WHAT: &str = "creating a pull request";
        let p = repo_path(repo)?;
        if js_trim(&spec.title).is_empty() {
            return Err(invalid(Message::new(
                "github.pr.title",
                "A pull request needs a title.",
            )));
        }
        for r in [&spec.head.branch, &spec.base] {
            check_ref(r)?;
        }
        for l in spec.reviewers.iter().chain(&spec.assignees) {
            check_login(l, "user")?;
        }
        let mut head = spec.head.branch.clone();
        let mut head_repo: Option<String> = None;
        if let Some(hr) = &spec.head.repo {
            repo_path(hr)?;
            let same_owner = hr.owner.to_lowercase() == repo.owner.to_lowercase();
            let same_name = hr.name.to_lowercase() == repo.name.to_lowercase();
            if !same_owner {
                head = format!("{}:{head}", hr.owner);
            }
            if !same_name || head.contains(':') {
                head_repo = Some(format!("{}/{}", hr.owner, hr.name));
            }
            if same_owner && same_name {
                head_repo = None;
            }
        }
        let mut body = Map::new();
        body.insert("title".to_owned(), spec.title.as_str().into());
        body.insert("body".to_owned(), spec.body.as_str().into());
        body.insert("head".to_owned(), head.into());
        if let Some(head_repo) = head_repo {
            body.insert("head_repo".to_owned(), head_repo.into());
        }
        body.insert("base".to_owned(), spec.base.as_str().into());
        body.insert("draft".to_owned(), spec.draft.into());
        body.insert("maintainer_can_modify".to_owned(), true.into());
        let created = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Post, format!("/repos/{p}/pulls"), WHAT)
                    .auth()
                    .json(Value::Object(body))
                    .map_error(|res, msg| {
                        if res.status != 422 {
                            return None;
                        }
                        let text = msg.fail_text().to_lowercase();
                        if text.contains("already exists") {
                            return Some(precondition(Precondition::AlreadyExists, WHAT, msg, 422));
                        }
                        if text.contains("draft") {
                            return Some(precondition(Precondition::Draft, WHAT, msg, 422));
                        }
                        None
                    }),
                opts,
            )
            .await?;
        let json = GithubClient::json(&created, WHAT)?;
        let pr = map_pr(Some(&json), &self.host, HostedReviewState::None)?;
        let number = pr.number;

        // Follow-ups are best effort: the pull request exists now, so a failure here must not
        // hide it (nor is closing it a sane rollback). Failures are logged; the returned record
        // is re-read.
        let mut touched = false;
        if !spec.reviewers.is_empty() {
            let r = self
                .client
                .call(
                    &ApiRequest::new(
                        HttpMethod::Post,
                        format!("/repos/{p}/pulls/{number}/requested_reviewers"),
                        "requesting reviewers",
                    )
                    .json(json!({ "reviewers": spec.reviewers }))
                    .auth(),
                    opts,
                )
                .await;
            touched = true;
            if let Err(e) = r {
                if is_abort(&e) {
                    return Err(e);
                }
                tracing::warn!(
                    number,
                    code = e.code().as_str(),
                    "github.pr.reviewersFailed"
                );
            }
        }
        if !spec.labels.is_empty() || !spec.assignees.is_empty() {
            let mut patch = Map::new();
            if !spec.labels.is_empty() {
                patch.insert("labels".to_owned(), json!(spec.labels));
            }
            if !spec.assignees.is_empty() {
                patch.insert("assignees".to_owned(), json!(spec.assignees));
            }
            let r = self
                .client
                .call(
                    &ApiRequest::new(
                        HttpMethod::Patch,
                        format!("/repos/{p}/issues/{number}"),
                        "labelling a pull request",
                    )
                    .json(Value::Object(patch))
                    .auth(),
                    opts,
                )
                .await;
            touched = true;
            if let Err(e) = r {
                if is_abort(&e) {
                    return Err(e);
                }
                tracing::warn!(number, code = e.code().as_str(), "github.pr.metadataFailed");
            }
        }
        if !touched {
            return Ok(pr);
        }
        match self.fetch_pull(&p, number, opts).await {
            Ok(again) => Ok(again),
            Err(e) if is_abort(&e) => Err(e),
            Err(_) => Ok(pr),
        }
    }

    async fn merge_pull(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedMergeSpec,
        opts: &CallOptions,
    ) -> Result<HostedMergeResult> {
        const WHAT: &str = "merging a pull request";
        let p = repo_path(repo)?;
        check_number(number)?;
        let mut body = Map::new();
        body.insert("merge_method".to_owned(), merge_method(spec.method).into());
        if let Some(sha) = &spec.expected_head_sha {
            body.insert("sha".to_owned(), sha.as_str().into());
        }
        if let Some(title) = &spec.title {
            body.insert("commit_title".to_owned(), title.as_str().into());
        }
        if let Some(message) = &spec.message {
            body.insert("commit_message".to_owned(), message.as_str().into());
        }
        let reply = self
            .client
            .call(
                &ApiRequest::new(
                    HttpMethod::Put,
                    format!("/repos/{p}/pulls/{number}/merge"),
                    WHAT,
                )
                .auth()
                .json(Value::Object(body))
                .map_error(|res, msg| match res.status {
                    405 => Some(precondition(Precondition::NotMergeable, WHAT, msg, 405)),
                    409 => Some(precondition(Precondition::HeadChanged, WHAT, msg, 409)),
                    _ => None,
                }),
                opts,
            )
            .await?;
        let json = GithubClient::json(&reply, WHAT)?;
        let merged = json.as_obj().and_then(|o| o.bool("merged")) == Some(true);
        let sha = json
            .as_obj()
            .and_then(|o| o.str("sha"))
            .filter(|_| merged)
            .map(str::to_owned);
        if merged && spec.delete_branch == Some(true) {
            self.delete_head_branch(&p, number, opts).await;
        }
        Ok(HostedMergeResult { merged, sha })
    }

    /// Best effort: the merge already happened.
    async fn delete_head_branch(&self, repo_p: &str, number: u64, opts: &CallOptions) {
        let Ok(pr) = self.fetch_pull(repo_p, number, opts).await else {
            return;
        };
        let Some(head_repo) = &pr.head.repo else {
            return;
        };
        let same_repo = pr.base.repo.as_ref().is_some_and(|base| {
            head_repo.owner.to_lowercase() == base.owner.to_lowercase()
                && head_repo.name.to_lowercase() == base.name.to_lowercase()
        });
        if same_repo && pr.head.ref_name == pr.base.ref_name {
            return;
        }
        let Ok(hp) = repo_path(head_repo) else {
            return;
        };
        let r = self
            .client
            .call(
                &ApiRequest::new(
                    HttpMethod::Delete,
                    format!(
                        "/repos/{hp}/git/refs/heads/{}",
                        encode_path(&pr.head.ref_name)
                    ),
                    "deleting the merged branch",
                )
                .auth(),
                opts,
            )
            .await;
        if let Err(e) = r {
            tracing::warn!(
                number,
                code = e.code().as_str(),
                "github.pr.deleteBranchFailed"
            );
        }
    }

    async fn review_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedReviewSpec,
        opts: &CallOptions,
    ) -> Result<HostedReview> {
        const WHAT: &str = "submitting a review";
        let p = repo_path(repo)?;
        check_number(number)?;
        if spec.event != HostedReviewEvent::Approve
            && js_trim(&spec.body).is_empty()
            && spec.comments.is_empty()
        {
            return Err(invalid(Message::new(
                "github.review.body",
                "This review needs a comment.",
            )));
        }
        let comments: Vec<Value> = spec
            .comments
            .iter()
            .map(|c| {
                let body = match &c.suggestion {
                    None => c.body.clone(),
                    Some(s) => format!("{}\n\n{}", c.body, suggestion_block(s)),
                };
                json!({
                    "path": c.path,
                    "line": c.line,
                    "side": match c.side {
                        HostedDiffSide::Left => "LEFT",
                        HostedDiffSide::Right => "RIGHT",
                    },
                    "body": body,
                })
            })
            .collect();
        let reply = self
            .client
            .call(
                &ApiRequest::new(
                    HttpMethod::Post,
                    format!("/repos/{p}/pulls/{number}/reviews"),
                    WHAT,
                )
                .auth()
                .json(json!({
                    "event": review_event(spec.event),
                    "body": spec.body,
                    "comments": comments,
                })),
                opts,
            )
            .await?;
        let json = GithubClient::json(&reply, WHAT)?;
        let Some(id) = id_string(json.as_obj().and_then(|o| o.get("id"))) else {
            return Err(bad_payload(WHAT, "missing \"id\""));
        };
        Ok(HostedReview {
            id,
            state: spec.event,
            web_url: json
                .as_obj()
                .and_then(|o| o.str("html_url"))
                .map(str::to_owned),
        })
    }

    async fn diff_impl(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<String> {
        const WHAT: &str = "reading a pull request diff";
        let p = repo_path(repo)?;
        check_number(number)?;
        let req = ApiRequest {
            accept: Some("application/vnd.github.v3.diff"),
            ..ApiRequest::get(format!("/repos/{p}/pulls/{number}"), WHAT).map_error(|res, msg| {
                let too_large = || {
                    let text = msg.fail_text().to_lowercase();
                    text.contains("too large") || text.contains("exceeded")
                };
                (res.status == 406 || (res.status == 422 && too_large()))
                    .then(|| precondition(Precondition::DiffTooLarge, WHAT, msg, res.status))
            })
        };
        let reply = self.client.call(&req, opts).await?;
        Ok(text_of(&reply.body))
    }

    // ---- issues --------------------------------------------------------------------------

    async fn list_issues(
        &self,
        repo: &HostedRepoId,
        query: &HostedIssueQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedIssue>> {
        let what = "listing issues";
        let p = repo_path(repo)?;
        let state = query.state.unwrap_or(HostedIssueStateFilter::Open);
        for (value, purpose) in [(&query.assignee, "assignee"), (&query.author, "author")] {
            if let Some(v) = value {
                check_login(v, purpose)?;
            }
        }
        for l in &query.labels {
            if js_trim(l).is_empty() || l.contains([',', '\r', '\n', '"']) {
                return Err(invalid(
                    Message::new("github.issue.label", "Invalid label: {label}")
                        .with_param("label", l.as_str()),
                ));
            }
        }
        let search = query.search.as_deref().map(search_text).unwrap_or_default();
        let map = |x: &Value| map_issue(Some(x));
        let state_text = match state {
            HostedIssueStateFilter::Open => "open",
            HostedIssueStateFilter::Closed => "closed",
            HostedIssueStateFilter::All => "all",
        };
        if !search.is_empty() {
            let mut parts = vec![
                format!("repo:{}/{}", repo.owner, repo.name),
                "is:issue".to_owned(),
                if state == HostedIssueStateFilter::All {
                    String::new()
                } else {
                    format!("is:{state_text}")
                },
                query
                    .assignee
                    .as_ref()
                    .map_or_else(String::new, |a| format!("assignee:{a}")),
                query
                    .author
                    .as_ref()
                    .map_or_else(String::new, |a| format!("author:{a}")),
            ];
            parts.extend(query.labels.iter().map(|l| format!("label:{}", quote(l))));
            parts.push(search);
            let q = parts
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            return self
                .list(
                    "/search/issues".to_owned(),
                    vec![
                        ("q", q),
                        ("sort", "created".to_owned()),
                        ("order", "desc".to_owned()),
                    ],
                    &query.page,
                    what,
                    map,
                    opts,
                    Extract::Items,
                    None,
                )
                .await;
        }
        let mut params = vec![
            ("state", state_text.to_owned()),
            ("sort", "created".to_owned()),
            ("direction", "desc".to_owned()),
        ];
        if let Some(a) = &query.assignee {
            params.push(("assignee", a.clone()));
        }
        if let Some(a) = &query.author {
            params.push(("creator", a.clone()));
        }
        if !query.labels.is_empty() {
            params.push(("labels", query.labels.join(",")));
        }
        // The issues endpoint also lists pull requests; they are not issues here.
        self.list(
            format!("/repos/{p}/issues"),
            params,
            &query.page,
            what,
            map,
            opts,
            Extract::ArrayWithoutPullRequests,
            None,
        )
        .await
    }

    async fn get_issue(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<HostedIssue> {
        let p = repo_path(repo)?;
        check_number(number)?;
        self.issue_call(
            ApiRequest::get(format!("/repos/{p}/issues/{number}"), "reading an issue"),
            opts,
        )
        .await
    }

    /// One issue payload; a pull request number is not an issue (`NotFound`).
    async fn issue_call(&self, req: ApiRequest, opts: &CallOptions) -> Result<HostedIssue> {
        let reply = self.client.call(&req, opts).await?;
        let json = GithubClient::json(&reply, req.what)?;
        if is_pull_request_entry(&json) {
            return Err(AppError::new(
                ErrorCode::NotFound,
                Message::new(
                    "github.issue.isPullRequest",
                    "That number is a pull request, not an issue.",
                ),
            ));
        }
        map_issue(Some(&json))
    }

    async fn create_issue(
        &self,
        repo: &HostedRepoId,
        spec: &HostedIssueSpec,
        opts: &CallOptions,
    ) -> Result<HostedIssue> {
        let p = repo_path(repo)?;
        if js_trim(&spec.title).is_empty() {
            return Err(invalid(Message::new(
                "github.issue.title",
                "An issue needs a title.",
            )));
        }
        for a in &spec.assignees {
            check_login(a, "assignee")?;
        }
        self.issue_call(
            ApiRequest::new(
                HttpMethod::Post,
                format!("/repos/{p}/issues"),
                "creating an issue",
            )
            .auth()
            .json(json!({
                "title": spec.title,
                "body": spec.body,
                "labels": spec.labels,
                "assignees": spec.assignees,
            })),
            opts,
        )
        .await
    }

    async fn update_issue(
        &self,
        repo: &HostedRepoId,
        number: u64,
        patch: &HostedIssuePatch,
        opts: &CallOptions,
    ) -> Result<HostedIssue> {
        let p = repo_path(repo)?;
        check_number(number)?;
        if patch
            .title
            .as_deref()
            .is_some_and(|t| js_trim(t).is_empty())
        {
            return Err(invalid(Message::new(
                "github.issue.title",
                "An issue needs a title.",
            )));
        }
        for a in patch.assignees.iter().flatten() {
            check_login(a, "assignee")?;
        }
        let mut body = Map::new();
        if let Some(title) = &patch.title {
            body.insert("title".to_owned(), title.as_str().into());
        }
        if let Some(text) = &patch.body {
            body.insert("body".to_owned(), text.as_str().into());
        }
        if let Some(state) = patch.state {
            body.insert("state".to_owned(), issue_state(state).into());
        }
        if let Some(labels) = &patch.labels {
            body.insert("labels".to_owned(), json!(labels));
        }
        if let Some(assignees) = &patch.assignees {
            body.insert("assignees".to_owned(), json!(assignees));
        }
        if body.is_empty() {
            return self.get_issue(repo, number, opts).await;
        }
        self.issue_call(
            ApiRequest::new(
                HttpMethod::Patch,
                format!("/repos/{p}/issues/{number}"),
                "updating an issue",
            )
            .auth()
            .json(Value::Object(body)),
            opts,
        )
        .await
    }

    // ---- CI, templates, keys -------------------------------------------------------------

    async fn ci_status_impl(
        &self,
        repo: &HostedRepoId,
        reference: &str,
        opts: &CallOptions,
    ) -> Result<HostedCiStatus> {
        const WHAT: &str = "reading CI status";
        let p = repo_path(repo)?;
        check_ref(reference)?;
        let enc = encode_path(reference);
        let status = self
            .client
            .call(
                &ApiRequest::get(format!("/repos/{p}/commits/{enc}/status"), WHAT)
                    .query(vec![("per_page", "100".to_owned())]),
                opts,
            )
            .await?;
        let sj = GithubClient::json(&status, WHAT)?;
        let mut checks = map_statuses(&sj);
        let Some(sha) = sj.as_obj().and_then(|o| o.str("sha")) else {
            return Err(bad_payload(WHAT, "missing \"sha\""));
        };

        for page in 1..=MAX_CHECK_PAGES {
            let runs = self
                .client
                .call(
                    &ApiRequest::get(format!("/repos/{p}/commits/{enc}/check-runs"), WHAT).query(
                        vec![("per_page", "100".to_owned()), ("page", page.to_string())],
                    ),
                    opts,
                )
                .await;
            let runs = match runs {
                Ok(runs) => runs,
                // Tokens without the checks scope or GitHub Apps only setups: statuses alone
                // are fine.
                Err(e) if matches!(e.code(), ErrorCode::NotFound | ErrorCode::AuthFailed) => {
                    break;
                }
                Err(e) => return Err(e),
            };
            let rj = GithubClient::json(&runs, WHAT)?;
            checks.extend(map_check_runs(&rj));
            if runs.next_page.is_none() {
                break;
            }
        }
        let url = self
            .client
            .endpoints()
            .as_ref()
            .ok()
            .map(|e| format!("{}/{}/{}/commit/{sha}/checks", e.web, repo.owner, repo.name));
        Ok(build_ci_status(sha, checks, url))
    }

    async fn template_listing(&self, p: &str, dir: &str, opts: &CallOptions) -> Result<Vec<Value>> {
        let path = if dir.is_empty() {
            format!("/repos/{p}/contents")
        } else {
            format!("/repos/{p}/contents/{}", encode_path(dir))
        };
        let reply = self
            .client
            .call(
                // An empty repository answers 404 or 409; both mean "no templates".
                &ApiRequest::get(path, "reading pull request templates").map_error(|res, _| {
                    (res.status == 409).then(|| {
                        AppError::new(
                            ErrorCode::NotFound,
                            Message::new("github.empty", "Empty repository."),
                        )
                    })
                }),
                opts,
            )
            .await?;
        let json = GithubClient::json(&reply, "reading pull request templates")?;
        Ok(match json {
            Value::Array(items) => items,
            _ => Vec::new(),
        })
    }

    async fn template_file(&self, p: &str, path: &str, opts: &CallOptions) -> Result<String> {
        let req = ApiRequest {
            accept: Some("application/vnd.github.raw+json"),
            max_response_bytes: Some(1024 * 1024),
            ..ApiRequest::get(
                format!("/repos/{p}/contents/{}", encode_path(path)),
                "reading pull request templates",
            )
        };
        let reply = self.client.call(&req, opts).await?;
        Ok(text_of(&reply.body))
    }

    async fn templates_impl(
        &self,
        repo: &HostedRepoId,
        opts: &CallOptions,
    ) -> Result<Vec<HostedPrTemplate>> {
        let p = repo_path(repo)?;
        let mut out: Vec<HostedPrTemplate> = Vec::new();
        let mut have_default = false;
        for dir in [".github", "", "docs"] {
            let entries = match self.template_listing(&p, dir, opts).await {
                Ok(entries) => entries,
                Err(e) if e.code() == ErrorCode::NotFound => continue,
                Err(e) => return Err(e),
            };
            for entry in &entries {
                let Some(entry) = entry.as_obj() else {
                    continue;
                };
                let (Some(name), Some(path)) = (entry.str("name"), entry.str("path")) else {
                    continue;
                };
                let kind = entry.str("type");
                if kind == Some("file")
                    && name.eq_ignore_ascii_case("pull_request_template.md")
                    && !have_default
                {
                    let body = self.template_file(&p, path, opts).await?;
                    out.push(HostedPrTemplate {
                        name: "default".to_owned(),
                        body,
                    });
                    have_default = true;
                } else if kind == Some("dir") && name.eq_ignore_ascii_case("pull_request_template")
                {
                    let files = match self.template_listing(&p, path, opts).await {
                        Ok(files) => files,
                        Err(e) if e.code() == ErrorCode::NotFound => continue,
                        Err(e) => return Err(e),
                    };
                    for f in &files {
                        let Some(fe) = f.as_obj() else {
                            continue;
                        };
                        let (Some(fname), Some(fpath)) = (fe.str("name"), fe.str("path")) else {
                            continue;
                        };
                        if fe.str("type") != Some("file")
                            || !has_template_extension(fname)
                            || out.len() >= MAX_TEMPLATES
                        {
                            continue;
                        }
                        let body = self.template_file(&p, fpath, opts).await?;
                        out.push(HostedPrTemplate {
                            name: fname.to_owned(),
                            body,
                        });
                    }
                }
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
        const WHAT: &str = "uploading an SSH key";
        let key = js_trim(public_key);
        if !is_ssh_public_key(key) {
            return Err(invalid(Message::new(
                "github.ssh.key",
                "The SSH public key is not a single OpenSSH public key line.",
            )));
        }
        if js_trim(title).is_empty() || title.contains(['\r', '\n']) {
            return Err(invalid(Message::new(
                "github.ssh.title",
                "Invalid SSH key title.",
            )));
        }
        let reply = self
            .client
            .call(
                &ApiRequest::new(HttpMethod::Post, "/user/keys", WHAT)
                    .auth()
                    .json(json!({ "title": title, "key": key }))
                    .map_error(|res, msg| {
                        let text = msg.fail_text().to_lowercase();
                        (res.status == 422
                            && (text.contains("already in use") || text.contains("already exists")))
                        .then(|| precondition(Precondition::AlreadyExists, WHAT, msg, 422))
                    }),
                opts,
            )
            .await?;
        let json = GithubClient::json(&reply, WHAT)?;
        let Some(id) = id_string(json.as_obj().and_then(|o| o.get("id"))) else {
            return Err(bad_payload(WHAT, "missing \"id\""));
        };
        Ok(HostedSshKey {
            id,
            title: json
                .as_obj()
                .and_then(|o| o.str("title"))
                .unwrap_or(title)
                .to_owned(),
        })
    }
}

/// `/\.(md|markdown|txt)$/i`.
fn has_template_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".md", ".markdown", ".txt"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Polls every future until all are done (no spawning: they run on the caller's task).
async fn join_all(mut futures: Vec<Pin<Box<dyn Future<Output = ()> + Send + '_>>>) {
    std::future::poll_fn(move |cx: &mut Context<'_>| {
        futures.retain_mut(|f| f.as_mut().poll(cx).is_pending());
        if futures.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

impl HostingForks for GithubProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        page: &'a HostedPageQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.list_forks(repo, page, opts))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.create_fork(repo, spec, opts))
    }
}

impl HostingPullRequests for GithubProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedPrQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(self.list_pulls(repo, query, opts))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.get_pull(repo, number, opts))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.create_pull(repo, spec, opts))
    }

    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(self.merge_pull(repo, number, spec, opts))
    }

    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(self.review_impl(repo, number, spec, opts))
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(self.diff_impl(repo, number, opts))
    }
}

impl HostingIssues for GithubProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedIssueQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(self.list_issues(repo, query, opts))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.get_issue(repo, number, opts))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedIssueSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.create_issue(repo, spec, opts))
    }

    fn update<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        patch: &'a HostedIssuePatch,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.update_issue(repo, number, patch, opts))
    }
}

impl HostingProviderPort for GithubProvider {
    fn id(&self) -> &'static str {
        "github"
    }

    fn matches(&self, host: &str) -> bool {
        let h = normalize_host(host);
        h == self.host || (is_dot_com(&self.host) && is_dot_com(&h))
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
