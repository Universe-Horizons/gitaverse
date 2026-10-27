//! `HostingProviderPort` over the Gitea / Forgejo REST API v1 (`/api/v1`), personal access
//! tokens (port of `provider.ts`).
//!
//! Gitea differences handled here (see the crate documentation for the user-visible ones):
//! - Pull requests carry no draft flag in older servers: drafts are the `WIP:` title prefix.
//! - Issue and pull request creation take label ids, not names: names are resolved first.
//! - Issues and pull requests share the `/issues` endpoints: pull requests are filtered out.
//! - Several list filters (assignee, reviewer, head, base, search of pull requests) have no
//!   server-side counterpart and are applied to each page.
//! - The review state is derived from the review list; the list view shows only requested
//!   reviews.

use std::time::Duration;

use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace, utf16_len};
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
use serde_json::{Map, Number, Value, json};
use url::Url;

use crate::client::{ApiReply, ApiRequest, ClientDeps, GiteaClient, RetryPolicy};
use crate::config::{
    check_branch, check_login, check_number, check_owner, check_ref, clamp_per_page, encode_path,
    invalid, normalize_host, parse_cursor, repo_path, resolve_endpoints,
};
use crate::errors::{ApiMessage, bad_payload, precondition, text_of};
use crate::mappers::{
    MapContext, add_wip, aggregate_reviews, map_ci_status, map_current_user, map_issue, map_pull,
    map_repo, map_review, map_ssh_key, map_template,
};

/// Options beyond the plug-in context (TS `GiteaProviderOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GiteaProviderOptions {
    /// The connection id; `gitea` when `None` (for example `forgejo` for a Forgejo-labelled
    /// connection).
    pub id: Option<String>,
    /// Retry tuning (tests shorten it).
    pub retry: RetryPolicy,
}

const MAX_DIFF_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TEMPLATE_BYTES: u64 = 1024 * 1024;
const MAX_TEMPLATES: usize = 20;
const MAX_LABEL_PAGES: u32 = 10;
const TEMPLATE_DIRS: [&str; 4] = ["", ".gitea", ".github", "docs"];
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(10);

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn is_abort(code: ErrorCode) -> bool {
    code == ErrorCode::Cancelled || code == ErrorCode::Timeout
}

