//! Port of `src/__fixtures__/fake-hosting.ts`: `FakeHostingWorld` and `fake_provider_factory`,
//! an in-memory hosting service (users and tokens, repositories, forks, pull requests, issues,
//! CI, templates, SSH keys) behind real `HostingProviderPort` connections, with failure
//! injection (`fail_next`, `fail_all`, `rate_limit`), a gate that holds calls (TS `gate`, for
//! cancellation tests), a call hook and a call log. Adapted from the integration-core tests'
//! port of the same TS fixture.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_application::{generic_repo_id, same_repo};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    HostedCiState, HostedCiStatus, HostedForkSpec, HostedIssue, HostedIssuePatch, HostedIssueQuery,
    HostedIssueSpec, HostedIssueState, HostedIssueStateFilter, HostedMergeResult, HostedMergeSpec,
    HostedPage, HostedPageQuery, HostedPrQuery, HostedPrSide, HostedPrSpec, HostedPrState,
    HostedPrStateFilter, HostedPrTemplate, HostedPullRequest, HostedRepo, HostedRepoId,
    HostedRepoQuery, HostedRepoSpec, HostedReview, HostedReviewSpec, HostedReviewState,
    HostedSshKey, HostedUser, HostingForks, HostingIssues, HostingProviderPort,
    HostingPullRequests, OAuthEndpoints, ProviderContext, ProviderFactory, RemotePathInput,
    RemotePathMatch,
};
use serde_json::{Value, json};

/// One recorded provider call.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeCall {
    pub method: String,
    pub token: Option<String>,
    pub args: Vec<Value>,
}

struct Failure {
    /// A method name, or `*` for any.
    method: String,
    error: AppError,
    remaining: u64,
}

/// Replaces a call before it reaches the world (TS tests replace `world.run`): `Some(error)`
/// answers with it, `None` lets the call through.
pub type Hook = Arc<dyn Fn(&str, &CallOptions) -> Option<AppError> + Send + Sync>;

pub fn fake_error(code: ErrorCode, key: &str) -> AppError {
    AppError::new(code, Message::new("fake.error", key.to_owned()))
}

fn key(id: &HostedRepoId) -> String {
    format!("{}/{}", id.owner, id.name).to_lowercase()
}

/// The world's data.
#[derive(Default)]
pub struct WorldState {
    pub users: HashMap<String, HostedUser>,
    /// token → login
    pub tokens: HashMap<String, String>,
    /// Insertion order.
    pub repos: Vec<HostedRepo>,
    pub pulls: HashMap<String, Vec<HostedPullRequest>>,
    pub issues: HashMap<String, Vec<HostedIssue>>,
    pub ci: HashMap<String, HostedCiStatus>,
    pub templates: HashMap<String, Vec<HostedPrTemplate>>,
    pub diffs: HashMap<String, String>,
    pub ssh_keys: Vec<(String, String, String)>,
    pub calls: Vec<FakeCall>,
    failures: Vec<Failure>,
    hook: Option<Hook>,
    /// While set, calls wait (after being logged) until the gate opens or they are cancelled.
    gate: Option<smol::channel::Receiver<()>>,
    seq: u64,
}

const NOW: i64 = 1_700_000_000;

impl WorldState {
    pub fn repo_of(&self, id: &HostedRepoId) -> Result<HostedRepo> {
        let k = key(id);
        self.repos
            .iter()
            .find(|r| key(&r.id) == k)
            .cloned()
            .ok_or_else(|| fake_error(ErrorCode::NotFound, "repo").with_detail("repo", k))
    }

    pub fn has_repo(&self, owner: &str, name: &str) -> bool {
        let k = format!("{owner}/{name}").to_lowercase();
        self.repos.iter().any(|r| key(&r.id) == k)
    }

    pub fn pulls_of(&mut self, id: &HostedRepoId) -> &mut Vec<HostedPullRequest> {
        self.pulls.entry(key(id)).or_default()
    }

    pub fn issues_of(&mut self, id: &HostedRepoId) -> &mut Vec<HostedIssue> {
        self.issues.entry(key(id)).or_default()
    }

