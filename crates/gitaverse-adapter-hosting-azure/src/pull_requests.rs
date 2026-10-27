//! Pull request operations of the Azure DevOps provider, Git REST API 7.1 (port of
//! `pull-requests.ts`).

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::Duration;

use gitaverse_hosting_common::js::{encode_uri_component, utf16_len};
use gitaverse_hosting_common::json::{JsonExt, JsonObject};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{
    HostedDiffSide, HostedMergeMethod, HostedMergeResult, HostedMergeSpec, HostedPage,
    HostedPrQuery, HostedPrSpec, HostedPrStateFilter, HostedPullRequest, HostedRepoId,
    HostedReview, HostedReviewEvent, HostedReviewSpec, HostingPullRequests, HttpMethod,
};
use serde_json::{Map, Value, json};

use crate::api::{
    bad_response, clamp_per_page, decode_skip, encode_skip, invalid, is_guid, not_found,
    precondition, unsupported,
};
use crate::errors::AzureFailure;
use crate::mappers::map_pull_request;
use crate::provider::{AzureProvider, scoped};
use crate::remote_path::{AzureLocation, repo_api_url, repo_web_url};
use crate::transport::AzureRequest;
use crate::unified_diff::{FileChange, FileChangeKind, format_file_diff};
use crate::util::{js_integer, js_number_string, js_trim};

/// Files a pull request diff may contain before it is refused.
pub(crate) const MAX_DIFF_FILES: usize = 500;
/// Per-file content limit; larger files are reported as binary.
pub(crate) const MAX_DIFF_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Total diff size limit (UTF-16 code units, as TS measures `text.length`).
pub(crate) const MAX_DIFF_BYTES: usize = 32 * 1024 * 1024;
const DIFF_CONCURRENCY: usize = 4;

/// Azure vote values.
const VOTE_APPROVE: i64 = 10;
const VOTE_REQUEST_CHANGES: i64 = -5;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn valid_number(n: u64) -> Result<u64> {
    if n > 0 {
        Ok(n)
    } else {
        Err(invalid(
            "hosting.azure.prNumber",
            "A pull request number must be a positive integer.",
        )
        .with_detail("number", n))
    }
}

fn status_filter(state: Option<HostedPrStateFilter>) -> &'static str {
    match state.unwrap_or(HostedPrStateFilter::Open) {
        HostedPrStateFilter::Open => "active",
        HostedPrStateFilter::Closed => "abandoned",
        HostedPrStateFilter::Merged => "completed",
        HostedPrStateFilter::All => "all",
    }
}

fn same_repo(a: &HostedRepoId, b: &AzureLocation) -> bool {
    a.owner.to_lowercase() == format!("{}/{}", b.org, b.project).to_lowercase()
        && a.name.to_lowercase() == b.repo.to_lowercase()
}

fn ref_name(branch: &str) -> String {
    if branch.starts_with("refs/") {
        branch.to_owned()
    } else {
        format!("refs/heads/{branch}")
    }
}

fn pr_url(loc: &AzureLocation, n: u64) -> String {
    format!("{}/pullrequests/{n}", repo_api_url(loc))
}

