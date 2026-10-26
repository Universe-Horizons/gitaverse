//! An in-memory Gitea/Forgejo server (REST API v1 subset), port of
//! `__fixtures__/fake-gitea.ts`. It answers `HttpRequest`s with Gitea-shaped JSON, including
//! `Link` / `X-Total-Count` pagination headers, error bodies and status codes as the real server
//! uses them. State changes persist, so write flows (create a pull request, merge, update an
//! issue) can be read back. Used behind `FakeHttpClient` (unit-level tests), behind a
//! recorded-HTTP client (TS undici `MockAgent`) and behind a loopback server.
//!
//! The payload shapes follow Gitea 1.22 / Forgejo 8: ISO dates, `0001-01-01T00:00:00Z` for
//! unset times, `null` lists.

#![allow(
    clippy::many_single_char_names,
    clippy::assigning_clones,
    clippy::single_match_else,
    clippy::bool_to_int_with_if,
    clippy::needless_pass_by_value,
    clippy::unnecessary_sort_by,
    clippy::case_sensitive_file_extension_comparisons,
    reason = "a test fixture kept close to the TypeScript `fake-gitea.ts` it ports"
)]

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use gitaverse_ports::{HeaderValue, HttpBody, HttpRequest};
use serde_json::{Map, Value, json};
use url::Url;

/// What the server answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl FakeResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct FakeUser {
    pub login: String,
    pub token: String,
    pub id: u64,
}

#[derive(Debug, Clone, Default)]
pub struct FakeStatus {
    pub context: String,
    pub status: String,
    pub target_url: Option<String>,
    pub description: Option<String>,
}