    fn next_number(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
}

/// The in-memory hosting service. Clones share the world.
#[derive(Clone)]
pub struct FakeHostingWorld {
    pub host: String,
    state: Arc<Mutex<WorldState>>,
}

/// Whether a call needs a user.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Auth {
    Required,
    Optional,
}

fn page<T: Clone>(items: &[T], q: &HostedPageQuery) -> Result<HostedPage<T>> {
    let per = usize::try_from(q.per_page.unwrap_or(30).clamp(1, 100)).unwrap();
    let start = match &q.cursor {
        None => 0,
        Some(c) => c
            .parse::<usize>()
            .map_err(|_| fake_error(ErrorCode::InvalidArgument, "cursor"))?,
    };
    let slice: Vec<T> = items.iter().skip(start).take(per).cloned().collect();
    let next = (start + per < items.len()).then(|| (start + per).to_string());
    Ok(HostedPage {
        items: slice,
        next_cursor: next,
    })
}

fn check_number(n: u64) -> Result<u64> {
    if n > 0 && n < (1 << 53) {
        Ok(n)
    } else {
        Err(fake_error(ErrorCode::InvalidArgument, "number"))
    }
}

impl FakeHostingWorld {
    pub fn new(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            state: Arc::default(),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, WorldState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add_user(&self, login: &str, token: &str, name: Option<&str>) -> &Self {
        let mut s = self.state();
        s.users.insert(
            login.to_lowercase(),
            HostedUser {
                login: login.to_owned(),
                name: name.map(str::to_owned),
                avatar_url: None,
            },
        );
        s.tokens.insert(token.to_owned(), login.to_owned());
        self
    }

    /// Adds a token for an existing login (TS `world.tokens.set`).
    pub fn add_token(&self, token: &str, login: &str) {
        self.state()
            .tokens
            .insert(token.to_owned(), login.to_owned());
    }

    pub fn add_repo(
        &self,
        owner: &str,
        name: &str,
        patch: impl FnOnce(&mut HostedRepo),
    ) -> HostedRepo {
        let id = HostedRepoId {
            host: self.host.clone(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        };
        let mut repo = HostedRepo {
            id,
            description: String::new(),
            private: false,
            fork: false,
            parent: None,
            default_branch: Some("main".to_owned()),
            web_url: format!("https://{}/{owner}/{name}", self.host),
            https_clone_url: format!("https://{}/{owner}/{name}.git", self.host),
            ssh_clone_url: Some(format!("git@{}:{owner}/{name}.git", self.host)),
            updated_at: NOW,
        };
        patch(&mut repo);
        let mut s = self.state();
        let k = key(&repo.id);
        s.repos.retain(|r| key(&r.id) != k);
        s.repos.push(repo.clone());
        repo
    }

    pub fn repo_id(&self, owner: &str, name: &str) -> HostedRepoId {
        HostedRepoId {
            host: self.host.clone(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        }
    }

    /// Adds a pull request with `head` (number: the next sequence number when `None`);
    /// `patch` changes the defaults.
    pub fn add_pull(
        &self,
        repo: &HostedRepoId,
        number: Option<u64>,
        head: HostedPrSide,
        patch: impl FnOnce(&mut HostedPullRequest),
    ) -> HostedPullRequest {
        let mut s = self.state();
        let number = number.unwrap_or_else(|| s.next_number());
        let n = i64::try_from(number).unwrap();
        let mut pr = HostedPullRequest {
            number,
            title: format!("PR {number}"),
            body: String::new(),
            state: HostedPrState::Open,
            draft: false,
            author: user("ann"),
            web_url: format!(
                "https://{}/{}/{}/pull/{number}",
                self.host, repo.owner, repo.name
            ),
            head,
            base: HostedPrSide {
                ref_name: "main".to_owned(),
                sha: "0".repeat(40),
                repo: Some(repo.clone()),
                clone_url: None,
            },
            checkout_ref: Some(format!("refs/pull/{number}/head")),
            labels: Vec::new(),
            assignees: Vec::new(),
            reviewers: Vec::new(),
            review_state: HostedReviewState::None,
            mergeable: Some(true),
            created_at: NOW,
            updated_at: NOW + n,
            merged_at: None,
        };
        patch(&mut pr);
        s.pulls_of(repo).push(pr.clone());
        pr
    }

    pub fn add_issue(
        &self,
        repo: &HostedRepoId,
        number: Option<u64>,
        patch: impl FnOnce(&mut HostedIssue),
    ) -> HostedIssue {
        let mut s = self.state();
        let number = number.unwrap_or_else(|| s.next_number());
        let mut issue = HostedIssue {
            number,
            key: format!("#{number}"),
            title: format!("Issue {number}"),
            body: String::new(),
            state: HostedIssueState::Open,
            author: user("ann"),
            web_url: format!(
                "https://{}/{}/{}/issues/{number}",
                self.host, repo.owner, repo.name
            ),
            labels: Vec::new(),
            assignees: Vec::new(),
            created_at: NOW,
            updated_at: NOW,
        };
        patch(&mut issue);
        s.issues_of(repo).push(issue.clone());
        issue
    }

    /// The next `times` calls of `method` (`*`: any) fail with `error`.
    pub fn fail_next(&self, method: &str, error: AppError, times: u64) -> &Self {
        self.state().failures.push(Failure {
            method: method.to_owned(),
            error,
            remaining: times,
        });
        self
    }

    /// Every call fails with `error` until `heal()`.
    pub fn fail_all(&self, error: AppError) -> &Self {
        self.fail_next("*", error, u64::MAX)
    }

    /// The next calls answer as rate limited.
    pub fn rate_limit(&self, retry_after_ms: u64, times: u64) -> &Self {
        self.fail_next(
            "*",
            fake_error(ErrorCode::Io, "rateLimited")
                .with_detail("reason", "rateLimited")
                .with_detail("retryAfterMs", retry_after_ms)
                .retryable(true),
            times,
        )
    }

    pub fn heal(&self) {
        self.state().failures.clear();
    }

    pub fn set_hook(&self, hook: Option<Hook>) {
        self.state().hook = hook;
    }

    /// Holds every call until the returned guard is dropped (TS `world.gate = promise`).
    pub fn close_gate(&self) -> smol::channel::Sender<()> {
        let (tx, rx) = smol::channel::bounded(1);
        self.state().gate = Some(rx);
        tx
    }

    /// Calls no longer wait (TS `world.gate = undefined`).
    pub fn open_gate(&self) {
        self.state().gate = None;
    }

    /// Revokes a token on the server (TS `world.tokens.delete(token)`).
    pub fn remove_token(&self, token: &str) {
        self.state().tokens.remove(token);
    }

    /// Forgets the call log (TS `world.calls.length = 0`).
    pub fn clear_calls(&self) {
        self.state().calls.clear();
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.state().calls.clone()
    }

    pub fn calls_of(&self, method: &str) -> Vec<FakeCall> {
        self.state()
            .calls
            .iter()
            .filter(|c| c.method == method)
            .cloned()
            .collect()
    }

    /// Runs one call: the hook, cancellation, the token, the call log, injected failures and
    /// auth, then `body` with the login (`None`: anonymous).
    async fn run<T>(
        &self,
        method: &str,
        ctx: &ProviderContext,
        o: &CallOptions,
        args: Vec<Value>,
        auth: Auth,
        body: impl FnOnce(&mut WorldState, Option<&str>) -> Result<T>,
    ) -> Result<T> {
        let hook = self.state().hook.clone();
        if let Some(e) = hook.and_then(|h| h(method, o)) {
            return Err(e);
        }
        o.cancel.check()?;
        let token = ctx.token.token(o).await?;
        let token = token.map(|t| t.expose().to_owned());
        let gate = {
            let mut s = self.state();
            s.calls.push(FakeCall {
                method: method.to_owned(),
                token: token.clone(),
                args,
            });
            s.gate.clone()
        };
        if let Some(gate) = gate {
            let cancel = o.cancel.clone();
            let aborted = futures_lite::future::or(
                async move {
                    let _closed = gate.recv().await;
                    None
                },
                async move { Some(cancel.cancelled().await) },
            )
            .await;
            if let Some(e) = aborted {
                return Err(e);
            }
        }
        let mut s = self.state();
        if let Some(i) = s
            .failures
            .iter()
            .position(|f| f.method == "*" || f.method == method)
        {
            let f = &mut s.failures[i];
            f.remaining = f.remaining.saturating_sub(1);
            let e = f.error.clone();
            if f.remaining == 0 {
                s.failures.remove(i);
            }
            return Err(e);
        }
        let login = match &token {
            None => None,
            Some(t) => match s.tokens.get(t) {
                Some(l) => Some(l.clone()),
                None => {
                    return Err(
                        fake_error(ErrorCode::AuthFailed, "badToken").with_detail("status", 401)
                    );
                }
            },
        };
        if auth == Auth::Required && login.is_none() {
            return Err(fake_error(ErrorCode::AuthFailed, "anonymous").with_detail("status", 401));
        }
        body(&mut s, login.as_deref())
    }
}

pub fn user(login: &str) -> HostedUser {
    HostedUser {
        login: login.to_owned(),
        name: None,
        avatar_url: None,
    }
}

/// A connection to the world (what an adapter's `create(ctx)` returns).
pub struct FakeConnection {
    world: FakeHostingWorld,
    id: String,
    ctx: ProviderContext,
}

pub fn fake_connection(
    world: &FakeHostingWorld,
    id: &str,
    ctx: ProviderContext,
) -> Arc<dyn HostingProviderPort> {
    Arc::new(FakeConnection {
        world: world.clone(),
        id: id.to_owned(),
        ctx,
    })
}

fn find_pull(s: &mut WorldState, repo: &HostedRepoId, n: u64) -> Result<HostedPullRequest> {
    s.repo_of(repo)?;
    s.pulls_of(repo)
        .iter()
        .find(|p| p.number == n)
        .cloned()
        .ok_or_else(|| fake_error(ErrorCode::NotFound, "pull").with_detail("number", n))
}

fn find_issue(s: &mut WorldState, repo: &HostedRepoId, n: u64) -> Result<HostedIssue> {
    s.repo_of(repo)?;
    s.issues_of(repo)
        .iter()
        .find(|p| p.number == n)
        .cloned()
        .ok_or_else(|| fake_error(ErrorCode::NotFound, "issue").with_detail("number", n))
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap()
}

impl HostingProviderPort for FakeConnection {
    fn id(&self) -> &str {
        &self.id
    }

    fn matches(&self, host: &str) -> bool {
        host == self.world.host
    }

    fn current_user<'a>(&'a self, o: &'a CallOptions) -> BoxFuture<'a, Result<HostedUser>> {
        Box::pin(self.world.run(
            "currentUser",
            &self.ctx,
            o,
            vec![],
            Auth::Required,
            |s, login| {
                s.users
                    .get(&login.unwrap_or_default().to_lowercase())
                    .cloned()
                    .ok_or_else(|| fake_error(ErrorCode::AuthFailed, "noUser"))
            },
        ))
    }

    fn repos<'a>(
        &'a self,
        q: &'a HostedRepoQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.world.run(
            "repos",
            &self.ctx,
            o,
            vec![to_json(q)],
            Auth::Required,
            move |s, login| {
                let all: Vec<HostedRepo> = s
                    .repos
                    .iter()
                    .filter(|r| {
                        q.owner
                            .as_ref()
                            .is_none_or(|o| r.id.owner.to_lowercase() == o.to_lowercase())
                            && (q.affiliation != Some(gitaverse_ports::HostedAffiliation::Mine)
                                || r.id.owner.to_lowercase()
                                    == login.unwrap_or_default().to_lowercase())
                            && q.search
                                .as_ref()
                                .is_none_or(|t| r.id.name.contains(t.as_str()))
                    })
                    .cloned()
                    .collect();
                page(&all, &q.page)
            },
        ))
    }