fn trim_js(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// Options for a best-effort rollback: never cancelled by the caller, ten seconds at most.
fn rollback_options() -> CallOptions {
    CallOptions {
        timeout: Some(ROLLBACK_TIMEOUT),
        ..CallOptions::default()
    }
}

/// `lower` has the word `word` (`\bword\b`, ASCII word characters).
fn has_word(lower: &str, word: &str) -> bool {
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = lower.as_bytes();
    lower.match_indices(word).any(|(i, _)| {
        let before = i.checked_sub(1).and_then(|j| bytes.get(j)).copied();
        let after = bytes.get(i + word.len()).copied();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// The suffixes of `text` after an optional single character that is not a line terminator
/// (`.?` in a JavaScript regular expression).
fn after_optional_char(text: &str) -> Vec<&str> {
    let mut out = vec![text];
    if let Some(c) = text.chars().next()
        && !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
    {
        out.push(text.get(c.len_utf8()..).unwrap_or_default());
    }
    out
}

/// `/out.?of.?date/` on lower-case text.
fn says_out_of_date(lower: &str) -> bool {
    lower.match_indices("out").any(|(i, _)| {
        let rest = lower.get(i + 3..).unwrap_or_default();
        after_optional_char(rest).into_iter().any(|r| {
            r.strip_prefix("of").is_some_and(|r| {
                after_optional_char(r)
                    .into_iter()
                    .any(|r| r.starts_with("date"))
            })
        })
    })
}

/// TS `/work in progress|\bwip\b|draft/i`.
fn says_draft(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("work in progress") || has_word(&lower, "wip") || lower.contains("draft")
}

/// TS `/head|out.?of.?date|mismatch|changed/i`.
fn says_head_changed(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("head")
        || says_out_of_date(&lower)
        || lower.contains("mismatch")
        || lower.contains("changed")
}

/// TS `/already|has been used|exists/i`.
fn says_exists(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("already") || lower.contains("has been used") || lower.contains("exists")
}

/// `^(?:ssh-[a-z0-9-]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/]+={0,3}(?: [^\r\n]*)?$`.
fn is_openssh_key(key: &str) -> bool {
    let Some((kind, rest)) = key.split_once(' ') else {
        return false;
    };
    let all = |s: &str, ok: fn(u8) -> bool| !s.is_empty() && s.bytes().all(ok);
    let kind_ok = kind.strip_prefix("ssh-").is_some_and(|s| {
        all(s, |b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
        })
    }) || kind
        .strip_prefix("ecdsa-sha2-nistp")
        .is_some_and(|s| all(s, |b| b.is_ascii_digit()))
        || kind.strip_prefix("sk-").is_some_and(|s| {
            all(s, |b| {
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
    let data = blob.trim_end_matches('=');
    let padding = blob.len() - data.len();
    all(data, |b| {
        b.is_ascii_alphanumeric() || b == b'+' || b == b'/'
    }) && padding <= 3
        && comment.is_none_or(|c| !c.contains(['\r', '\n']))
}

/// `pull_request_template[.md|.markdown|.txt]`, any case.
fn is_template_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_prefix("pull_request_template")
        .is_some_and(|ext| matches!(ext, "" | ".md" | ".markdown" | ".txt"))
}

/// A `.md`, `.markdown` or `.txt` file, any case.
fn is_template_in_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".md", ".markdown", ".txt"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn not_an_issue(number: u64, what: &str) -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new(
            "gitea.notAnIssue",
            "#{number} is a pull request, not an issue.",
        )
        .with_param("number", number),
    )
    .with_detail("number", number)
    .with_detail("what", what)
}

fn already_exists(
    what: &'static str,
) -> impl Fn(&crate::errors::FailedResponse<'_>, &ApiMessage) -> Option<AppError> + Send + Sync + 'static
{
    move |r, msg| (r.status == 409).then(|| precondition("alreadyExists", what, msg, r.status))
}

fn with_reviewers(mut pr: HostedPullRequest, reviewers: &[String]) -> HostedPullRequest {
    pr.reviewers = reviewers
        .iter()
        .map(|login| HostedUser {
            login: login.clone(),
            name: None,
            avatar_url: None,
        })
        .collect();
    pr.review_state = HostedReviewState::ReviewRequired;
    pr
}

/// One Gitea / Forgejo connection (TS `GiteaProvider`).
pub struct GiteaProvider {
    id: String,
    host: String,
    extra_host: Option<String>,
    /// The web root, or `https://<host>` when the configuration is invalid.
    web: String,
    client: GiteaClient,
}

impl std::fmt::Debug for GiteaProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GiteaProvider")
            .field("id", &self.id)
            .field("host", &self.host)
            .field("web", &self.web)
            .finish_non_exhaustive()
    }
}

impl GiteaProvider {
    /// A connection for `ctx`. An invalid host or base URL is not refused here: every call then
    /// fails with that `InvalidArgument` without touching the network.
    pub fn new(ctx: ProviderContext, opts: GiteaProviderOptions) -> Self {
        let host = normalize_host(&ctx.host);
        let endpoints = resolve_endpoints(&ctx.host, ctx.base_url.as_deref());
        let extra_host = endpoints
            .as_ref()
            .ok()
            .and_then(|e| Url::parse(&e.web).ok())
            .and_then(|u| {
                let h = u.host_str()?.to_owned();
                Some(match u.port() {
                    Some(port) => format!("{h}:{port}"),
                    None => h,
                })
            })
            .map(|h| normalize_host(&h));
        let web = endpoints
            .as_ref()
            .map_or_else(|_| format!("https://{host}"), |e| e.web.clone());
        let client = GiteaClient::new(ClientDeps {
            http: ctx.http,
            clock: ctx.clock,
            endpoints,
            token: ctx.token,
            retry: opts.retry,
        });
        Self {
            id: opts.id.unwrap_or_else(|| "gitea".to_owned()),
            host,
            extra_host,
            web,
            client,
        }
    }

    // -----------------------------------------------------------------------------------------
    // Plumbing
    // -----------------------------------------------------------------------------------------

    fn map_ctx<'a>(&'a self, what: &'a str) -> MapContext<'a> {
        MapContext {
            host: &self.host,
            web: &self.web,
            what,
        }
    }

    /// Performs the request and parses the JSON body.
    async fn json(&self, req: &ApiRequest, opts: &CallOptions) -> Result<(Value, ApiReply)> {
        let reply = self.client.call(req, opts).await?;
        let json = GiteaClient::json(&reply, req.what)?;
        Ok((json, reply))
    }

    fn items<'v>(json: &'v Value, what: &str) -> Result<&'v [Value]> {
        if let Some(list) = json.as_array() {
            return Ok(list);
        }
        // `/repos/search` wraps its list: `{ ok: true, data: [...] }`.
        if let Some(list) = json.get("data").and_then(Value::as_array)
            && json.is_object()
        {
            return Ok(list);
        }
        Err(bad_payload(what, "expected a list"))
    }

    /// One page of a list endpoint. `filter` runs on the mapped items of the page (server-side
    /// filters Gitea lacks); the cursor is the next page number.
    async fn page<T, M, F>(
        &self,
        mut req: ApiRequest,
        page: &HostedPageQuery,
        map: M,
        filter: F,
        opts: &CallOptions,
    ) -> Result<HostedPage<T>>
    where
        M: Fn(&Value) -> Result<Option<T>>,
        F: Fn(&T) -> bool,
    {
        let cursor = parse_cursor(page.cursor.as_deref())?;
        let limit = clamp_per_page(page.per_page);
        req.query.push(("page", cursor.to_string()));
        req.query.push(("limit", limit.to_string()));
        let (json, reply) = self.json(&req, opts).await?;
        let raw = Self::items(&json, req.what)?;
        let mut items = Vec::new();
        for r in raw {
            if let Some(item) = map(r)?
                && filter(&item)
            {
                items.push(item);
            }
        }
        let mut next = reply.next_page.map(u64::from);
        if next.is_none()
            && let Some(total) = reply.total
            && !raw.is_empty()
            && u64::from(cursor) * u64::try_from(raw.len()).unwrap_or(u64::MAX) < total
        {
            next = Some(u64::from(cursor) + 1);
        }
        Ok(HostedPage {
            items,
            next_cursor: next.map(|n| n.to_string()),
        })
    }

    // -----------------------------------------------------------------------------------------
    // Users and repositories
    // -----------------------------------------------------------------------------------------

    async fn fetch_current_user(&self, opts: &CallOptions) -> Result<HostedUser> {
        let what = "reading the current user";
        let (json, _) = self
            .json(&ApiRequest::get("/user", what).auth(), opts)
            .await?;
        map_current_user(&json, self.map_ctx(what))
    }

    async fn list_repos(
        &self,
        query: &HostedRepoQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let what = "listing repositories";
        let ctx = self.map_ctx(what);
        let map = |raw: &Value| map_repo(raw, ctx).map(Some);
        let search = query.search.as_deref().map(trim_js);
        let needle = search.filter(|s| !s.is_empty()).map(str::to_lowercase);
        let owner = match &query.owner {
            Some(o) => Some(check_owner(o)?),
            None => None,
        };
        let needle_ref = needle.as_deref();
        let matches_needle = |r: &HostedRepo| {
            needle_ref.is_none_or(|n| {
                r.id.name.to_lowercase().contains(n) || r.description.to_lowercase().contains(n)
            })
        };

        if let Some(owner) = owner {
            let org = self
                .page(
                    ApiRequest::get(format!("/orgs/{}/repos", encode_uri_component(owner)), what),
                    &query.page,
                    map,
                    matches_needle,
                    opts,
                )
                .await;
            match org {
                Err(e) if e.code() == ErrorCode::NotFound => {}
                other => return other,
            }
            return self
                .page(
                    ApiRequest::get(
                        format!("/users/{}/repos", encode_uri_component(owner)),
                        what,
                    ),
                    &query.page,
                    map,
                    matches_needle,
                    opts,
                )
                .await;
        }
        if query.affiliation == Some(HostedAffiliation::Mine) {
            let me = self.fetch_current_user(opts).await?;
            let login = me.login;
            return self
                .page(
                    ApiRequest::get("/user/repos", what).auth(),
                    &query.page,
                    map,
                    |r: &HostedRepo| same(&r.id.owner, &login) && matches_needle(r),
                    opts,
                )
                .await;
        }
        if needle.is_some() {
            let q = search.unwrap_or_default().to_owned();
            return self
                .page(
                    ApiRequest::get("/repos/search", what).query(vec![
                        ("q", q),
                        ("sort", "updated".to_owned()),
                        ("order", "desc".to_owned()),
                    ]),
                    &query.page,
                    map,
                    |_: &HostedRepo| true,
                    opts,
                )
                .await;
        }
        self.page(
            ApiRequest::get("/user/repos", what).auth(),
            &query.page,
            map,
            |_: &HostedRepo| true,
            opts,
        )
        .await
    }

    async fn fetch_repo(&self, id: &HostedRepoId, opts: &CallOptions) -> Result<HostedRepo> {
        let what = "reading a repository";
        let p = repo_path(id)?;
        let (json, _) = self
            .json(&ApiRequest::get(format!("/repos/{p}"), what), opts)
            .await?;
        map_repo(&json, self.map_ctx(what))
    }

    async fn list_forks(
        &self,
        repo: &HostedRepoId,
        page: &HostedPageQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedRepo>> {
        let what = "listing forks";
        let p = repo_path(repo)?;
        let ctx = self.map_ctx(what);
        self.page(
            ApiRequest::get(format!("/repos/{p}/forks"), what),
            page,
            |raw: &Value| map_repo(raw, ctx).map(Some),
            |_: &HostedRepo| true,
            opts,
        )
        .await
    }

    async fn create_fork(
        &self,
        repo: &HostedRepoId,
        spec: &HostedForkSpec,
        opts: &CallOptions,
    ) -> Result<HostedRepo> {
        let what = "forking a repository";
        let p = repo_path(repo)?;
        let mut body = Map::new();
        if let Some(owner) = &spec.owner {
            body.insert("organization".to_owned(), json!(check_owner(owner)?));
        }
        if let Some(name) = &spec.name {
            repo_path(&HostedRepoId {
                host: repo.host.clone(),
                owner: "x".to_owned(),
                name: name.clone(),
            })?;
            body.insert("name".to_owned(), json!(name));
        }
        let req = ApiRequest::new(HttpMethod::Post, format!("/repos/{p}/forks"), what)
            .json(Value::Object(body))
            .auth()
            .map_error(already_exists(what));
        let (json, _) = self.json(&req, opts).await?;
        map_repo(&json, self.map_ctx(what))
    }

    async fn create_repository(
        &self,
        spec: &HostedRepoSpec,
        opts: &CallOptions,
    ) -> Result<HostedRepo> {
        let what = "creating a repository";
        repo_path(&HostedRepoId {
            host: self.host.clone(),
            owner: "x".to_owned(),
            name: spec.name.clone(),
        })?;
        let owner = match &spec.owner {
            Some(o) => Some(check_owner(o)?),
            None => None,
        };
        let mut body = json!({
            "name": spec.name,
            "description": spec.description.clone().unwrap_or_default(),
            "private": spec.private,
            "auto_init": spec.initialize,
        });
        if spec.initialize {
            body["readme"] = json!("Default");
        }
        let send = |path: String| {
            ApiRequest::new(HttpMethod::Post, path, what)
                .json(body.clone())
                .auth()
                .map_error(already_exists(what))
        };
        let res = match owner {
            None => self.json(&send("/user/repos".to_owned()), opts).await,
            Some(owner) => {
                let res = self
                    .json(
                        &send(format!("/orgs/{}/repos", encode_uri_component(owner))),
                        opts,
                    )
                    .await;
                match res {
                    Err(e) if e.code() == ErrorCode::NotFound => {
                        // `owner` may be the user's own namespace, which has no organisation
                        // endpoint.
                        let me = self.fetch_current_user(opts).await?;
                        if same(&me.login, owner) {
                            self.json(&send("/user/repos".to_owned()), opts).await
                        } else {
                            Err(e)
                        }
                    }
                    other => other,
                }
            }
        };
        let (json, _) = res?;
        map_repo(&json, self.map_ctx(what))
    }

    // -----------------------------------------------------------------------------------------
    // Labels
    // -----------------------------------------------------------------------------------------

    async fn list_labels(&self, path: &str, opts: &CallOptions) -> Result<Vec<(String, Number)>> {
        let what = "listing labels";
        let mut out: Vec<(String, Number)> = Vec::new();
        for page in 1..=MAX_LABEL_PAGES {
            let req = ApiRequest::get(path, what)
                .query(vec![("page", page.to_string()), ("limit", "50".to_owned())]);
            let (json, reply) = self.json(&req, opts).await?;
            for l in Self::items(&json, what)? {
                if let Some(name) = l.get("name").and_then(Value::as_str)
                    && let Some(Value::Number(id)) = l.get("id")
                    && l.is_object()
                    && !out.iter().any(|(k, _)| k == name)
                {
                    out.push((name.to_owned(), id.clone()));
                }
            }
            if reply.next_page.is_none() {
                break;
            }
        }
        Ok(out)
    }

    /// Label names to the ids Gitea wants; an unknown name is `InvalidArgument`.
    async fn label_ids(
        &self,
        repo: &HostedRepoId,
        repo_p: &str,
        names: &[String],
        opts: &CallOptions,
    ) -> Result<Vec<Number>> {
        let mut unique: Vec<&str> = Vec::new();
        for n in names {
            if !unique.contains(&n.as_str()) {
                unique.push(n);
            }
        }
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        for n in &unique {
            if trim_js(n).is_empty() || utf16_len(n) > 255 {
                return Err(invalid("gitea.label", "Invalid label name."));
            }
        }
        let mut known = self
            .list_labels(&format!("/repos/{repo_p}/labels"), opts)
            .await?;
        let find = |known: &[(String, Number)], name: &str| -> Option<Number> {
            known
                .iter()
                .find(|(k, _)| k == name)
                .or_else(|| known.iter().find(|(k, _)| same(k, name)))
                .map(|(_, v)| v.clone())
        };
        if unique.iter().any(|n| find(&known, n).is_none()) {
            // Organisation labels apply to every repository of the organisation.
            let org = self
                .list_labels(
                    &format!("/orgs/{}/labels", encode_uri_component(&repo.owner)),
                    opts,
                )
                .await;
            match org {
                Ok(org) => {
                    // TS `new Map([...org, ...known])`: organisation order, repository values.
                    let mut merged = org;
                    for (k, v) in known {
                        if let Some(slot) = merged.iter_mut().find(|(mk, _)| *mk == k) {
                            slot.1 = v;
                        } else {
                            merged.push((k, v));
                        }
                    }
                    known = merged;
                }
                Err(e) if is_abort(e.code()) || e.code() == ErrorCode::Io => return Err(e),
                Err(_) => {}
            }
        }
        let mut ids: Vec<Number> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        for n in unique {
            match find(&known, n) {
                None => missing.push(n.to_owned()),
                Some(id) if !ids.contains(&id) => ids.push(id),
                Some(_) => {}
            }
        }
        if !missing.is_empty() {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "gitea.unknownLabel",
                    "The repository has no label named {labels}.",
                )
                .with_param("labels", missing.join(", ")),
            )
            .with_detail("labels", missing));
        }
        Ok(ids)
    }

    // -----------------------------------------------------------------------------------------
    // Pull requests
    // -----------------------------------------------------------------------------------------

    async fn list_pulls(
        &self,
        repo: &HostedRepoId,
        query: &HostedPrQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedPullRequest>> {
        let what = "listing pull requests";
        opts.cancel.check()?;
        let p = repo_path(repo)?;
        let state = query.state.unwrap_or(HostedPrStateFilter::Open);
        for (k, v) in [
            ("author", &query.author),
            ("assignee", &query.assignee),
            ("reviewer", &query.reviewer),
        ] {
            if let Some(v) = v {
                check_login(v, k)?;
            }
        }
        let mut head_owner: Option<&str> = None;
        let mut head_branch: Option<&str> = None;
        if let Some(head) = &query.head {
            if let Some((owner, branch)) = head.split_once(':') {
                check_owner(owner)?;
                head_owner = Some(owner);
                head_branch = Some(branch);
            } else {
                head_branch = Some(head);
            }
            check_branch(head_branch.unwrap_or_default())?;
        }
        if let Some(base) = &query.base {
            check_ref(base)?;
        }
        let needle = query
            .search
            .as_deref()
            .map(|s| trim_js(s).to_lowercase())
            .filter(|s| !s.is_empty());
        let ctx = self.map_ctx(what);
        let mut q = vec![
            (
                "state",
                match state {
                    HostedPrStateFilter::Open => "open",
                    HostedPrStateFilter::All => "all",
                    HostedPrStateFilter::Closed | HostedPrStateFilter::Merged => "closed",
                }
                .to_owned(),
            ),
            ("sort", "recentupdate".to_owned()),
        ];
        if let Some(author) = &query.author {
            q.push(("poster", author.clone()));
        }
        let filter = |pr: &HostedPullRequest| {
            if state == HostedPrStateFilter::Closed && pr.state == HostedPrState::Merged {
                return false;
            }
            if state == HostedPrStateFilter::Merged && pr.state != HostedPrState::Merged {
                return false;
            }
            if let Some(author) = &query.author
                && !same(&pr.author.login, author)
            {
                return false;
            }
            if let Some(assignee) = &query.assignee
                && !pr.assignees.iter().any(|a| same(&a.login, assignee))
            {
                return false;
            }
            if let Some(reviewer) = &query.reviewer
                && !pr.reviewers.iter().any(|a| same(&a.login, reviewer))
            {
                return false;
            }
            if let Some(branch) = head_branch {
                if pr.head.ref_name != branch {
                    return false;
                }
                if let Some(owner) = head_owner
                    && !pr.head.repo.as_ref().is_some_and(|r| same(&r.owner, owner))
                {
                    return false;
                }
            }
            if let Some(base) = &query.base
                && pr.base.ref_name != *base
            {
                return false;
            }
            if let Some(needle) = &needle
                && !pr.title.to_lowercase().contains(needle.as_str())
                && !pr.body.to_lowercase().contains(needle.as_str())
            {
                return false;
            }
            true
        };
        self.page(
            ApiRequest::get(format!("/repos/{p}/pulls"), what).query(q),
            &query.page,
            |raw: &Value| map_pull(raw, ctx, None).map(Some),
            filter,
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
        let what = "reading a pull request";
        let p = repo_path(repo)?;
        check_number(number)?;
        let (json, _) = self
            .json(
                &ApiRequest::get(format!("/repos/{p}/pulls/{number}"), what),
                opts,
            )
            .await?;
        let pr = map_pull(&json, self.map_ctx(what), None)?;
        if pr.state != HostedPrState::Open {
            return Ok(pr);
        }
        // The review state needs the review list; failing to read it must not hide the pull
        // request.
        let reviews = self
            .json(
                &ApiRequest::get(
                    format!("/repos/{p}/pulls/{number}/reviews"),
                    "reading pull request reviews",
                )
                .query(vec![("limit", "50".to_owned())]),
                opts,
            )
            .await;
        match reviews {
            Err(e) if is_abort(e.code()) => Err(e),
            Err(e) => {
                tracing::debug!(code = e.code().as_str(), "gitea.reviewsUnavailable");
                Ok(pr)
            }
            Ok((json, _)) => {
                let list = json.as_array().map_or(&[][..], Vec::as_slice);
                let review_state = aggregate_reviews(list, pr.reviewers.len());
                Ok(HostedPullRequest { review_state, ..pr })
            }
        }
    }

    async fn create_pull(
        &self,
        repo: &HostedRepoId,
        spec: &HostedPrSpec,
        opts: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let what = "creating a pull request";
        let p = repo_path(repo)?;
        if trim_js(&spec.title).is_empty() {
            return Err(invalid("gitea.pr.title", "The pull request needs a title."));
        }
        check_branch(&spec.head.branch)?;
        check_ref(&spec.base)?;
        for l in spec.reviewers.iter().chain(&spec.assignees) {
            check_login(l, "user")?;
        }
        let mut head = spec.head.branch.clone();
        if let Some(head_repo) = &spec.head.repo {
            repo_path(head_repo)?;
            if !(same(&head_repo.owner, &repo.owner) && same(&head_repo.name, &repo.name)) {
                head = format!("{}:{}", head_repo.owner, spec.head.branch);
            }
        }
        let labels = self.label_ids(repo, &p, &spec.labels, opts).await?;

        let mut body = json!({
            "title": if spec.draft { add_wip(&spec.title) } else { spec.title.clone() },
            "body": spec.body,
            "head": head,
            "base": spec.base,
        });
        if !spec.assignees.is_empty() {
            body["assignees"] = json!(spec.assignees);
        }
        if !labels.is_empty() {
            body["labels"] = json!(labels);
        }
        let req = ApiRequest::new(HttpMethod::Post, format!("/repos/{p}/pulls"), what)
            .json(body)
            .auth()
            .map_error(already_exists(what));
        let (created, _) = self.json(&req, opts).await?;
        let pr = map_pull(&created, self.map_ctx(what), None)?;
        if spec.reviewers.is_empty() {
            return Ok(pr);
        }

        let request = ApiRequest::new(
            HttpMethod::Post,
            format!("/repos/{p}/pulls/{}/requested_reviewers", pr.number),
            "requesting reviewers",
        )
        .json(json!({ "reviewers": spec.reviewers }))
        .auth();
        if let Err(e) = self.json(&request, opts).await {
            self.rollback_pull(&p, pr.number).await;
            return Err(e);
        }
        // The pull request exists either way: a failed read-back only costs the refreshed
        // fields.
        match self.get_pull(repo, pr.number, opts).await {
            Ok(fresh) => Ok(fresh),
            Err(_) => Ok(with_reviewers(pr, &spec.reviewers)),
        }
    }

    /// Closes a pull request this adapter just opened (best effort, never cancelled).
    async fn rollback_pull(&self, repo_p: &str, number: u64) {
        let req = ApiRequest::new(
            HttpMethod::Patch,
            format!("/repos/{repo_p}/pulls/{number}"),
            "closing a pull request after a failed step",
        )
        .json(json!({ "state": "closed" }))
        .auth();
        if let Err(e) = self.json(&req, &rollback_options()).await {
            tracing::warn!(number, code = e.code().as_str(), "gitea.rollbackFailed");
        }
    }

    async fn merge_pull(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedMergeSpec,
        opts: &CallOptions,
    ) -> Result<HostedMergeResult> {
        let what = "merging a pull request";
        let p = repo_path(repo)?;
        check_number(number)?;
        let expected = spec
            .expected_head_sha
            .as_deref()
            .map(|s| trim_js(s).to_lowercase());
        if let Some(e) = &expected
            && !((7..=64).contains(&e.len())
                && e.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        {
            return Err(invalid(
                "gitea.merge.sha",
                "The expected head commit is not a valid object id.",
            ));
        }
        // Gitea compares `head_commit_id` exactly, so the full head of the read-back is sent.
        let mut head_commit: Option<String> = None;
        if let Some(expected) = &expected {
            let current = self.get_pull(repo, number, opts).await?;
            let head = current.head.sha.to_lowercase();
            if current.state != HostedPrState::Open {
                let (reason, text) = if current.state == HostedPrState::Merged {
                    ("alreadyMerged", "The pull request is merged.")
                } else {
                    ("closed", "The pull request is closed.")
                };
                return Err(precondition(reason, what, &ApiMessage::text(text), 409));
            }
            if head.is_empty() || !head.starts_with(expected.as_str()) {
                return Err(precondition(
                    "headChanged",
                    what,
                    &ApiMessage::text("The head of the pull request changed."),
                    409,
                ));
            }
            head_commit = Some(head);
        }
        let mut body = json!({
            "Do": match spec.method {
                HostedMergeMethod::Merge => "merge",
                HostedMergeMethod::Squash => "squash",
                HostedMergeMethod::Rebase => "rebase",
            },
        });
        if let Some(title) = &spec.title {
            body["MergeTitleField"] = json!(title);
        }
        if let Some(message) = &spec.message {
            body["MergeMessageField"] = json!(message);
        }
        if spec.delete_branch == Some(true) {
            body["delete_branch_after_merge"] = json!(true);
        }
        if let Some(head) = head_commit {
            body["head_commit_id"] = json!(head);
        }
        let req = ApiRequest::new(
            HttpMethod::Post,
            format!("/repos/{p}/pulls/{number}/merge"),
            what,
        )
        .json(body)
        .auth()
        .map_error(move |r, msg| match r.status {
            405 => Some(precondition(
                if says_draft(&msg.message) {
                    "draft"
                } else {
                    "notMergeable"
                },
                what,
                msg,
                r.status,
            )),
            409 => Some(precondition(
                if says_head_changed(&msg.message) {
                    "headChanged"
                } else {
                    "conflict"
                },
                what,
                msg,
                r.status,
            )),
            _ => None,
        });
        self.client.call(&req, opts).await?;
        // The merge answers with an empty body; the merge commit is read back (best effort).
        let after = self
            .json(
                &ApiRequest::get(
                    format!("/repos/{p}/pulls/{number}"),
                    "reading the merged pull request",
                ),
                opts,
            )
            .await;
        let sha = after.ok().and_then(|(json, _)| {
            json.get("merge_commit_sha")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });
        Ok(HostedMergeResult { merged: true, sha })
    }

    async fn review_pull(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedReviewSpec,
        opts: &CallOptions,
    ) -> Result<HostedReview> {
        let what = "submitting a review";
        let p = repo_path(repo)?;
        check_number(number)?;
        if spec.event == HostedReviewEvent::Comment
            && trim_js(&spec.body).is_empty()
            && spec.comments.is_empty()
        {
            return Err(invalid(
                "gitea.review.empty",
                "A comment review needs a body or line comments.",
            ));
        }
        let mut comments = Vec::new();
        for c in &spec.comments {
            if c.path.is_empty() || c.path.contains('\0') || c.line < 1 {
                return Err(invalid(
                    "gitea.review.comment",
                    "Invalid review comment position.",
                ));
            }
            let body = match &c.suggestion {
                None => c.body.clone(),
                Some(s) => format!("{}\n\n```suggestion\n{s}\n```", c.body),
            };
            let mut comment = json!({ "path": c.path, "body": body });
            match c.side {
                HostedDiffSide::Left => comment["old_position"] = json!(c.line),
                HostedDiffSide::Right => comment["new_position"] = json!(c.line),
            }
            comments.push(comment);
        }
        let event = match spec.event {
            HostedReviewEvent::Approve => "APPROVED",
            HostedReviewEvent::RequestChanges => "REQUEST_CHANGES",
            HostedReviewEvent::Comment => "COMMENT",
        };
        let mut body = json!({ "event": event, "body": spec.body });
        if !comments.is_empty() {
            body["comments"] = Value::Array(comments);
        }
        let req = ApiRequest::new(
            HttpMethod::Post,
            format!("/repos/{p}/pulls/{number}/reviews"),
            what,
        )
        .json(body)
        .auth();
        let (json, _) = self.json(&req, opts).await?;
        map_review(&json, self.map_ctx(what), spec.event)
    }

    async fn diff_pull(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<String> {
        let what = "reading a pull request diff";
        let p = repo_path(repo)?;
        check_number(number)?;
        let req = ApiRequest::get(format!("/repos/{p}/pulls/{number}.diff"), what)
            .accept("text/plain")
            .max_bytes(MAX_DIFF_BYTES);
        let reply = self.client.call(&req, opts).await?;
        Ok(text_of(&reply.body))
    }

    // -----------------------------------------------------------------------------------------
    // Issues
    // -----------------------------------------------------------------------------------------

    async fn list_issues(
        &self,
        repo: &HostedRepoId,
        query: &HostedIssueQuery,
        opts: &CallOptions,
    ) -> Result<HostedPage<HostedIssue>> {
        let what = "listing issues";
        opts.cancel.check()?;
        let p = repo_path(repo)?;
        for (k, v) in [("assignee", &query.assignee), ("author", &query.author)] {
            if let Some(v) = v {
                check_login(v, k)?;
            }
        }
        for l in &query.labels {
            if trim_js(l).is_empty() || l.contains(',') || utf16_len(l) > 255 {
                return Err(invalid("gitea.label", "Invalid label name."));
            }
        }
        let ctx = self.map_ctx(what);
        let search = query
            .search
            .as_deref()
            .map(trim_js)
            .filter(|s| !s.is_empty());
        let mut q = vec![
            ("type", "issues".to_owned()),
            (
                "state",
                match query.state.unwrap_or(HostedIssueStateFilter::Open) {
                    HostedIssueStateFilter::Open => "open",
                    HostedIssueStateFilter::Closed => "closed",
                    HostedIssueStateFilter::All => "all",
                }
                .to_owned(),
            ),
        ];
        if !query.labels.is_empty() {
            q.push(("labels", query.labels.join(",")));
        }
        if let Some(search) = search {
            q.push(("q", search.to_owned()));
        }
        if let Some(author) = &query.author {
            q.push(("created_by", author.clone()));
        }
        if let Some(assignee) = &query.assignee {
            q.push(("assigned_by", assignee.clone()));
        }
        self.page(
            ApiRequest::get(format!("/repos/{p}/issues"), what).query(q),
            &query.page,
            |raw: &Value| map_issue(raw, ctx),
            |_: &HostedIssue| true,
            opts,
        )
        .await
    }

    async fn get_issue(
        &self,
        repo: &HostedRepoId,
        number: u64,
        opts: &CallOptions,
    ) -> Result<HostedIssue> {
        let what = "reading an issue";
        let p = repo_path(repo)?;
        check_number(number)?;
        let (json, _) = self
            .json(
                &ApiRequest::get(format!("/repos/{p}/issues/{number}"), what),
                opts,
            )
            .await?;
        map_issue(&json, self.map_ctx(what))?.ok_or_else(|| not_an_issue(number, what))
    }

    async fn create_issue(
        &self,
        repo: &HostedRepoId,
        spec: &HostedIssueSpec,
        opts: &CallOptions,
    ) -> Result<HostedIssue> {
        let what = "creating an issue";
        let p = repo_path(repo)?;
        if trim_js(&spec.title).is_empty() {
            return Err(invalid("gitea.issue.title", "The issue needs a title."));
        }
        for a in &spec.assignees {
            check_login(a, "assignee")?;
        }
        let labels = self.label_ids(repo, &p, &spec.labels, opts).await?;
        let mut body = json!({ "title": spec.title, "body": spec.body });
        if !labels.is_empty() {
            body["labels"] = json!(labels);
        }
        if !spec.assignees.is_empty() {
            body["assignees"] = json!(spec.assignees);
        }
        let req = ApiRequest::new(HttpMethod::Post, format!("/repos/{p}/issues"), what)
            .json(body)
            .auth();
        let (json, _) = self.json(&req, opts).await?;
        map_issue(&json, self.map_ctx(what))?
            .ok_or_else(|| bad_payload(what, "created a pull request"))
    }

    async fn update_issue(
        &self,
        repo: &HostedRepoId,
        number: u64,
        patch: &HostedIssuePatch,
        opts: &CallOptions,
    ) -> Result<HostedIssue> {
        let what = "updating an issue";
        let p = repo_path(repo)?;
        check_number(number)?;
        if patch
            .title
            .as_deref()
            .is_some_and(|t| trim_js(t).is_empty())
        {
            return Err(invalid("gitea.issue.title", "The issue needs a title."));
        }
        for a in patch.assignees.iter().flatten() {
            check_login(a, "assignee")?;
        }
        let mut fields = Map::new();
        if let Some(title) = &patch.title {
            fields.insert("title".to_owned(), json!(title));
        }
        if let Some(body) = &patch.body {
            fields.insert("body".to_owned(), json!(body));
        }
        if let Some(state) = patch.state {
            fields.insert("state".to_owned(), json!(issue_state(state)));
        }
        if let Some(assignees) = &patch.assignees {
            fields.insert("assignees".to_owned(), json!(assignees));
        }
        let has_fields = !fields.is_empty();

        if !has_fields && patch.labels.is_none() {
            return self.get_issue(repo, number, opts).await;
        }

        // Resolve every input before the first write, so a bad label changes nothing.
        let label_ids = match &patch.labels {
            Some(names) => Some(self.label_ids(repo, &p, names, opts).await?),
            None => None,
        };
        // The previous values make a rollback possible when the second write fails.
        let previous = if has_fields && label_ids.is_some() {
            Some(self.get_issue(repo, number, opts).await?)
        } else {
            None
        };

        let mut result: Option<HostedIssue> = None;
        if has_fields {
            let req = ApiRequest::new(
                HttpMethod::Patch,
                format!("/repos/{p}/issues/{number}"),
                what,
            )
            .json(Value::Object(fields))
            .auth();
            let (json, _) = self.json(&req, opts).await?;
            result = Some(
                map_issue(&json, self.map_ctx(what))?.ok_or_else(|| not_an_issue(number, what))?,
            );
        }
        let Some(label_ids) = label_ids else {
            return match result {
                Some(issue) => Ok(issue),
                None => self.get_issue(repo, number, opts).await,
            };
        };

        let put = ApiRequest::new(
            HttpMethod::Put,
            format!("/repos/{p}/issues/{number}/labels"),
            "replacing issue labels",
        )
        .json(json!({ "labels": label_ids }))
        .auth();
        if let Err(e) = self.json(&put, opts).await {
            if let Some(previous) = &previous {
                self.rollback_issue(&p, number, previous, patch).await;
            }
            return Err(e);
        }
        self.get_issue(repo, number, opts).await
    }

    /// Restores the fields a failed `update` changed (best effort, never cancelled).
    async fn rollback_issue(
        &self,
        repo_p: &str,
        number: u64,
        previous: &HostedIssue,
        patch: &HostedIssuePatch,
    ) {
        let mut back = Map::new();
        if patch.title.is_some() {
            back.insert("title".to_owned(), json!(previous.title));
        }
        if patch.body.is_some() {
            back.insert("body".to_owned(), json!(previous.body));
        }
        if patch.state.is_some() {
            back.insert("state".to_owned(), json!(issue_state(previous.state)));
        }
        if patch.assignees.is_some() {
            let logins: Vec<&str> = previous
                .assignees
                .iter()
                .map(|a| a.login.as_str())
                .collect();
            back.insert("assignees".to_owned(), json!(logins));
        }
        let req = ApiRequest::new(
            HttpMethod::Patch,
            format!("/repos/{repo_p}/issues/{number}"),
            "restoring an issue after a failed step",
        )
        .json(Value::Object(back))
        .auth();
        if let Err(e) = self.json(&req, &rollback_options()).await {
            tracing::warn!(number, code = e.code().as_str(), "gitea.rollbackFailed");
        }
    }

    // -----------------------------------------------------------------------------------------
    // CI, templates, keys
    // -----------------------------------------------------------------------------------------

    async fn fetch_ci_status(
        &self,
        repo: &HostedRepoId,
        reference: &str,
        opts: &CallOptions,
    ) -> Result<HostedCiStatus> {
        let what = "reading the CI status";
        let p = repo_path(repo)?;
        check_ref(reference)?;
        let req = ApiRequest::get(
            format!("/repos/{p}/commits/{}/status", encode_path(reference)),
            what,
        )
        .query(vec![("limit", "50".to_owned())]);
        let (json, _) = self.json(&req, opts).await?;
        map_ci_status(&json, self.map_ctx(what), &format!("{}/{p}", self.web))
    }

    /// The entries of a directory of the default branch; a missing directory has none.
    async fn template_entries(
        &self,
        repo_p: &str,
        dir: &str,
        opts: &CallOptions,
    ) -> Result<Vec<Map<String, Value>>> {
        let path = if dir.is_empty() {
            format!("/repos/{repo_p}/contents")
        } else {
            format!("/repos/{repo_p}/contents/{}", encode_path(dir))
        };
        match self
            .json(
                &ApiRequest::get(path, "reading pull request templates"),
                opts,
            )
            .await
        {
            Err(e) if e.code() == ErrorCode::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
            Ok((json, _)) => Ok(json
                .as_array()
                .map(|list| list.iter().filter_map(Value::as_object).cloned().collect())
                .unwrap_or_default()),
        }
    }

    /// The text of a file; a missing file is `None`.
    async fn template_text(
        &self,
        repo_p: &str,
        path: &str,
        opts: &CallOptions,
    ) -> Result<Option<String>> {
        let req = ApiRequest::get(
            format!("/repos/{repo_p}/raw/{}", encode_path(path)),
            "reading pull request templates",
        )
        .accept("text/plain")
        .max_bytes(MAX_TEMPLATE_BYTES);
        match self.client.call(&req, opts).await {
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
            Ok(reply) => Ok(Some(text_of(&reply.body))),
        }
    }

    async fn fetch_templates(
        &self,
        repo: &HostedRepoId,
        opts: &CallOptions,
    ) -> Result<Vec<HostedPrTemplate>> {
        let p = repo_path(repo)?;
        let mut out: Vec<HostedPrTemplate> = Vec::new();
        let mut have_default = false;
        let text = |o: &Map<String, Value>, key: &str| -> Option<String> {
            o.get(key).and_then(Value::as_str).map(str::to_owned)
        };
        for dir in TEMPLATE_DIRS {
            if out.len() >= MAX_TEMPLATES {
                break;
            }
            for e in self.template_entries(&p, dir, opts).await? {
                let name = text(&e, "name").unwrap_or_default();
                let path = text(&e, "path").unwrap_or_else(|| name.clone());
                if name.is_empty() || path.contains("..") {
                    continue;
                }
                let kind = e.get("type").and_then(Value::as_str);
                if kind == Some("file") && is_template_file(&name) {
                    if have_default {
                        continue;
                    }
                    let Some(body) = self.template_text(&p, &path, opts).await? else {
                        continue;
                    };
                    have_default = true;
                    out.push(map_template("default", body));
                } else if kind == Some("dir") && name.eq_ignore_ascii_case("pull_request_template")
                {
                    for f in self.template_entries(&p, &path, opts).await? {
                        let fname = text(&f, "name").unwrap_or_default();
                        let fpath = text(&f, "path").unwrap_or_default();
                        if f.get("type").and_then(Value::as_str) != Some("file")
                            || !is_template_in_dir(&fname)
                            || fpath.is_empty()
                            || fpath.contains("..")
                        {
                            continue;
                        }
                        if out.len() >= MAX_TEMPLATES {
                            break;
                        }
                        let body = self.template_text(&p, &fpath, opts).await?;
                        if let Some(body) = body
                            && !out.iter().any(|t| t.name == fname)
                        {
                            out.push(map_template(&fname, body));
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    async fn upload_key(
        &self,
        title: &str,
        public_key: &str,
        opts: &CallOptions,
    ) -> Result<HostedSshKey> {
        let what = "uploading an SSH key";
        if trim_js(title).is_empty()
            || utf16_len(title) > 255
            || title.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}')
        {
            return Err(invalid("gitea.key.title", "Invalid SSH key title."));
        }
        let key = trim_js(public_key);
        if utf16_len(key) > 16_384 || !is_openssh_key(key) {
            return Err(invalid(
                "gitea.key.format",
                "The SSH public key is not in OpenSSH format.",
            ));
        }
        let req = ApiRequest::new(HttpMethod::Post, "/user/keys", what)
            .json(json!({ "title": title, "key": key, "read_only": false }))
            .auth()
            .map_error(move |r, msg| {
                (r.status == 422 && says_exists(&msg.message))
                    .then(|| precondition("alreadyExists", what, msg, r.status))
            });
        let (json, _) = self.json(&req, opts).await?;
        map_ssh_key(&json, self.map_ctx(what))
    }
}

fn issue_state(state: HostedIssueState) -> &'static str {
    match state {
        HostedIssueState::Open => "open",
        HostedIssueState::Closed => "closed",
    }
}

impl HostingProviderPort for GiteaProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn matches(&self, host: &str) -> bool {
        let h = normalize_host(host);
        h == self.host || self.extra_host.as_deref() == Some(h.as_str())
    }

    fn current_user<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>> {
        Box::pin(self.fetch_current_user(opts))
    }

    fn repos<'a>(
        &'a self,
        query: &'a HostedRepoQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.list_repos(query, opts))
    }

    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.fetch_repo(id, opts))
    }

    fn forks(&self) -> &dyn HostingForks {
        self
    }

    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.create_repository(spec, opts))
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
        Box::pin(self.fetch_ci_status(repo, reference, opts))
    }

    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(self.fetch_templates(repo, opts))
    }

    fn upload_ssh_key<'a>(
        &'a self,
        title: &'a str,
        public_key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>> {
        Box::pin(self.upload_key(title, public_key, opts))
    }
}

impl HostingForks for GiteaProvider {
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

impl HostingPullRequests for GiteaProvider {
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
        Box::pin(self.review_pull(repo, number, spec, opts))
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(self.diff_pull(repo, number, opts))
    }
}

impl HostingIssues for GiteaProvider {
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

#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;