impl FakeStatus {
    pub fn new(context: &str, status: &str) -> Self {
        Self {
            context: context.to_owned(),
            status: status.to_owned(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct FakeReview {
    pub id: u64,
    pub state: String,
    pub user: String,
    pub dismissed: bool,
}

impl FakeReview {
    pub fn new(id: u64, state: &str, user: &str) -> Self {
        Self {
            id,
            state: state.to_owned(),
            user: user.to_owned(),
            dismissed: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FakeHead {
    pub ref_name: String,
    pub sha: String,
    pub repo: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FakePull {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub merged: bool,
    pub merged_at: Option<String>,
    pub merge_commit_sha: Option<String>,
    pub user: String,
    pub head: FakeHead,
    pub base_ref: String,
    pub base_sha: String,
    pub labels: Vec<u64>,
    pub assignees: Vec<String>,
    pub reviewers: Vec<String>,
    pub mergeable: bool,
    pub created_at: String,
    pub updated_at: String,
    pub diff: String,
    pub reviews: Vec<FakeReview>,
}

#[derive(Debug, Clone)]
pub struct FakeIssue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: String,
    pub user: String,
    pub labels: Vec<u64>,
    pub assignees: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct FakeLabel {
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct FakeRepo {
    pub owner: String,
    pub name: String,
    pub private: bool,
    pub description: String,
    pub default_branch: String,
    pub parent: Option<String>,
    pub branches: Vec<(String, String)>,
    pub labels: Vec<FakeLabel>,
    pub pulls: Vec<FakePull>,
    pub issues: Vec<FakeIssue>,
    pub statuses: BTreeMap<String, Vec<FakeStatus>>,
    /// Repository files by path (`.gitea/PULL_REQUEST_TEMPLATE.md`), in insertion order.
    pub files: Vec<(String, String)>,
    pub updated_at: String,
}

impl FakeRepo {
    pub fn branch(&self, name: &str) -> Option<&str> {
        self.branches
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn has_branch(&self, name: &str) -> bool {
        self.branch(name).is_some()
    }

    pub fn set_branch(&mut self, name: &str, sha: &str) {
        if let Some(slot) = self.branches.iter_mut().find(|(k, _)| k == name) {
            slot.1 = sha.to_owned();
        } else {
            self.branches.push((name.to_owned(), sha.to_owned()));
        }
    }

    /// TS `repo.files.set(path, text)`.
    pub fn set_file(&mut self, path: &str, text: &str) {
        if let Some(slot) = self.files.iter_mut().find(|(k, _)| k == path) {
            slot.1 = text.to_owned();
        } else {
            self.files.push((path.to_owned(), text.to_owned()));
        }
    }

    fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    fn label(&self, id: u64) -> Option<&FakeLabel> {
        self.labels.iter().find(|l| l.id == id)
    }
}

/// Options of [`FakeGitea::add_repo`].
#[derive(Debug, Clone, Default)]
pub struct RepoOptions {
    pub private: bool,
    pub parent: Option<String>,
    pub description: Option<String>,
}

/// What [`FakeGitea::add_pull`] sets; everything else gets the TS defaults.
#[derive(Debug, Clone, Default)]
pub struct PullSpec {
    pub number: Option<u64>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<String>,
    pub merged: bool,
    pub merged_at: Option<String>,
    pub user: Option<String>,
    pub head_ref: Option<String>,
    pub head_sha: Option<String>,
    pub head_repo: Option<String>,
    pub base_ref: Option<String>,
    pub labels: Vec<u64>,
    pub assignees: Vec<String>,
    pub reviewers: Vec<String>,
    pub mergeable: Option<bool>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub diff: Option<String>,
    pub reviews: Vec<FakeReview>,
}

impl PullSpec {
    pub fn number(n: u64) -> Self {
        Self {
            number: Some(n),
            ..Self::default()
        }
    }

    pub fn title(mut self, t: &str) -> Self {
        self.title = Some(t.to_owned());
        self
    }

    pub fn body(mut self, b: &str) -> Self {
        self.body = Some(b.to_owned());
        self
    }

    pub fn closed(mut self) -> Self {
        self.state = Some("closed".to_owned());
        self
    }

    pub fn merged(mut self, at: &str) -> Self {
        self.state = Some("closed".to_owned());
        self.merged = true;
        self.merged_at = Some(at.to_owned());
        self
    }

    pub fn user(mut self, u: &str) -> Self {
        self.user = Some(u.to_owned());
        self
    }

    pub fn head(mut self, r: &str) -> Self {
        self.head_ref = Some(r.to_owned());
        self
    }

    pub fn head_repo(mut self, slug: &str) -> Self {
        self.head_repo = Some(slug.to_owned());
        self
    }

    pub fn assignees(mut self, a: &[&str]) -> Self {
        self.assignees = a.iter().map(|s| (*s).to_owned()).collect();
        self
    }

    pub fn reviewers(mut self, r: &[&str]) -> Self {
        self.reviewers = r.iter().map(|s| (*s).to_owned()).collect();
        self
    }

    pub fn mergeable(mut self, m: bool) -> Self {
        self.mergeable = Some(m);
        self
    }

    pub fn diff(mut self, d: &str) -> Self {
        self.diff = Some(d.to_owned());
        self
    }

    pub fn reviews(mut self, r: Vec<FakeReview>) -> Self {
        self.reviews = r;
        self
    }
}

/// What [`FakeGitea::add_issue`] sets.
#[derive(Debug, Clone, Default)]
pub struct IssueSpec {
    pub number: Option<u64>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<String>,
    pub user: Option<String>,
    pub labels: Vec<u64>,
    pub assignees: Vec<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl IssueSpec {
    pub fn number(n: u64) -> Self {
        Self {
            number: Some(n),
            ..Self::default()
        }
    }

    pub fn title(mut self, t: &str) -> Self {
        self.title = Some(t.to_owned());
        self
    }

    pub fn body(mut self, b: &str) -> Self {
        self.body = Some(b.to_owned());
        self
    }

    pub fn closed(mut self) -> Self {
        self.state = Some("closed".to_owned());
        self
    }

    pub fn user(mut self, u: &str) -> Self {
        self.user = Some(u.to_owned());
        self
    }

    pub fn labels(mut self, l: &[u64]) -> Self {
        self.labels = l.to_vec();
        self
    }

    pub fn assignees(mut self, a: &[&str]) -> Self {
        self.assignees = a.iter().map(|s| (*s).to_owned()).collect();
        self
    }
}

type PathMatcher = Box<dyn Fn(&str, &str) -> bool + Send>;

/// An injected failure for requests whose method and path match (TS `failPaths`).
pub struct FailPath {
    pub matcher: PathMatcher,
    pub status: u16,
    pub message: Option<String>,
    pub times: u32,
}

impl FailPath {
    /// Fails `times` requests for which `matcher(method, pathname)` holds.
    pub fn new(
        matcher: impl Fn(&str, &str) -> bool + Send + 'static,
        status: u16,
        times: u32,
    ) -> Self {
        Self {
            matcher: Box::new(matcher),
            status,
            message: None,
            times,
        }
    }

    pub fn message(mut self, m: &str) -> Self {
        self.message = Some(m.to_owned());
        self
    }
}

/// The mutable world.
pub struct State {
    pub users: Vec<FakeUser>,
    pub repos: Vec<FakeRepo>,
    /// Every request as `METHOD path` (without query).
    pub log: Vec<String>,
    pub requests: Vec<HttpRequest>,
    /// When set, the next request is answered with 429 and this `Retry-After` (seconds).
    pub rate_limit_next: Option<u64>,
    pub fail_paths: Vec<FailPath>,
    /// Largest page the server serves (`MAX_RESPONSE_ITEMS`).
    pub max_items: usize,
    pub keys: Vec<(u64, String, String)>,
    seq: u64,
    label_seq: u64,
    review_seq: u64,
    key_seq: u64,
}

pub fn fake_sha(n: u64) -> String {
    format!("{n:040x}")
}

fn json_response(status: u16, body: &Value, extra: Vec<(String, String)>) -> FakeResponse {
    let mut headers = vec![(
        "content-type".to_owned(),
        "application/json;charset=utf-8".to_owned(),
    )];
    headers.extend(extra);
    FakeResponse {
        status,
        headers,
        body: body.to_string(),
    }
}

fn problem(status: u16, message: &str) -> FakeResponse {
    json_response(
        status,
        &json!({ "message": message, "url": "https://example.invalid/api/swagger" }),
        Vec::new(),
    )
}

fn problem_with(status: u16, message: &str, errors: &[&str]) -> FakeResponse {
    json_response(
        status,
        &json!({ "message": message, "url": "https://example.invalid/api/swagger", "errors": errors }),
        Vec::new(),
    )
}

fn text_response(text: &str) -> FakeResponse {
    FakeResponse {
        status: 200,
        headers: vec![(
            "content-type".to_owned(),
            "text/plain; charset=utf-8".to_owned(),
        )],
        body: text.to_owned(),
    }
}

fn decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn str_of<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key).and_then(Value::as_str)
}

fn strings(body: &Value, key: &str) -> Vec<String> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn ids(body: &Value, key: &str) -> Vec<u64> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default()
}

fn query(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// JavaScript `Number(text) || fallback` for the page parameters.
fn number_or(text: Option<String>, fallback: usize) -> usize {
    text.and_then(|t| t.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n != 0.0)
        .map_or(fallback, |n| {
            if n < 1.0 {
                0
            } else {
                // Truncation of the fake's page numbers is fine.
                n as usize
            }
        })
}

/// The in-memory server; clones of the `Arc` share it.
pub struct FakeGitea {
    pub host: String,
    pub origin: String,
    state: Mutex<State>,
}

impl FakeGitea {
    pub fn new(host: &str) -> Self {
        Self::with_origin(host, &format!("https://{host}"))
    }

    pub fn with_origin(host: &str, origin: &str) -> Self {
        Self {
            host: host.to_owned(),
            origin: origin.to_owned(),
            state: Mutex::new(State {
                users: Vec::new(),
                repos: Vec::new(),
                log: Vec::new(),
                requests: Vec::new(),
                rate_limit_next: None,
                fail_paths: Vec::new(),
                max_items: 50,
                keys: Vec::new(),
                seq: 1000,
                label_seq: 1,
                review_seq: 1,
                key_seq: 1,
            }),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add_user(&self, login: &str, token: &str) {
        let mut s = self.state();
        let id = s.users.len() as u64 + 1;
        s.users.push(FakeUser {
            login: login.to_owned(),
            token: token.to_owned(),
            id,
        });
    }

    /// Adds a repository and returns its key (`owner/name`).
    pub fn add_repo(&self, owner: &str, name: &str, opts: RepoOptions) -> String {
        self.state().add_repo(owner, name, opts)
    }

    pub fn add_branch(&self, repo: &str, name: &str) -> String {
        let mut s = self.state();
        let sha = fake_sha(s.next_seq());
        s.repo_mut(repo).set_branch(name, &sha);
        sha
    }

    pub fn add_label(&self, repo: &str, name: &str) -> u64 {
        let mut s = self.state();
        let id = s.label_seq;
        s.label_seq += 1;
        s.repo_mut(repo).labels.push(FakeLabel {
            id,
            name: name.to_owned(),
        });
        id
    }

    pub fn add_pull(&self, repo: &str, spec: PullSpec) -> FakePull {
        self.state().add_pull(repo, spec)
    }

    pub fn add_issue(&self, repo: &str, spec: IssueSpec) -> FakeIssue {
        self.state().add_issue(repo, spec)
    }

    /// Runs `f` on the repository with key `repo`.
    pub fn with_repo<R>(&self, repo: &str, f: impl FnOnce(&mut FakeRepo) -> R) -> R {
        f(self.state().repo_mut(repo))
    }

    /// A copy of the repository with key `repo`.
    pub fn repo(&self, repo: &str) -> FakeRepo {
        self.with_repo(repo, |r| r.clone())
    }

    pub fn set_rate_limit_next(&self, seconds: u64) {
        self.state().rate_limit_next = Some(seconds);
    }

    pub fn fail(&self, f: FailPath) {
        self.state().fail_paths.push(f);
    }

    pub fn requests(&self) -> Vec<HttpRequest> {
        self.state().requests.clone()
    }

    // -------------------------------------------------------------------------------------------
    // Request handling
    // -------------------------------------------------------------------------------------------

    pub fn handle(&self, req: &HttpRequest) -> FakeResponse {
        let mut s = self.state();
        s.requests.push(req.clone());
        let Ok(url) = Url::parse(&req.url) else {
            return problem(400, "bad url");
        };
        let method = req.method.as_str();
        s.log.push(format!("{method} {}", url.path()));
        let own = Url::parse(&self.origin).ok();
        let own_origin = own
            .as_ref()
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        if url.origin().ascii_serialization() != own_origin {
            return problem(
                404,
                &format!("unknown origin {}", url.origin().ascii_serialization()),
            );
        }
        if let Some(seconds) = s.rate_limit_next.take() {
            return FakeResponse {
                status: 429,
                headers: vec![
                    ("retry-after".to_owned(), seconds.to_string()),
                    ("content-type".to_owned(), "application/json".to_owned()),
                ],
                body: json!({ "message": "rate limit exceeded" }).to_string(),
            };
        }
        let probe = url.path().to_owned();
        if let Some(f) = s
            .fail_paths
            .iter_mut()
            .find(|f| f.times > 0 && (f.matcher)(method, &probe))
        {
            f.times -= 1;
            let message = f
                .message
                .clone()
                .unwrap_or_else(|| "injected failure".into());
            return problem(f.status, &message);
        }
        let prefix = own
            .as_ref()
            .map(|u| u.path().trim_end_matches('/').to_owned())
            .unwrap_or_default();
        let api_root = format!("{prefix}/api/v1");
        let Some(path) = url
            .path()
            .strip_prefix(&api_root)
            .filter(|p| p.starts_with('/'))
        else {
            return problem(404, "not an API path");
        };
        let path = path.to_owned();
        let me = match header(req, "authorization") {
            None => None,
            Some(h) => {
                let token = h.strip_prefix("token ").filter(|t| !t.is_empty());
                match s.users.iter().find(|u| Some(u.token.as_str()) == token) {
                    Some(u) => Some(u.clone()),
                    None => return problem(401, "user does not exist [uid: 0, name: ]"),
                }
            }
        };
        let body = match &req.body {
            None => Value::Object(Map::new()),
            Some(b) => {
                let text = match b {
                    HttpBody::Text(t) => t.clone(),
                    HttpBody::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
                };
                match serde_json::from_str::<Value>(&text) {
                    Ok(v) if v.is_object() || v.is_array() => v,
                    _ => return problem(400, "invalid body"),
                }
            }
        };
        let seg: Vec<String> = path
            .split('/')
            .filter(|p| !p.is_empty())
            .map(decode_component)
            .collect();
        s.route(
            &self.origin,
            &self.host,
            method,
            &seg,
            &url,
            me.as_ref(),
            &body,
        )
    }
}

fn header(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| match v {
            HeaderValue::Plain(p) => p.clone(),
            HeaderValue::Secret(s) => s.expose().to_owned(),
        })
}

impl State {
    fn next_seq(&mut self) -> u64 {
        let n = self.seq;
        self.seq += 1;
        n
    }

    fn find_index(&self, key: &str) -> Option<usize> {
        let key = key.to_lowercase();
        self.repos
            .iter()
            .position(|r| r.slug().to_lowercase() == key)
    }

    pub fn repo_mut(&mut self, key: &str) -> &mut FakeRepo {
        let i = self
            .find_index(key)
            .unwrap_or_else(|| panic!("no repository {key}"));
        &mut self.repos[i]
    }

    fn repo_by_slug(&self, slug: &str) -> Option<&FakeRepo> {
        self.find_index(slug).map(|i| &self.repos[i])
    }

    fn add_repo(&mut self, owner: &str, name: &str, opts: RepoOptions) -> String {
        let main = fake_sha(self.next_seq());
        let repo = FakeRepo {
            owner: owner.to_owned(),
            name: name.to_owned(),
            private: opts.private,
            description: opts.description.unwrap_or_default(),
            default_branch: "main".to_owned(),
            parent: opts.parent,
            branches: vec![("main".to_owned(), main)],
            labels: Vec::new(),
            pulls: Vec::new(),
            issues: Vec::new(),
            statuses: BTreeMap::new(),
            files: Vec::new(),
            updated_at: "2024-03-01T10:00:00Z".to_owned(),
        };
        let key = format!("{owner}/{name}");
        match self.find_index(&key) {
            Some(i) => self.repos[i] = repo,
            None => self.repos.push(repo),
        }
        key
    }

    fn add_pull(&mut self, repo: &str, p: PullSpec) -> FakePull {
        let number = match p.number {
            Some(n) => n,
            None => self.next_seq(),
        };
        let head_ref = p.head_ref.unwrap_or_else(|| format!("feature-{number}"));
        let sha = match p.head_sha {
            Some(sha) => sha,
            None => {
                let sha = fake_sha(self.next_seq());
                self.repo_mut(repo).set_branch(&head_ref, &sha);
                sha
            }
        };
        let default_user = self
            .users
            .first()
            .map_or_else(|| "ghost".to_owned(), |u| u.login.clone());
        let r = self.repo_mut(repo);
        let pull = FakePull {
            number,
            title: p.title.unwrap_or_else(|| format!("Pull {number}")),
            body: p.body.unwrap_or_default(),
            state: p.state.unwrap_or_else(|| "open".to_owned()),
            merged: p.merged,
            merged_at: p.merged_at,
            merge_commit_sha: None,
            user: p.user.unwrap_or(default_user),
            head: FakeHead {
                ref_name: head_ref,
                sha,
                repo: Some(p.head_repo.unwrap_or_else(|| r.slug())),
            },
            base_ref: p.base_ref.unwrap_or_else(|| r.default_branch.clone()),
            base_sha: r.branch("main").map_or_else(|| fake_sha(1), str::to_owned),
            labels: p.labels,
            assignees: p.assignees,
            reviewers: p.reviewers,
            mergeable: p.mergeable.unwrap_or(true),
            created_at: p
                .created_at
                .unwrap_or_else(|| "2024-03-01T10:00:00Z".to_owned()),
            updated_at: p
                .updated_at
                .unwrap_or_else(|| "2024-03-02T10:00:00Z".to_owned()),
            diff: p.diff.unwrap_or_else(|| {
                format!(
                    "diff --git a/f{number}.txt b/f{number}.txt\nindex 0000000..1111111 100644\n--- a/f{number}.txt\n+++ b/f{number}.txt\n@@ -1 +1 @@\n-old\n+new\n"
                )
            }),
            reviews: p.reviews,
        };
        r.pulls.push(pull.clone());
        if number >= self.seq {
            self.seq = number + 1;
        }
        pull
    }

    fn add_issue(&mut self, repo: &str, i: IssueSpec) -> FakeIssue {
        let number = match i.number {
            Some(n) => n,
            None => self.next_seq(),
        };
        let default_user = self
            .users
            .first()
            .map_or_else(|| "ghost".to_owned(), |u| u.login.clone());
        let issue = FakeIssue {
            number,
            title: i.title.unwrap_or_else(|| format!("Issue {number}")),
            body: i.body.unwrap_or_default(),
            state: i.state.unwrap_or_else(|| "open".to_owned()),
            user: i.user.unwrap_or(default_user),
            labels: i.labels,
            assignees: i.assignees,
            created_at: i
                .created_at
                .unwrap_or_else(|| "2024-03-01T10:00:00Z".to_owned()),
            updated_at: i
                .updated_at
                .unwrap_or_else(|| "2024-03-02T10:00:00Z".to_owned()),
        };
        self.repo_mut(repo).issues.push(issue.clone());
        if number >= self.seq {
            self.seq = number + 1;
        }
        issue
    }

    fn can_see(repo: &FakeRepo, user: Option<&FakeUser>) -> bool {
        !repo.private || user.is_some_and(|u| u.login.to_lowercase() == repo.owner.to_lowercase())
    }

    fn is_user(&self, login: &str) -> bool {
        self.users.iter().any(|u| u.login == login)
    }

    fn user_json(&self, origin: &str, login: &str) -> Value {
        let id = self
            .users
            .iter()
            .find(|u| u.login == login)
            .map_or(99, |u| u.id);
        let mut chars = login.chars();
        let full = match chars.next() {
            Some(first) => format!("{}{} Example", first.to_uppercase(), chars.as_str()),
            None => " Example".to_owned(),
        };
        json!({
            "id": id,
            "login": login,
            "username": login,
            "full_name": full,
            "avatar_url": format!("{origin}/avatars/{login}"),
        })
    }

    fn repo_json(&self, origin: &str, host: &str, r: &FakeRepo) -> Value {
        let slug = r.slug();
        let parent = r
            .parent
            .as_deref()
            .and_then(|p| self.repo_by_slug(p))
            .map(|p| {
                let mut p = p.clone();
                p.parent = None;
                self.repo_json(origin, host, &p)
            });
        json!({
            "id": 1,
            "owner": self.user_json(origin, &r.owner),
            "name": r.name,
            "full_name": slug,
            "description": r.description,
            "private": r.private,
            "fork": r.parent.is_some(),
            "parent": parent,
            "empty": false,
            "default_branch": r.default_branch,
            "html_url": format!("{origin}/{slug}"),
            "clone_url": format!("{origin}/{slug}.git"),
            "ssh_url": format!("git@{host}:{slug}.git"),
            "updated_at": r.updated_at,
        })
    }

    fn side_json(&self, origin: &str, host: &str, r: &str, sha: &str, slug: Option<&str>) -> Value {
        let repo = slug.and_then(|s| self.repo_by_slug(s));
        json!({
            "label": r,
            "ref": r,
            "sha": sha,
            "repo_id": if repo.is_some() { 1 } else { 0 },
            "repo": repo.map(|x| self.repo_json(origin, host, x)),
        })
    }

    fn labels_json(r: &FakeRepo, ids: &[u64]) -> Value {
        Value::Array(
            ids.iter()
                .filter_map(|id| r.label(*id))
                .map(|l| json!({ "id": l.id, "name": l.name }))
                .collect(),
        )
    }

    fn users_json(&self, origin: &str, logins: &[String]) -> Value {
        if logins.is_empty() {
            Value::Null
        } else {
            Value::Array(logins.iter().map(|l| self.user_json(origin, l)).collect())
        }
    }

    fn pull_json(&self, origin: &str, host: &str, r: &FakeRepo, p: &FakePull) -> Value {
        let slug = r.slug();
        json!({
            "id": p.number + 10_000,
            "number": p.number,
            "user": self.user_json(origin, &p.user),
            "title": p.title,
            "body": p.body,
            "labels": Self::labels_json(r, &p.labels),
            "state": p.state,
            "is_locked": false,
            "comments": 0,
            "html_url": format!("{origin}/{slug}/pulls/{}", p.number),
            "diff_url": format!("{origin}/{slug}/pulls/{}.diff", p.number),
            "assignee": p.assignees.first().map(|a| self.user_json(origin, a)),
            "assignees": self.users_json(origin, &p.assignees),
            "requested_reviewers": self.users_json(origin, &p.reviewers),
            "mergeable": p.mergeable,
            "merged": p.merged,
            "merged_at": p.merged_at,
            "merge_commit_sha": p.merge_commit_sha,
            "created_at": p.created_at,
            "updated_at": p.updated_at,
            "closed_at": if p.state == "closed" { Some(&p.updated_at) } else { None },
            "due_date": null,
            "base": self.side_json(origin, host, &p.base_ref, &p.base_sha, Some(&slug)),
            "head": self.side_json(origin, host, &p.head.ref_name, &p.head.sha, p.head.repo.as_deref()),
        })
    }

    fn issue_json(&self, origin: &str, r: &FakeRepo, i: &FakeIssue) -> Value {
        let slug = r.slug();
        json!({
            "id": i.number + 20_000,
            "number": i.number,
            "user": self.user_json(origin, &i.user),
            "title": i.title,
            "body": i.body,
            "labels": Self::labels_json(r, &i.labels),
            "state": i.state,
            "assignees": self.users_json(origin, &i.assignees),
            "html_url": format!("{origin}/{slug}/issues/{}", i.number),
            "created_at": i.created_at,
            "updated_at": i.updated_at,
            "closed_at": if i.state == "closed" { Some(&i.updated_at) } else { None },
            "pull_request": null,
            "repository": { "full_name": slug },
        })
    }

    fn page(&self, url: &Url, items: Vec<Value>) -> FakeResponse {
        let limit = number_or(query(url, "limit"), 30).min(self.max_items);
        let page = number_or(query(url, "page"), 1).max(1);
        let start = ((page - 1) * limit).min(items.len());
        let end = (page * limit).min(items.len());
        let slice = items.get(start..end).unwrap_or_default().to_vec();
        let mut headers = vec![("x-total-count".to_owned(), items.len().to_string())];
        if page * limit < items.len() {
            let mut next = url.clone();
            let mut pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
            for (key, value) in [
                ("page", (page + 1).to_string()),
                ("limit", limit.to_string()),
            ] {
                // TS `searchParams.set`: the first occurrence is replaced, later ones removed.
                let mut seen = false;
                pairs.retain_mut(|(k, v)| {
                    if k != key {
                        return true;
                    }
                    if seen {
                        return false;
                    }
                    seen = true;
                    v.clone_from(&value);
                    true
                });
                if !seen {
                    pairs.push((key.to_owned(), value));
                }
            }
            next.query_pairs_mut().clear().extend_pairs(pairs);
            headers.push((
                "link".to_owned(),
                format!("<{next}>; rel=\"next\", <{next}>; rel=\"last\""),
            ));
        }
        json_response(200, &Value::Array(slice), headers)
    }

    #[allow(clippy::too_many_arguments)]
    fn route(
        &mut self,
        origin: &str,
        host: &str,
        method: &str,
        seg: &[String],
        url: &Url,
        me: Option<&FakeUser>,
        body: &Value,
    ) -> FakeResponse {
        let s = |i: usize| seg.get(i).map(String::as_str);
        let (a, b, c, d) = (s(0), s(1), s(2), s(3));
        let unauthorized = || problem(401, "token is required");

        if a == Some("user") && b.is_none() && method == "GET" {
            return match me {
                None => unauthorized(),
                Some(me) => json_response(200, &self.user_json(origin, &me.login), Vec::new()),
            };
        }

        if a == Some("user") && b == Some("repos") {
            let Some(me) = me else {
                return unauthorized();
            };
            if method == "GET" {
                let mine = self.repos.iter().filter(|r| r.owner == me.login);
                let orgs = self
                    .repos
                    .iter()
                    .filter(|r| r.owner != me.login && !r.private);
                let items = mine
                    .chain(orgs)
                    .map(|r| self.repo_json(origin, host, r))
                    .collect();
                return self.page(url, items);
            }
            if method == "POST" {
                return self.create_repo(origin, host, &me.login.clone(), body);
            }
        }

        if a == Some("user") && b == Some("keys") && method == "POST" {
            if me.is_none() {
                return unauthorized();
            }
            let key = str_of(body, "key").unwrap_or_default().to_owned();
            let title = str_of(body, "title").unwrap_or_default().to_owned();
            if title.is_empty() || key.is_empty() {
                return problem(422, "Validation Error");
            }
            if self.keys.iter().any(|(_, _, k)| *k == key) {
                return problem(422, "Key content has been used as non-deploy key");
            }
            let id = self.key_seq;
            self.key_seq += 1;
            self.keys.push((id, title.clone(), key.clone()));
            return json_response(
                201,
                &json!({ "id": id, "title": title, "key": key, "read_only": false }),
                Vec::new(),
            );
        }

        if a == Some("orgs")
            && let Some(org) = b
            && c == Some("repos")
        {
            if !self.is_user(org) && !self.repos.iter().any(|r| r.owner == org) {
                return problem(404, "GetOrgByName");
            }
            if self.is_user(org) {
                return problem(404, "GetOrgByName");
            }
            if method == "GET" {
                let items = self
                    .repos
                    .iter()
                    .filter(|r| r.owner == org && Self::can_see(r, me))
                    .map(|r| self.repo_json(origin, host, r))
                    .collect();
                return self.page(url, items);
            }
            if method == "POST" {
                if me.is_none() {
                    return unauthorized();
                }
                return self.create_repo(origin, host, org, body);
            }
        }
        if a == Some("orgs")
            && let Some(org) = b
            && c == Some("labels")
        {
            if self.is_user(org) {
                return problem(404, "GetOrgByName");
            }
            return json_response(200, &json!([]), Vec::new());
        }
        if a == Some("users")
            && let Some(user) = b
            && c == Some("repos")
            && method == "GET"
        {
            if !self.is_user(user) {
                return problem(404, "GetUserByName");
            }
            let items = self
                .repos
                .iter()
                .filter(|r| r.owner == user && Self::can_see(r, me))
                .map(|r| self.repo_json(origin, host, r))
                .collect();
            return self.page(url, items);
        }

        if a == Some("repos") && b == Some("search") && method == "GET" {
            let q = query(url, "q").unwrap_or_default().to_lowercase();
            let items = self
                .repos
                .iter()
                .filter(|r| {
                    Self::can_see(r, me)
                        && (r.name.to_lowercase().contains(&q)
                            || r.description.to_lowercase().contains(&q))
                })
                .map(|r| self.repo_json(origin, host, r))
                .collect();
            let mut r = self.page(url, items);
            let data: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
            r.body = json!({ "ok": true, "data": data }).to_string();
            return r;
        }

        let (Some("repos"), Some(owner), Some(name)) = (a, b, c) else {
            return problem(404, "unknown route");
        };
        let Some(index) = self
            .find_index(&format!("{owner}/{name}"))
            .filter(|i| Self::can_see(&self.repos[*i], me))
        else {
            return problem(404, "GetRepositoryByOwnerAndName");
        };
        let rest = [s(4), s(5), s(6)];

        if d.is_none() && method == "GET" {
            return json_response(
                200,
                &self.repo_json(origin, host, &self.repos[index]),
                Vec::new(),
            );
        }
        if d == Some("forks") {
            return self.forks(origin, host, method, index, url, me, body);
        }
        if d == Some("labels") && method == "GET" {
            let items = self.repos[index]
                .labels
                .iter()
                .map(|l| json!({ "id": l.id, "name": l.name }))
                .collect();
            return self.page(url, items);
        }
        if d == Some("pulls") {
            return self.pulls(origin, host, method, index, rest, url, me, body);
        }
        if d == Some("issues") {
            return self.issues(origin, host, method, index, rest, url, me, body);
        }
        if d == Some("commits")
            && seg.last().map(String::as_str) == Some("status")
            && method == "GET"
        {
            let reference = seg
                .get(4..seg.len() - 1)
                .map(|p| p.join("/"))
                .unwrap_or_default();
            let repo = &self.repos[index];
            let sha = repo.branch(&reference).map(str::to_owned).or_else(|| {
                (reference.len() == 40
                    && reference
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
                .then(|| reference.clone())
            });
            let Some(sha) = sha else {
                return problem(404, "GetCommit");
            };
            let statuses = repo.statuses.get(&sha).cloned().unwrap_or_default();
            let combined = if statuses.is_empty() {
                String::new()
            } else {
                ["error", "failure", "warning", "pending"]
                    .into_iter()
                    .find(|st| statuses.iter().any(|x| x.status == *st))
                    .unwrap_or("success")
                    .to_owned()
            };
            let list: Vec<Value> = statuses
                .iter()
                .map(|x| {
                    let mut v = json!({ "context": x.context, "status": x.status });
                    if let Some(t) = &x.target_url {
                        v["target_url"] = json!(t);
                    }
                    if let Some(t) = &x.description {
                        v["description"] = json!(t);
                    }
                    v
                })
                .collect();
            return json_response(
                200,
                &json!({
                    "state": combined,
                    "sha": sha,
                    "total_count": statuses.len(),
                    "statuses": list,
                    "commit_url": format!("{origin}/api/v1/repos/{}/commits/{sha}", repo.slug()),
                }),
                Vec::new(),
            );
        }
        if d == Some("contents") && method == "GET" {
            let dir = seg.get(4..).map(|p| p.join("/")).unwrap_or_default();
            return Self::contents(&self.repos[index], &dir);
        }
        if d == Some("raw") && method == "GET" {
            let file = seg.get(4..).map(|p| p.join("/")).unwrap_or_default();
            return match self.repos[index].files.iter().find(|(k, _)| *k == file) {
                None => problem(404, "GetContentsOrList"),
                Some((_, text)) => text_response(text),
            };
        }
        problem(404, "unknown route")
    }

    fn contents(repo: &FakeRepo, dir: &str) -> FakeResponse {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut entries: Vec<(String, Value)> = Vec::new();
        for (path, _) in &repo.files {
            let Some(rel) = path.strip_prefix(&prefix) else {
                continue;
            };
            let (name, kind) = match rel.find('/') {
                None => (rel, "file"),
                Some(i) => (&rel[..i], "dir"),
            };
            let entry = json!({ "name": name, "path": format!("{prefix}{name}"), "type": kind });
            if let Some(slot) = entries.iter_mut().find(|(k, _)| k == name) {
                slot.1 = entry;
            } else {
                entries.push((name.to_owned(), entry));
            }
        }
        if entries.is_empty() && !dir.is_empty() {
            return problem(404, "GetContentsOrList");
        }
        json_response(
            200,
            &Value::Array(entries.into_iter().map(|(_, v)| v).collect()),
            Vec::new(),
        )
    }

    fn create_repo(&mut self, origin: &str, host: &str, owner: &str, body: &Value) -> FakeResponse {
        let name = str_of(body, "name").unwrap_or_default();
        if name.is_empty() {
            return problem_with(422, "Validation Error", &["Name cannot be empty"]);
        }
        if self.find_index(&format!("{owner}/{name}")).is_some() {
            return problem(409, "The repository with the same name already exists.");
        }
        let key = self.add_repo(
            owner,
            name,
            RepoOptions {
                private: body.get("private").and_then(Value::as_bool) == Some(true),
                description: str_of(body, "description").map(str::to_owned),
                parent: None,
            },
        );
        let i = self.find_index(&key).unwrap_or_default();
        json_response(
            201,
            &self.repo_json(origin, host, &self.repos[i]),
            Vec::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn forks(
        &mut self,
        origin: &str,
        host: &str,
        method: &str,
        index: usize,
        url: &Url,
        me: Option<&FakeUser>,
        body: &Value,
    ) -> FakeResponse {
        let slug = self.repos[index].slug();
        if method == "GET" {
            let items = self
                .repos
                .iter()
                .filter(|r| {
                    r.parent.as_deref().map(str::to_lowercase) == Some(slug.to_lowercase())
                        && Self::can_see(r, me)
                })
                .map(|r| self.repo_json(origin, host, r))
                .collect();
            return self.page(url, items);
        }
        let Some(me) = me else {
            return problem(401, "token is required");
        };
        let owner = str_of(body, "organization").unwrap_or(&me.login).to_owned();
        let name =
            str_of(body, "name").map_or_else(|| self.repos[index].name.clone(), str::to_owned);
        if self.find_index(&format!("{owner}/{name}")).is_some() {
            return problem(409, "The repository with the same name already exists.");
        }
        let branches = self.repos[index].branches.clone();
        let key = self.add_repo(
            &owner,
            &name,
            RepoOptions {
                parent: Some(slug),
                ..RepoOptions::default()
            },
        );
        let fork = self.repo_mut(&key);
        for (k, v) in branches {
            fork.set_branch(&k, &v);
        }
        let i = self.find_index(&key).unwrap_or_default();
        json_response(
            202,
            &self.repo_json(origin, host, &self.repos[i]),
            Vec::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn pulls(
        &mut self,
        origin: &str,
        host: &str,
        method: &str,
        index: usize,
        rest: [Option<&str>; 3],
        url: &Url,
        me: Option<&FakeUser>,
        body: &Value,
    ) -> FakeResponse {
        let [num_part, sub, _] = rest;
        let Some(num_part) = num_part else {
            if method == "GET" {
                let state = query(url, "state").unwrap_or_else(|| "open".to_owned());
                let poster = query(url, "poster");
                let repo = &self.repos[index];
                let mut list: Vec<&FakePull> = repo
                    .pulls
                    .iter()
                    .filter(|p| state == "all" || p.state == state)
                    .filter(|p| {
                        poster
                            .as_ref()
                            .is_none_or(|x| p.user.to_lowercase() == x.to_lowercase())
                    })
                    .collect();
                list.sort_by(|x, y| y.number.cmp(&x.number));
                let items = list
                    .into_iter()
                    .map(|p| self.pull_json(origin, host, repo, p))
                    .collect();
                return self.page(url, items);
            }
            if method == "POST" {
                return match me {
                    None => problem(401, "token is required"),
                    Some(me) => self.create_pull(origin, host, index, me, body),
                };
            }
            return problem(405, "method not allowed");
        };
        let is_diff = num_part.ends_with(".diff");
        let number = num_part
            .strip_suffix(".diff")
            .unwrap_or(num_part)
            .parse::<u64>()
            .ok();
        let Some(pi) = self.repos[index]
            .pulls
            .iter()
            .position(|p| Some(p.number) == number)
        else {
            return problem(404, "GetPullRequestByIndex");
        };
        let number = self.repos[index].pulls[pi].number;
        if is_diff {
            return text_response(&self.repos[index].pulls[pi].diff);
        }
        if sub.is_none() {
            if method == "GET" {
                let repo = &self.repos[index];
                return json_response(
                    200,
                    &self.pull_json(origin, host, repo, &repo.pulls[pi]),
                    Vec::new(),
                );
            }
            if method == "PATCH" {
                if me.is_none() {
                    return problem(401, "token is required");
                }
                if let Some(st) = str_of(body, "state").filter(|s| *s == "open" || *s == "closed") {
                    self.repos[index].pulls[pi].state = st.to_owned();
                }
                let repo = &self.repos[index];
                return json_response(
                    201,
                    &self.pull_json(origin, host, repo, &repo.pulls[pi]),
                    Vec::new(),
                );
            }
        }
        let slug = self.repos[index].slug();
        if sub == Some("reviews") {
            if method == "GET" {
                let pull = &self.repos[index].pulls[pi];
                let list: Vec<Value> = pull
                    .reviews
                    .iter()
                    .map(|r| {
                        json!({
                            "id": r.id,
                            "state": r.state,
                            "dismissed": r.dismissed,
                            "user": self.user_json(origin, &r.user),
                            "html_url": format!("{origin}/{slug}/pulls/{number}#review-{}", r.id),
                        })
                    })
                    .collect();
                return json_response(200, &Value::Array(list), Vec::new());
            }
            if method == "POST" {
                let Some(me) = me else {
                    return problem(401, "token is required");
                };
                let event = body.get("event").and_then(Value::as_str);
                if self.repos[index].pulls[pi].user == me.login && event == Some("APPROVED") {
                    return problem(422, "approve your own pull is not allowed");
                }
                let text = str_of(body, "body").unwrap_or_default().to_owned();
                let comments = body
                    .get("comments")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                if event == Some("COMMENT") && text.is_empty() && comments == 0 {
                    return problem(422, "review content cannot be empty");
                }
                let id = self.review_seq;
                self.review_seq += 1;
                let state = match body.get("event") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => "undefined".to_owned(),
                };
                self.repos[index].pulls[pi].reviews.push(FakeReview {
                    id,
                    state: state.clone(),
                    user: me.login.clone(),
                    dismissed: false,
                });
                return json_response(
                    200,
                    &json!({
                        "id": id,
                        "state": state,
                        "html_url": format!("{origin}/{slug}/pulls/{number}#review-{id}"),
                        "body": text,
                    }),
                    Vec::new(),
                );
            }
        }
        if sub == Some("requested_reviewers") && method == "POST" {
            if me.is_none() {
                return problem(401, "token is required");
            }
            let names: Vec<Value> = body
                .get("reviewers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for n in &names {
                let Some(n) = n.as_str().filter(|n| self.is_user(n)) else {
                    let shown = n.as_str().map_or_else(|| n.to_string(), str::to_owned);
                    return problem(404, &format!("user does not exist [name: {shown}]"));
                };
                if n == self.repos[index].pulls[pi].user {
                    return problem(422, "the pull request author cannot review");
                }
            }
            let pull = &mut self.repos[index].pulls[pi];
            for n in names.iter().filter_map(Value::as_str) {
                if !pull.reviewers.iter().any(|r| r == n) {
                    pull.reviewers.push(n.to_owned());
                }
            }
            return json_response(201, &json!([]), Vec::new());
        }
        if sub == Some("merge") && method == "POST" {
            if me.is_none() {
                return problem(401, "token is required");
            }
            return self.merge(index, pi, body);
        }
        problem(404, "unknown route")
    }

    fn create_pull(
        &mut self,
        origin: &str,
        host: &str,
        index: usize,
        me: &FakeUser,
        body: &Value,
    ) -> FakeResponse {
        let title = str_of(body, "title").unwrap_or_default().to_owned();
        if title.trim().is_empty() {
            return problem_with(422, "Validation Error", &["Title cannot be empty"]);
        }
        let head_raw = str_of(body, "head").unwrap_or_default().to_owned();
        let base = str_of(body, "base").unwrap_or_default().to_owned();
        let slug = self.repos[index].slug();
        if let Some((owner, head_ref)) = head_raw.split_once(':') {
            let Some(fork) = self.repos.iter().find(|r| {
                r.owner == owner
                    && r.parent.as_deref().map(str::to_lowercase) == Some(slug.to_lowercase())
            }) else {
                return problem(404, "GetRepositoryByOwnerAndName");
            };
            let head_repo = fork.slug();
            let sha = fork.branch(head_ref).map(str::to_owned);
            let Some(sha) = sha.filter(|_| self.repos[index].has_branch(&base)) else {
                return problem(404, "GetBranch");
            };
            return self.finish_pull(
                origin, host, index, me, body, &title, head_ref, &head_repo, &sha, &base,
            );
        }
        let head_ref = head_raw;
        let sha = self.repos[index].branch(&head_ref).map(str::to_owned);
        let Some(sha) = sha.filter(|_| self.repos[index].has_branch(&base)) else {
            return problem(404, "GetBranch");
        };
        if head_ref == base {
            return problem(422, "head and base are the same");
        }
        self.finish_pull(
            origin, host, index, me, body, &title, &head_ref, &slug, &sha, &base,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_pull(
        &mut self,
        origin: &str,
        host: &str,
        index: usize,
        me: &FakeUser,
        body: &Value,
        title: &str,
        head_ref: &str,
        head_repo: &str,
        sha: &str,
        base: &str,
    ) -> FakeResponse {
        if self.repos[index].pulls.iter().any(|p| {
            p.state == "open"
                && p.head.ref_name == head_ref
                && p.head.repo.as_deref() == Some(head_repo)
                && p.base_ref == base
        }) {
            return problem(409, "pull request already exists for these targets");
        }
        let key = self.repos[index].slug();
        let pull = self.add_pull(
            &key,
            PullSpec {
                title: Some(title.to_owned()),
                body: Some(str_of(body, "body").unwrap_or_default().to_owned()),
                user: Some(me.login.clone()),
                head_ref: Some(head_ref.to_owned()),
                head_sha: Some(sha.to_owned()),
                head_repo: Some(head_repo.to_owned()),
                base_ref: Some(base.to_owned()),
                assignees: strings(body, "assignees"),
                labels: ids(body, "labels"),
                created_at: Some("2024-04-01T10:00:00Z".to_owned()),
                updated_at: Some("2024-04-01T10:00:00Z".to_owned()),
                ..PullSpec::default()
            },
        );
        let repo = &self.repos[index];
        json_response(201, &self.pull_json(origin, host, repo, &pull), Vec::new())
    }

    fn merge(&mut self, index: usize, pi: usize, body: &Value) -> FakeResponse {
        let seq = self.seq;
        let pull = &self.repos[index].pulls[pi];
        if pull.merged {
            return problem(405, "The pull request has already been merged.");
        }
        if pull.state == "closed" {
            return problem(405, "The pull request is closed.");
        }
        let t = pull.title.trim_start().to_ascii_lowercase();
        if t.starts_with("wip:") || t.starts_with("[wip]") {
            return problem(405, "This pull request is a work in progress");
        }
        if let Some(expected) = str_of(body, "head_commit_id").filter(|e| !e.is_empty())
            && pull.head.sha != expected
        {
            return problem(
                409,
                "Head commit does not match the expected head commit id",
            );
        }
        if !pull.mergeable {
            return problem(405, "Pull request is not mergeable");
        }
        let valid = [
            "merge",
            "rebase",
            "squash",
            "rebase-merge",
            "fast-forward-only",
        ];
        if !str_of(body, "Do").is_some_and(|d| valid.contains(&d)) {
            return problem_with(422, "Validation Error", &["Do: invalid"]);
        }
        self.seq += 1;
        let delete = body
            .get("delete_branch_after_merge")
            .and_then(Value::as_bool)
            == Some(true);
        let repo = &mut self.repos[index];
        let pull = &mut repo.pulls[pi];
        pull.merged = true;
        pull.state = "closed".to_owned();
        pull.merged_at = Some("2024-05-01T10:00:00Z".to_owned());
        pull.merge_commit_sha = Some(fake_sha(seq));
        let head_ref = pull.head.ref_name.clone();
        if delete {
            repo.branches.retain(|(k, _)| *k != head_ref);
        }
        FakeResponse {
            status: 200,
            headers: Vec::new(),
            body: String::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn issues(
        &mut self,
        origin: &str,
        host: &str,
        method: &str,
        index: usize,
        rest: [Option<&str>; 3],
        url: &Url,
        me: Option<&FakeUser>,
        body: &Value,
    ) -> FakeResponse {
        let [num_part, sub, _] = rest;
        let Some(num_part) = num_part else {
            if method == "GET" {
                let state = query(url, "state").unwrap_or_else(|| "open".to_owned());
                let q = query(url, "q").unwrap_or_default().to_lowercase();
                let labels: Vec<String> = query(url, "labels")
                    .unwrap_or_default()
                    .split(',')
                    .filter(|x| !x.is_empty())
                    .map(str::to_owned)
                    .collect();
                let created_by = query(url, "created_by");
                let assigned_by = query(url, "assigned_by");
                let repo = &self.repos[index];
                let mut list: Vec<&FakeIssue> = repo
                    .issues
                    .iter()
                    .filter(|i| state == "all" || i.state == state)
                    .filter(|i| {
                        q.is_empty()
                            || i.title.to_lowercase().contains(&q)
                            || i.body.to_lowercase().contains(&q)
                    })
                    .filter(|i| {
                        labels.iter().all(|l| {
                            i.labels
                                .iter()
                                .any(|id| repo.label(*id).is_some_and(|x| x.name == *l))
                        })
                    })
                    .filter(|i| created_by.as_ref().is_none_or(|c| i.user == *c))
                    .filter(|i| assigned_by.as_ref().is_none_or(|a| i.assignees.contains(a)))
                    .collect();
                list.sort_by(|x, y| y.number.cmp(&x.number));
                let mut items: Vec<Value> = list
                    .into_iter()
                    .map(|i| self.issue_json(origin, repo, i))
                    .collect();
                // Like the real server, `/issues` answers pull requests too unless
                // `type=issues`.
                if query(url, "type").as_deref() != Some("issues") {
                    for p in &repo.pulls {
                        let mut v = self.pull_json(origin, host, repo, p);
                        v["pull_request"] = json!({ "merged": p.merged });
                        items.push(v);
                    }
                }
                return self.page(url, items);
            }
            if method == "POST" {
                let Some(me) = me else {
                    return problem(401, "token is required");
                };
                let title = str_of(body, "title").unwrap_or_default().to_owned();
                if title.trim().is_empty() {
                    return problem_with(422, "Validation Error", &["Title cannot be empty"]);
                }
                let assignees = strings(body, "assignees");
                if let Some(bad) = assignees.iter().find(|a| !self.is_user(a)) {
                    return problem(422, &format!("user does not exist [name: {bad}]"));
                }
                let key = self.repos[index].slug();
                let issue = self.add_issue(
                    &key,
                    IssueSpec {
                        title: Some(title),
                        body: Some(str_of(body, "body").unwrap_or_default().to_owned()),
                        user: Some(me.login.clone()),
                        labels: ids(body, "labels"),
                        assignees,
                        created_at: Some("2024-04-01T10:00:00Z".to_owned()),
                        updated_at: Some("2024-04-01T10:00:00Z".to_owned()),
                        ..IssueSpec::default()
                    },
                );
                let repo = &self.repos[index];
                return json_response(201, &self.issue_json(origin, repo, &issue), Vec::new());
            }
            return problem(405, "method not allowed");
        };
        let number = num_part.parse::<u64>().ok();
        let repo = &self.repos[index];
        if let Some(p) = repo.pulls.iter().find(|p| Some(p.number) == number)
            && method == "GET"
        {
            let mut v = self.pull_json(origin, host, repo, p);
            v["pull_request"] = json!({ "merged": p.merged });
            return json_response(200, &v, Vec::new());
        }
        let Some(ii) = repo.issues.iter().position(|i| Some(i.number) == number) else {
            return problem(404, "GetIssueByID");
        };
        if sub.is_none() && method == "GET" {
            return json_response(
                200,
                &self.issue_json(origin, repo, &repo.issues[ii]),
                Vec::new(),
            );
        }
        if me.is_none() {
            return problem(401, "token is required");
        }
        if sub.is_none() && method == "PATCH" {
            let issue = &mut self.repos[index].issues[ii];
            if let Some(t) = str_of(body, "title") {
                issue.title = t.to_owned();
            }
            if let Some(b) = str_of(body, "body") {
                issue.body = b.to_owned();
            }
            if let Some(st) = str_of(body, "state").filter(|s| *s == "open" || *s == "closed") {
                issue.state = st.to_owned();
            }
            if body.get("assignees").is_some_and(Value::is_array) {
                issue.assignees = strings(body, "assignees");
            }
            issue.updated_at = "2024-04-02T10:00:00Z".to_owned();
            let repo = &self.repos[index];
            return json_response(
                201,
                &self.issue_json(origin, repo, &repo.issues[ii]),
                Vec::new(),
            );
        }
        if sub == Some("labels") && method == "PUT" {
            let raw: Vec<Value> = body
                .get("labels")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let repo = &self.repos[index];
            if raw
                .iter()
                .any(|id| id.as_u64().is_none_or(|id| repo.label(id).is_none()))
            {
                return problem(422, "label does not exist");
            }
            let ids: Vec<u64> = raw.iter().filter_map(Value::as_u64).collect();
            let list = State::labels_json(repo, &ids);
            self.repos[index].issues[ii].labels = ids;
            return json_response(200, &list, Vec::new());
        }
        problem(404, "unknown route")
    }
}