    fn repo<'a>(
        &'a self,
        id: &'a HostedRepoId,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        Box::pin(self.world.run(
            "repo",
            &self.ctx,
            o,
            vec![to_json(id)],
            Auth::Optional,
            move |s, _| s.repo_of(id),
        ))
    }

    fn forks(&self) -> &dyn HostingForks {
        self
    }

    fn create_repo<'a>(
        &'a self,
        spec: &'a HostedRepoSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        let world = self.world.clone();
        Box::pin(async move {
            let (owner, name) = self
                .world
                .run(
                    "createRepo",
                    &self.ctx,
                    o,
                    vec![to_json(spec)],
                    Auth::Required,
                    move |s, login| {
                        if spec.name.is_empty()
                            || spec.name.contains(|c: char| c.is_whitespace() || c == '/')
                        {
                            return Err(fake_error(ErrorCode::InvalidArgument, "name"));
                        }
                        let owner = spec
                            .owner
                            .clone()
                            .unwrap_or_else(|| login.unwrap_or_default().to_owned());
                        if s.has_repo(&owner, &spec.name) {
                            return Err(fake_error(ErrorCode::PreconditionFailed, "exists")
                                .with_detail("reason", "alreadyExists"));
                        }
                        Ok((owner, spec.name.clone()))
                    },
                )
                .await?;
            Ok(world.add_repo(&owner, &name, |r| {
                r.private = spec.private;
                r.description = spec.description.clone().unwrap_or_default();
                r.default_branch = spec.initialize.then(|| "main".to_owned());
            }))
        })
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
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedCiStatus>> {
        Box::pin(self.world.run(
            "ciStatus",
            &self.ctx,
            o,
            vec![to_json(repo), json!(reference)],
            Auth::Optional,
            move |s, _| {
                s.repo_of(repo)?;
                Ok(s.ci.get(reference).cloned().unwrap_or(HostedCiStatus {
                    sha: reference.to_owned(),
                    state: HostedCiState::None,
                    checks: Vec::new(),
                    url: None,
                }))
            },
        ))
    }

    fn templates<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<HostedPrTemplate>>> {
        Box::pin(self.world.run(
            "templates",
            &self.ctx,
            o,
            vec![to_json(repo)],
            Auth::Optional,
            move |s, _| {
                s.repo_of(repo)?;
                Ok(s.templates.get(&key(repo)).cloned().unwrap_or_default())
            },
        ))
    }

    fn upload_ssh_key<'a>(
        &'a self,
        title: &'a str,
        public_key: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedSshKey>> {
        Box::pin(self.world.run(
            "uploadSshKey",
            &self.ctx,
            o,
            vec![json!(title)],
            Auth::Required,
            move |s, login| {
                let valid = ["ssh-", "ecdsa-", "sk-"]
                    .iter()
                    .any(|p| public_key.starts_with(p))
                    && public_key.split(' ').filter(|x| !x.is_empty()).count() >= 2;
                if !valid {
                    return Err(fake_error(ErrorCode::InvalidArgument, "key"));
                }
                if s.ssh_keys.iter().any(|(_, _, k)| k == public_key) {
                    return Err(fake_error(ErrorCode::PreconditionFailed, "exists")
                        .with_detail("reason", "alreadyExists"));
                }
                s.ssh_keys.push((
                    login.unwrap_or_default().to_owned(),
                    title.to_owned(),
                    public_key.to_owned(),
                ));
                Ok(HostedSshKey {
                    id: s.ssh_keys.len().to_string(),
                    title: title.to_owned(),
                })
            },
        ))
    }
}