/// Polls all `futures` concurrently until every one has finished.
async fn join_all<F: Future<Output = ()>>(mut futures: Vec<Pin<Box<F>>>) {
    let mut done = vec![false; futures.len()];
    poll_fn(|cx| {
        let mut pending = false;
        for (future, finished) in futures.iter_mut().zip(done.iter_mut()) {
            if !*finished {
                if future.as_mut().poll(cx).is_ready() {
                    *finished = true;
                } else {
                    pending = true;
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
}

struct PoolState<R> {
    next: usize,
    failure: Option<AppError>,
    results: Vec<Option<R>>,
}

/// Runs `f` over `items` with at most `size` calls in flight, results in input order; stops
/// at the first error (TS `mapPool`).
async fn map_pool<'a, T, R, F, Fut>(
    items: &'a [T],
    size: usize,
    cancel: &CancellationToken,
    f: F,
) -> Result<Vec<R>>
where
    F: Fn(&'a T) -> Fut,
    Fut: Future<Output = Result<R>>,
{
    let state = Mutex::new(PoolState {
        next: 0,
        failure: None,
        results: items.iter().map(|_| None).collect(),
    });
    let worker = || async {
        loop {
            let (index, item) = {
                let mut s = lock(&state);
                if s.failure.is_some() || cancel.is_cancelled() {
                    return;
                }
                let index = s.next;
                s.next += 1;
                match items.get(index) {
                    Some(item) => (index, item),
                    None => return,
                }
            };
            match f(item).await {
                Ok(value) => {
                    if let Some(slot) = lock(&state).results.get_mut(index) {
                        *slot = Some(value);
                    }
                }
                Err(e) => {
                    lock(&state).failure.get_or_insert(e);
                    return;
                }
            }
        }
    };
    let workers: Vec<_> = (0..size.min(items.len()))
        .map(|_| Box::pin(worker()))
        .collect();
    join_all(workers).await;
    let state = state.into_inner().unwrap_or_else(PoisonError::into_inner);
    if let Some(failure) = state.failure {
        return Err(failure);
    }
    // A pool stopped by cancellation has gaps: report the cancellation, not a partial result.
    cancel.check()?;
    state
        .results
        .into_iter()
        .map(|r| r.ok_or_else(|| AppError::internal("a diff worker left a gap")))
        .collect()
}

/// One changed file of the last iteration.
struct DiffEntry {
    path: String,
    old_path: Option<String>,
    kind: FileChangeKind,
}

/// Contents of one side of a changed file.
enum Content {
    Bytes(Vec<u8>),
    Oversize,
}

fn too_large_diff() -> AppError {
    precondition(
        "hosting.azure.tooLarge",
        "tooLarge",
        "The pull request diff is too large.",
    )
    .with_detail("limit", MAX_DIFF_BYTES)
}

/// `/lastMergeSourceCommit|source branch.*(changed|updated)|TF401181/i`.
fn says_head_moved(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    if lower.contains("lastmergesourcecommit") || lower.contains("tf401181") {
        return true;
    }
    lower.find("source branch").is_some_and(|at| {
        let rest = lower.get(at + "source branch".len()..).unwrap_or_default();
        rest.contains("changed") || rest.contains("updated")
    })
}

fn merge_error(f: &AzureFailure) -> Option<AppError> {
    if f.status != 400 && f.status != 409 {
        return None;
    }
    let status = i64::from(f.status);
    Some(if says_head_moved(&f.message) {
        precondition(
            "hosting.azure.headChanged",
            "headChanged",
            "The pull request head moved since it was reviewed.",
        )
        .with_detail("status", status)
    } else {
        AppError::new(
            ErrorCode::PreconditionFailed,
            Message::new(
                "hosting.azure.notMergeable",
                "The pull request cannot be completed: {message}",
            )
            .with_param("message", f.message.clone()),
        )
        .with_detail("reason", "notMergeable")
        .with_detail("status", status)
    })
}

impl AzureProvider {
    async fn fetch_raw(&self, loc: &AzureLocation, n: u64, c: &CallOptions) -> Result<JsonObject> {
        self.api.object(&AzureRequest::get(pr_url(loc, n)), c).await
    }

    async fn fetch_pr(
        &self,
        loc: &AzureLocation,
        n: u64,
        c: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let r = self.fetch_raw(loc, n, c).await?;
        map_pull_request(&r, loc, &self.api.env).ok_or_else(|| bad_response("pull request"))
    }

    async fn list_prs(
        &self,
        repo: &HostedRepoId,
        query: &HostedPrQuery,
        c: &CallOptions,
    ) -> Result<HostedPage<HostedPullRequest>> {
        let loc = self.api.loc(repo)?;
        if query.assignee.is_some() {
            return Err(unsupported(
                "pullRequests.assignee",
                "Azure DevOps pull requests have no assignees; filter by reviewer.",
            ));
        }
        let skip = decode_skip(query.page.cursor.as_deref())?;
        let per_page = clamp_per_page(query.page.per_page) as usize;
        let head = query
            .head
            .as_deref()
            .map(|h| h.rsplit(':').next().unwrap_or(h));
        let guid = |v: &Option<String>| v.as_deref().filter(|x| is_guid(x)).map(str::to_owned);
        let req = AzureRequest::get(format!("{}/pullrequests", repo_api_url(&loc)))
            .query("searchCriteria.status", status_filter(query.state))
            .query_opt("searchCriteria.sourceRefName", head.map(ref_name))
            .query_opt(
                "searchCriteria.targetRefName",
                query.base.as_deref().map(ref_name),
            )
            .query_opt("searchCriteria.creatorId", guid(&query.author))
            .query_opt("searchCriteria.reviewerId", guid(&query.reviewer))
            .query("$top", per_page + 1)
            .query("$skip", skip);
        let r = self.api.object(&req, c).await?;
        let raw = r.objects("value");
        let needle = query
            .search
            .as_deref()
            .map(|s| js_trim(s).to_lowercase())
            .filter(|s| !s.is_empty());
        let local =
            |v: &Option<String>| v.as_deref().filter(|x| !is_guid(x)).map(str::to_lowercase);
        let author = local(&query.author);
        let reviewer = local(&query.reviewer);
        let named = |u: &gitaverse_ports::HostedUser, want: &str| {
            u.login.to_lowercase() == want
                || u.name.as_deref().is_some_and(|n| n.to_lowercase() == want)
        };
        let items = raw
            .iter()
            .take(per_page)
            .filter_map(|j| map_pull_request(j, &loc, &self.api.env))
            .filter(|pr| {
                needle
                    .as_deref()
                    .is_none_or(|n| pr.title.to_lowercase().contains(n))
            })
            .filter(|pr| author.as_deref().is_none_or(|a| named(&pr.author, a)))
            .filter(|pr| {
                reviewer
                    .as_deref()
                    .is_none_or(|w| pr.reviewers.iter().any(|u| named(u, w)))
            })
            .collect();
        Ok(HostedPage {
            items,
            next_cursor: (raw.len() > per_page).then(|| encode_skip(skip + per_page)),
        })
    }

    async fn create_pr(
        &self,
        repo: &HostedRepoId,
        spec: &HostedPrSpec,
        c: &CallOptions,
    ) -> Result<HostedPullRequest> {
        let loc = self.api.loc(repo)?;
        if js_trim(&spec.title).is_empty() {
            return Err(invalid(
                "hosting.azure.title",
                "A pull request needs a title.",
            ));
        }
        if js_trim(&spec.head.branch).is_empty() || js_trim(&spec.base).is_empty() {
            return Err(invalid(
                "hosting.azure.branches",
                "A pull request needs a head and a base branch.",
            ));
        }
        if !spec.assignees.is_empty() {
            return Err(unsupported(
                "pullRequests.assignees",
                "Azure DevOps pull requests have no assignees; add reviewers instead.",
            ));
        }
        let mut reviewers: Vec<String> = Vec::new();
        for login in &spec.reviewers {
            let id = self
                .api
                .identity_id(&loc.collection_url, &loc.org, login, c)
                .await?;
            if !reviewers.contains(&id) {
                reviewers.push(id);
            }
        }
        let mut fork_source: Option<Value> = None;
        if let Some(head_repo) = &spec.head.repo
            && !same_repo(head_repo, &loc)
        {
            let fork_loc = self.api.loc(head_repo)?;
            let fork = self
                .api
                .object(&AzureRequest::get(repo_api_url(&fork_loc)), c)
                .await?;
            let fork_id = fork
                .str("id")
                .ok_or_else(|| bad_response("fork repository"))?;
            fork_source = Some(json!({ "repository": { "id": fork_id } }));
        }
        let mut body = Map::new();
        body.insert("sourceRefName".into(), ref_name(&spec.head.branch).into());
        body.insert("targetRefName".into(), ref_name(&spec.base).into());
        body.insert("title".into(), spec.title.clone().into());
        body.insert("description".into(), spec.body.clone().into());
        body.insert("isDraft".into(), spec.draft.into());
        if !reviewers.is_empty() {
            let list: Vec<Value> = reviewers.iter().map(|id| json!({ "id": id })).collect();
            body.insert("reviewers".into(), list.into());
        }
        if !spec.labels.is_empty() {
            let list: Vec<Value> = spec.labels.iter().map(|n| json!({ "name": n })).collect();
            body.insert("labels".into(), list.into());
        }
        if let Some(fork) = fork_source {
            body.insert("forkSource".into(), fork);
        }
        let req = AzureRequest::new(
            HttpMethod::Post,
            format!("{}/pullrequests", repo_api_url(&loc)),
        )
        .json(Value::Object(body));
        let r = self.api.object(&req, c).await?;
        map_pull_request(&r, &loc, &self.api.env).ok_or_else(|| bad_response("pull request"))
    }

    async fn merge_pr(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedMergeSpec,
        c: &CallOptions,
    ) -> Result<HostedMergeResult> {
        let loc = self.api.loc(repo)?;
        let n = valid_number(number)?;
        let cur = self.fetch_raw(&loc, n, c).await?;
        let status = cur.str("status");
        if status != Some("active") {
            return Err(precondition(
                "hosting.azure.notOpen",
                "notOpen",
                "The pull request is not open.",
            )
            .with_detail("state", status.unwrap_or("unknown")));
        }
        if cur.get("isDraft") == Some(&Value::Bool(true)) {
            return Err(precondition(
                "hosting.azure.draft",
                "draft",
                "A draft pull request cannot be merged.",
            ));
        }
        let head = cur
            .obj("lastMergeSourceCommit")
            .and_then(|o| o.str("commitId"))
            .ok_or_else(|| bad_response("pull request head"))?
            .to_owned();
        let head_lower = head.to_lowercase();
        if let Some(expected) = spec.expected_head_sha.as_deref() {
            let want = expected.to_lowercase();
            if !want.is_empty() && !head_lower.starts_with(&want) && !want.starts_with(&head_lower)
            {
                return Err(precondition(
                    "hosting.azure.headChanged",
                    "headChanged",
                    "The pull request head moved since it was reviewed.",
                )
                .with_detail("expected", expected)
                .with_detail("actual", head.as_str()));
            }
        }
        let title = spec
            .title
            .clone()
            .or_else(|| cur.str("title").map(str::to_owned))
            .unwrap_or_default();
        let message = spec.message.as_ref().map(|m| match &spec.title {
            None => m.clone(),
            Some(t) => format!("{t}\n\n{m}"),
        });
        let strategy = match spec.method {
            HostedMergeMethod::Merge => "noFastForward",
            HostedMergeMethod::Squash => "squash",
            HostedMergeMethod::Rebase => "rebase",
        };
        let mut completion = Map::new();
        completion.insert("mergeStrategy".into(), strategy.into());
        completion.insert(
            "deleteSourceBranch".into(),
            (spec.delete_branch == Some(true)).into(),
        );
        if message.is_some() || spec.title.is_some() {
            completion.insert("mergeCommitMessage".into(), message.unwrap_or(title).into());
        }
        let mut req = AzureRequest::new(HttpMethod::Patch, pr_url(&loc, n)).json(json!({
            "status": "completed",
            "lastMergeSourceCommit": { "commitId": head },
            "completionOptions": Value::Object(completion),
        }));
        req.on_error = Some(Box::new(merge_error));
        let mut state = self.api.object(&req, c).await?;
        // Completion is asynchronous on the server; poll briefly for the outcome.
        let mut attempt: u32 = 0;
        loop {
            let s = state.str("status");
            let merge_status = state.str("mergeStatus");
            if s == Some("completed") {
                let sha = state
                    .obj("lastMergeCommit")
                    .and_then(|o| o.str("commitId"))
                    .map(str::to_owned);
                return Ok(HostedMergeResult { merged: true, sha });
            }
            if s == Some("abandoned") {
                return Err(precondition(
                    "hosting.azure.notOpen",
                    "notOpen",
                    "The pull request was abandoned.",
                ));
            }
            if let Some(ms @ ("conflicts" | "failure" | "rejectedByPolicy")) = merge_status {
                let error = precondition(
                    "hosting.azure.notMergeable",
                    "notMergeable",
                    "The pull request cannot be merged.",
                )
                .with_detail("mergeStatus", ms);
                return Err(match state.str("mergeFailureMessage") {
                    Some(detail) => error.with_detail("detail", detail),
                    None => error,
                });
            }
            if attempt >= 6 {
                return Ok(HostedMergeResult {
                    merged: false,
                    sha: None,
                });
            }
            let wait = Duration::from_millis(4000.min(500 * (1_u64 << attempt)));
            self.api.transport.sleep(wait, c).await?;
            state = self.fetch_raw(&loc, n, c).await?;
            attempt += 1;
        }
    }

    /// Deletes the review comments posted so far, newest first. Best effort and uncancellable
    /// on purpose: a cancelled review must not leave comments behind.
    async fn rollback_comments(&self, threads_url: &str, created: &mut Vec<(String, String)>) {
        for (thread, comment) in created.drain(..).rev() {
            let req = AzureRequest::new(
                HttpMethod::Delete,
                format!("{threads_url}/{thread}/comments/{comment}"),
            );
            // The outcome is ignored: the review already failed with its own error.
            let _ = self.api.send(&req, &CallOptions::default()).await;
        }
    }

    /// Posts one review thread; records `(thread id, comment id)` for the rollback.
    async fn post_thread(
        &self,
        threads_url: &str,
        body: Value,
        created: &mut Vec<(String, String)>,
        c: &CallOptions,
    ) -> Result<()> {
        let req = AzureRequest::new(HttpMethod::Post, threads_url)
            .json(body)
            .idempotent(false);
        let r = self.api.object(&req, c).await?;
        let thread = r
            .get("id")
            .filter(|v| v.is_number())
            .ok_or_else(|| bad_response("thread"))?;
        let comment = r
            .objects("comments")
            .first()
            .and_then(|o| o.get("id"))
            .filter(|v| v.is_number())
            .map_or_else(|| "1".to_owned(), js_number_string);
        created.push((js_number_string(thread), comment));
        Ok(())
    }

    async fn review_pr(
        &self,
        repo: &HostedRepoId,
        number: u64,
        spec: &HostedReviewSpec,
        c: &CallOptions,
    ) -> Result<HostedReview> {
        let loc = self.api.loc(repo)?;
        let n = valid_number(number)?;
        if spec.event == HostedReviewEvent::Comment
            && js_trim(&spec.body).is_empty()
            && spec.comments.is_empty()
        {
            return Err(invalid(
                "hosting.azure.emptyReview",
                "A comment review needs a body or line comments.",
            ));
        }
        for cm in &spec.comments {
            if cm.line < 1 || js_trim(&cm.path).is_empty() {
                return Err(invalid(
                    "hosting.azure.comment",
                    "A line comment needs a path and a line of 1 or more.",
                )
                .with_detail("path", cm.path.as_str())
                .with_detail("line", cm.line));
            }
        }
        let me = self.api.connection(&loc.collection_url, c).await?;
        let threads_url = format!("{}/threads", pr_url(&loc, n));
        let mut created: Vec<(String, String)> = Vec::new();
        for cm in &spec.comments {
            let path = if cm.path.starts_with('/') {
                cm.path.clone()
            } else {
                format!("/{}", cm.path.replace('\\', "/"))
            };
            let side = match cm.side {
                HostedDiffSide::Left => "left",
                HostedDiffSide::Right => "right",
            };
            let pos = json!({ "line": cm.line, "offset": 1 });
            let content = match &cm.suggestion {
                None => cm.body.clone(),
                Some(s) => format!("{}\n\nSuggested change:\n```\n{s}\n```", cm.body),
            };
            let mut context = Map::new();
            context.insert("filePath".into(), path.into());
            context.insert(format!("{side}FileStart"), pos.clone());
            context.insert(format!("{side}FileEnd"), pos);
            let body = json!({
                "comments": [{ "parentCommentId": 0, "content": content, "commentType": 1 }],
                "status": "active",
                "threadContext": Value::Object(context),
            });
            if let Err(e) = self.post_thread(&threads_url, body, &mut created, c).await {
                self.rollback_comments(&threads_url, &mut created).await;
                return Err(e);
            }
        }
        if !js_trim(&spec.body).is_empty() {
            let body = json!({
                "comments": [{ "parentCommentId": 0, "content": spec.body, "commentType": 1 }],
                "status": "active",
            });
            if let Err(e) = self.post_thread(&threads_url, body, &mut created, c).await {
                self.rollback_comments(&threads_url, &mut created).await;
                return Err(e);
            }
        }
        let web = format!("{}/pullrequest/{n}", repo_web_url(&loc));
        if spec.event == HostedReviewEvent::Comment {
            let first = created.first().map(|(thread, _)| thread.clone());
            return Ok(HostedReview {
                id: format!("thread:{}", first.as_deref().unwrap_or("0")),
                state: HostedReviewEvent::Comment,
                web_url: Some(match first {
                    Some(thread) => format!("{web}?discussionId={thread}"),
                    None => web,
                }),
            });
        }
        let vote = if spec.event == HostedReviewEvent::Approve {
            VOTE_APPROVE
        } else {
            VOTE_REQUEST_CHANGES
        };
        let req = AzureRequest::new(
            HttpMethod::Put,
            format!(
                "{}/reviewers/{}",
                pr_url(&loc, n),
                encode_uri_component(&me.user_id)
            ),
        )
        .json(json!({ "vote": vote }));
        if let Err(e) = self.api.object(&req, c).await {
            self.rollback_comments(&threads_url, &mut created).await;
            return Err(e);
        }
        Ok(HostedReview {
            id: format!("vote:{n}:{}", me.user_id),
            state: spec.event,
            web_url: Some(web),
        })
    }

    /// The changed files of the last iteration (`changes` pages followed through `nextSkip`).
    async fn diff_entries(
        &self,
        base: &str,
        iteration: &str,
        c: &CallOptions,
    ) -> Result<Vec<DiffEntry>> {
        let mut entries: Vec<DiffEntry> = Vec::new();
        let mut skip: i64 = 0;
        loop {
            let req = AzureRequest::get(format!("{base}/iterations/{iteration}/changes"))
                .query("$top", 2000)
                .query("$skip", skip);
            let page = self.api.object(&req, c).await?;
            for e in page.objects("changeEntries") {
                let item = e.obj("item");
                let Some(path) = item.and_then(|i| i.str("path")) else {
                    continue;
                };
                let is_folder = item.and_then(|i| i.get("isFolder")) == Some(&Value::Bool(true));
                if is_folder || item.and_then(|i| i.str("gitObjectType")) == Some("tree") {
                    continue;
                }
                let change_type = e.str("changeType").unwrap_or("edit").to_lowercase();
                let kind = if change_type.contains("rename") {
                    FileChangeKind::Rename
                } else if change_type.contains("delete") {
                    FileChangeKind::Delete
                } else if change_type.contains("add") {
                    FileChangeKind::Add
                } else {
                    FileChangeKind::Edit
                };
                let strip = |p: &str| p.strip_prefix('/').unwrap_or(p).to_owned();
                entries.push(DiffEntry {
                    path: strip(path),
                    old_path: e.str("originalPath").map(strip),
                    kind,
                });
                if entries.len() > MAX_DIFF_FILES {
                    return Err(precondition(
                        "hosting.azure.tooLarge",
                        "tooLarge",
                        "The pull request changes too many files to diff.",
                    )
                    .with_detail("files", entries.len())
                    .with_detail("limit", MAX_DIFF_FILES));
                }
            }
            let next = js_integer(page.get("nextSkip"));
            match next {
                Some(next) if next > skip && !page.array("changeEntries").is_empty() => skip = next,
                _ => break,
            }
        }
        Ok(entries)
    }

    async fn content(
        &self,
        loc: &AzureLocation,
        path: &str,
        sha: &str,
        c: &CallOptions,
    ) -> Result<Content> {
        let mut req = AzureRequest::get(format!("{}/items", repo_api_url(loc)))
            .query("path", format!("/{path}"))
            .query("versionDescriptor.version", sha)
            .query("versionDescriptor.versionType", "commit")
            .query("$format", "octetstream")
            .query("download", true);
        req.accept = Some("application/octet-stream");
        req.max_response_bytes = Some(MAX_DIFF_FILE_BYTES);
        match self.api.send(&req, c).await {
            Ok(reply) => Ok(Content::Bytes(reply.body)),
            Err(e)
                if e.code() == ErrorCode::Io && e.details().get("maxResponseBytes").is_some() =>
            {
                Ok(Content::Oversize)
            }
            Err(e) => Err(e),
        }
    }

    async fn diff_pr(&self, repo: &HostedRepoId, number: u64, c: &CallOptions) -> Result<String> {
        let loc = self.api.loc(repo)?;
        let n = valid_number(number)?;
        let base = pr_url(&loc, n);
        let its = self
            .api
            .object(&AzureRequest::get(format!("{base}/iterations")), c)
            .await?;
        let id_of = |o: &JsonObject| o.num("id").unwrap_or(0.0);
        let mut last: Option<&JsonObject> = None;
        for it in its.objects("value") {
            if id_of(it) >= last.map_or(0.0, id_of) {
                last = Some(it);
            }
        }
        let commit = |key: &str| {
            last.and_then(|l| l.obj(key))
                .and_then(|o| o.str("commitId"))
                .map(str::to_owned)
        };
        let iteration = last.and_then(|l| l.get("id")).filter(|v| v.is_number());
        let (Some(iteration), Some(base_sha), Some(head_sha)) = (
            iteration,
            commit("commonRefCommit"),
            commit("sourceRefCommit"),
        ) else {
            return Err(not_found("the pull request iterations"));
        };
        let entries = self
            .diff_entries(&base, &js_number_string(iteration), c)
            .await?;

        // Each file is formatted as soon as its contents arrive, so raw contents never pile up;
        // the total budget is enforced as the texts are produced.
        let total = AtomicUsize::new(0);
        let over_budget = || total.load(Ordering::SeqCst) > MAX_DIFF_BYTES;
        let texts = map_pool(&entries, DIFF_CONCURRENCY, &c.cancel, |e: &DiffEntry| {
            let (loc, base_sha, head_sha, total) = (&loc, &base_sha, &head_sha, &total);
            async move {
                let old = if e.kind == FileChangeKind::Add {
                    None
                } else {
                    let path = e.old_path.as_deref().unwrap_or(&e.path);
                    Some(self.content(loc, path, base_sha, c).await?)
                };
                if over_budget() {
                    return Err(too_large_diff());
                }
                let new = if e.kind == FileChangeKind::Delete {
                    None
                } else {
                    Some(self.content(loc, &e.path, head_sha, c).await?)
                };
                if over_budget() {
                    return Err(too_large_diff());
                }
                // Oversized files become distinct opaque blobs, so they are reported as
                // binary, not diffed.
                let side = |v: Option<Content>, marker: u8| match v {
                    Some(Content::Oversize) => Some(vec![0, marker]),
                    Some(Content::Bytes(b)) => Some(b),
                    None => None,
                };
                let text = format_file_diff(&FileChange {
                    kind: e.kind,
                    path: e.path.clone(),
                    old_path: e.old_path.clone(),
                    old_content: side(old, 1),
                    new_content: side(new, 2),
                });
                let sum = total.fetch_add(utf16_len(&text), Ordering::SeqCst) + utf16_len(&text);
                if sum > MAX_DIFF_BYTES {
                    Err(too_large_diff())
                } else {
                    Ok(text)
                }
            }
        })
        .await?;
        Ok(texts.concat())
    }
}

impl HostingPullRequests for AzureProvider {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        query: &'a HostedPrQuery,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.list_prs(repo, query, c)) })
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(async move {
            scoped!(self.api, opts, |c| async {
                let loc = self.api.loc(repo)?;
                let n = valid_number(number)?;
                self.fetch_pr(&loc, n, c).await
            })
        })
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.create_pr(repo, spec, c)) })
    }

    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.merge_pr(repo, number, spec, c)) })
    }

    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.review_pr(repo, number, spec, c)) })
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move { scoped!(self.api, opts, |c| self.diff_pr(repo, number, c)) })
    }
}