impl HostingForks for FakeConnection {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        q: &'a HostedPageQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedRepo>>> {
        Box::pin(self.world.run(
            "forks.list",
            &self.ctx,
            o,
            vec![to_json(repo)],
            Auth::Optional,
            move |s, _| {
                s.repo_of(repo)?;
                let forks: Vec<HostedRepo> = s
                    .repos
                    .iter()
                    .filter(|x| x.parent.as_ref().is_some_and(|p| same_repo(p, repo)))
                    .cloned()
                    .collect();
                page(&forks, q)
            },
        ))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedForkSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedRepo>> {
        let world = self.world.clone();
        Box::pin(async move {
            let (owner, name, parent) = self
                .world
                .run(
                    "forks.create",
                    &self.ctx,
                    o,
                    vec![to_json(repo), to_json(spec)],
                    Auth::Required,
                    move |s, login| {
                        let r = s.repo_of(repo)?;
                        let owner = spec
                            .owner
                            .clone()
                            .unwrap_or_else(|| login.unwrap_or_default().to_owned());
                        let name = spec.name.clone().unwrap_or_else(|| repo.name.clone());
                        if s.has_repo(&owner, &name) {
                            return Err(fake_error(ErrorCode::PreconditionFailed, "exists")
                                .with_detail("reason", "alreadyExists"));
                        }
                        Ok((owner, name, r.id))
                    },
                )
                .await?;
            Ok(world.add_repo(&owner, &name, |r| {
                r.fork = true;
                r.parent = Some(parent);
            }))
        })
    }
}

impl HostingPullRequests for FakeConnection {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        q: &'a HostedPrQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedPullRequest>>> {
        Box::pin(self.world.run(
            "pullRequests.list",
            &self.ctx,
            o,
            vec![to_json(repo), to_json(q)],
            Auth::Optional,
            move |s, _| {
                s.repo_of(repo)?;
                let state = q.state.unwrap_or(HostedPrStateFilter::Open);
                let all: Vec<HostedPullRequest> = s
                    .pulls_of(repo)
                    .iter()
                    .filter(|p| {
                        let state_ok = match state {
                            HostedPrStateFilter::All => true,
                            HostedPrStateFilter::Open => p.state == HostedPrState::Open,
                            HostedPrStateFilter::Closed => p.state == HostedPrState::Closed,
                            HostedPrStateFilter::Merged => p.state == HostedPrState::Merged,
                        };
                        state_ok
                            && q.author.as_ref().is_none_or(|a| &p.author.login == a)
                            && q.assignee
                                .as_ref()
                                .is_none_or(|a| p.assignees.iter().any(|x| &x.login == a))
                            && q.reviewer
                                .as_ref()
                                .is_none_or(|a| p.reviewers.iter().any(|x| &x.login == a))
                            && q.head.as_ref().is_none_or(|h| {
                                &p.head.ref_name == h
                                    || format!(
                                        "{}:{}",
                                        p.head.repo.as_ref().map_or("", |r| r.owner.as_str()),
                                        p.head.ref_name
                                    ) == *h
                            })
                            && q.base.as_ref().is_none_or(|b| &p.base.ref_name == b)
                            && q.search
                                .as_ref()
                                .is_none_or(|t| p.title.contains(t.as_str()))
                    })
                    .cloned()
                    .collect();
                page(&all, &q.page)
            },
        ))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        Box::pin(self.world.run(
            "pullRequests.get",
            &self.ctx,
            o,
            vec![to_json(repo), json!(number)],
            Auth::Optional,
            move |s, _| {
                check_number(number)?;
                find_pull(s, repo, number)
            },
        ))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedPrSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPullRequest>> {
        let world = self.world.clone();
        Box::pin(async move {
            let (base_url, head_repo, head_url, login) = self
                .world
                .run(
                    "pullRequests.create",
                    &self.ctx,
                    o,
                    vec![to_json(repo), to_json(spec)],
                    Auth::Required,
                    move |s, login| {
                        let r = s.repo_of(repo)?;
                        if spec.title.trim().is_empty() {
                            return Err(fake_error(ErrorCode::InvalidArgument, "title"));
                        }
                        let head_repo = spec.head.repo.clone().unwrap_or_else(|| repo.clone());
                        let dup = s.pulls_of(repo).iter().any(|p| {
                            p.state == HostedPrState::Open
                                && p.head.ref_name == spec.head.branch
                                && p.head
                                    .repo
                                    .as_ref()
                                    .is_some_and(|h| same_repo(h, &head_repo))
                        });
                        if dup {
                            return Err(fake_error(ErrorCode::PreconditionFailed, "exists")
                                .with_detail("reason", "alreadyExists"));
                        }
                        let head = s.repo_of(&head_repo)?;
                        Ok((
                            r.https_clone_url,
                            head_repo,
                            head.https_clone_url,
                            login.unwrap_or_default().to_owned(),
                        ))
                    },
                )
                .await?;
            let head = HostedPrSide {
                ref_name: spec.head.branch.clone(),
                sha: "f".repeat(40),
                repo: Some(head_repo),
                clone_url: Some(head_url),
            };
            Ok(world.add_pull(repo, None, head, |p| {
                p.title.clone_from(&spec.title);
                p.body.clone_from(&spec.body);
                p.draft = spec.draft;
                p.author = user(&login);
                p.base = HostedPrSide {
                    ref_name: spec.base.clone(),
                    sha: "0".repeat(40),
                    repo: Some(repo.clone()),
                    clone_url: Some(base_url),
                };
                p.labels.clone_from(&spec.labels);
                p.assignees = spec.assignees.iter().map(|a| user(a)).collect();
                p.reviewers = spec.reviewers.iter().map(|a| user(a)).collect();
            }))
        })
    }

    fn merge<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedMergeSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedMergeResult>> {
        Box::pin(self.world.run(
            "pullRequests.merge",
            &self.ctx,
            o,
            vec![to_json(repo), json!(number), to_json(spec)],
            Auth::Required,
            move |s, _| {
                let pr = find_pull(s, repo, number)?;
                if pr.state != HostedPrState::Open {
                    return Err(fake_error(ErrorCode::PreconditionFailed, "notOpen")
                        .with_detail("reason", "notMergeable"));
                }
                if spec
                    .expected_head_sha
                    .as_ref()
                    .is_some_and(|sha| *sha != pr.head.sha)
                {
                    return Err(fake_error(ErrorCode::PreconditionFailed, "headChanged")
                        .with_detail("reason", "headChanged"));
                }
                for p in s.pulls_of(repo).iter_mut().filter(|p| p.number == number) {
                    p.state = HostedPrState::Merged;
                    p.merged_at = Some(NOW);
                }
                Ok(HostedMergeResult {
                    merged: true,
                    sha: Some("a".repeat(40)),
                })
            },
        ))
    }

    fn review<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        spec: &'a HostedReviewSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedReview>> {
        Box::pin(self.world.run(
            "pullRequests.review",
            &self.ctx,
            o,
            vec![to_json(repo), json!(number), to_json(spec)],
            Auth::Required,
            move |s, _| {
                find_pull(s, repo, number)?;
                let id = s.next_number();
                Ok(HostedReview {
                    id: format!("r{id}"),
                    state: spec.event,
                    web_url: None,
                })
            },
        ))
    }

    fn diff<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(self.world.run(
            "pullRequests.diff",
            &self.ctx,
            o,
            vec![to_json(repo), json!(number)],
            Auth::Optional,
            move |s, _| {
                find_pull(s, repo, number)?;
                Ok(s.diffs
                    .get(&format!("{}#{number}", key(repo)))
                    .cloned()
                    .unwrap_or_else(|| "diff --git a/a.txt b/a.txt\n".to_owned()))
            },
        ))
    }
}

impl HostingIssues for FakeConnection {
    fn list<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        q: &'a HostedIssueQuery,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedPage<HostedIssue>>> {
        Box::pin(self.world.run(
            "issues.list",
            &self.ctx,
            o,
            vec![to_json(repo), to_json(q)],
            Auth::Optional,
            move |s, _| {
                s.repo_of(repo)?;
                let state = q.state.unwrap_or(HostedIssueStateFilter::Open);
                let all: Vec<HostedIssue> = s
                    .issues_of(repo)
                    .iter()
                    .filter(|i| {
                        let state_ok = match state {
                            HostedIssueStateFilter::All => true,
                            HostedIssueStateFilter::Open => i.state == HostedIssueState::Open,
                            HostedIssueStateFilter::Closed => i.state == HostedIssueState::Closed,
                        };
                        state_ok
                            && q.assignee
                                .as_ref()
                                .is_none_or(|a| i.assignees.iter().any(|x| &x.login == a))
                            && q.author.as_ref().is_none_or(|a| &i.author.login == a)
                            && q.labels.iter().all(|l| i.labels.contains(l))
                            && q.search
                                .as_ref()
                                .is_none_or(|t| i.title.contains(t.as_str()))
                    })
                    .cloned()
                    .collect();
                page(&all, &q.page)
            },
        ))
    }

    fn get<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.world.run(
            "issues.get",
            &self.ctx,
            o,
            vec![to_json(repo), json!(number)],
            Auth::Optional,
            move |s, _| {
                check_number(number)?;
                find_issue(s, repo, number)
            },
        ))
    }

    fn create<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        spec: &'a HostedIssueSpec,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        let world = self.world.clone();
        Box::pin(async move {
            let login = self
                .world
                .run(
                    "issues.create",
                    &self.ctx,
                    o,
                    vec![to_json(repo), to_json(spec)],
                    Auth::Required,
                    move |s, login| {
                        s.repo_of(repo)?;
                        if spec.title.trim().is_empty() {
                            return Err(fake_error(ErrorCode::InvalidArgument, "title"));
                        }
                        Ok(login.unwrap_or_default().to_owned())
                    },
                )
                .await?;
            Ok(world.add_issue(repo, None, |i| {
                i.title.clone_from(&spec.title);
                i.body.clone_from(&spec.body);
                i.labels.clone_from(&spec.labels);
                i.assignees = spec.assignees.iter().map(|a| user(a)).collect();
                i.author = user(&login);
            }))
        })
    }

    fn update<'a>(
        &'a self,
        repo: &'a HostedRepoId,
        number: u64,
        patch: &'a HostedIssuePatch,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HostedIssue>> {
        Box::pin(self.world.run(
            "issues.update",
            &self.ctx,
            o,
            vec![to_json(repo), json!(number), to_json(patch)],
            Auth::Required,
            move |s, _| {
                find_issue(s, repo, number)?;
                let issue = s
                    .issues_of(repo)
                    .iter_mut()
                    .find(|i| i.number == number)
                    .unwrap();
                if let Some(t) = &patch.title {
                    issue.title.clone_from(t);
                }
                if let Some(b) = &patch.body {
                    issue.body.clone_from(b);
                }
                if let Some(st) = patch.state {
                    issue.state = st;
                }
                if let Some(l) = &patch.labels {
                    issue.labels.clone_from(l);
                }
                if let Some(a) = &patch.assignees {
                    issue.assignees = a.iter().map(|x| user(x)).collect();
                }
                Ok(issue.clone())
            },
        ))
    }
}

/// A repository layout (TS `parseRemotePath`).
pub type PathParser = Arc<dyn Fn(&RemotePathInput) -> Option<HostedRepoId> + Send + Sync>;

/// Options of [`fake_provider_factory`].
#[derive(Default, Clone)]
pub struct FakeFactoryOptions {
    pub id: Option<String>,
    pub default_hosts: Option<Vec<String>>,
    pub oauth: Option<OAuthEndpoints>,
    pub parse_remote_path: Option<PathParser>,
}

/// A `ProviderFactory` over a world (records each created context in `contexts`).
pub struct FakeFactory {
    id: String,
    display_name: String,
    default_hosts: Vec<String>,
    oauth: Option<OAuthEndpoints>,
    parse: Option<PathParser>,
    world: FakeHostingWorld,
    pub contexts: Mutex<Vec<ProviderContext>>,
}

impl FakeFactory {
    pub fn contexts(&self) -> Vec<ProviderContext> {
        self.contexts.lock().unwrap().clone()
    }
}

pub fn fake_provider_factory(world: &FakeHostingWorld, o: FakeFactoryOptions) -> Arc<FakeFactory> {
    let id = o.id.unwrap_or_else(|| "fake".to_owned());
    Arc::new(FakeFactory {
        display_name: format!("Fake {id}"),
        id,
        default_hosts: o.default_hosts.unwrap_or_else(|| vec![world.host.clone()]),
        oauth: o.oauth,
        parse: o.parse_remote_path,
        world: world.clone(),
        contexts: Mutex::new(Vec::new()),
    })
}

impl ProviderFactory for FakeFactory {
    fn id(&self) -> &str {
        &self.id
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    fn default_hosts(&self) -> &[String] {
        &self.default_hosts
    }

    fn matches(&self, host: &str) -> bool {
        self.default_hosts.iter().any(|h| h == host)
    }

    fn parse_remote_path(&self, input: &RemotePathInput) -> RemotePathMatch {
        let parsed = match &self.parse {
            Some(p) => p(input),
            None => generic_repo_id(input),
        };
        parsed.map_or(RemotePathMatch::NotARepository, RemotePathMatch::Repo)
    }

    fn oauth(&self, _host: &str, _base_url: Option<&str>) -> Option<OAuthEndpoints> {
        self.oauth.clone()
    }

    fn create(&self, ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        self.contexts.lock().unwrap().push(ctx.clone());
        fake_connection(&self.world, &self.id, ctx)
    }
}

/// One side of a pull request with a `sha` of `c` repeated.
pub fn side_of(r: &str, c: &str, repo: Option<HostedRepoId>) -> HostedPrSide {
    HostedPrSide {
        ref_name: r.into(),
        sha: c.repeat(40),
        repo,
        clone_url: None,
    }
}
