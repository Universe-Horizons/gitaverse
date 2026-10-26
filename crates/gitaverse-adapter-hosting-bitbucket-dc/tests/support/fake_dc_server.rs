//! A stateful in-memory Bitbucket Data Center (REST 1.0 subset) behind `HttpClientPort`,
//! mounted under a context path (`/bitbucket`); port of `__fixtures__/fake-dc-server.ts`, which
//! served the same model through undici's `MockAgent`. Models projects, repositories, pull
//! requests (version counter, merge strategies, vetoes), build statuses, SSH keys, raw files,
//! personal access tokens, rate limiting and failure injection.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{HeaderValue, HttpClientPort, HttpRequest, HttpResponse};
use serde_json::{Map, Value, json};
use url::Url;

/// `c` repeated 40 times (a fake sha).
pub fn sha(c: &str) -> String {
    c.repeat(40)
}

/// A user of the fake server.
#[derive(Debug, Clone)]
pub struct FakeUser {
    pub name: String,
    pub slug: String,
    pub display_name: String,
}

/// A reviewer of a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeReviewer {
    pub name: String,
    /// `UNAPPROVED`, `APPROVED` or `NEEDS_WORK`.
    pub status: String,
}

impl FakeReviewer {
    pub fn new(name: &str, status: &str) -> Self {
        Self {
            name: name.to_owned(),
            status: status.to_owned(),
        }
    }
}

/// One side of a pull request (`repo` is `KEY/slug`).
#[derive(Debug, Clone)]
pub struct FakeSide {
    pub repo: String,
    pub branch: String,
    pub sha: String,
}

impl FakeSide {
    pub fn new(repo: &str, branch: &str, sha: String) -> Self {
        Self {
            repo: repo.to_owned(),
            branch: branch.to_owned(),
            sha,
        }
    }
}

/// A pull request of the fake server.
#[derive(Debug, Clone)]
pub struct FakePr {
    pub id: u64,
    pub version: u64,
    pub title: String,
    pub description: String,
    /// `OPEN`, `MERGED` or `DECLINED`.
    pub state: String,
    pub draft: bool,
    pub from: FakeSide,
    pub to: FakeSide,
    pub author: String,
    pub reviewers: Vec<FakeReviewer>,
    pub created: i64,
    pub updated: i64,
    pub closed: Option<i64>,
    pub merge_commit: Option<String>,
    pub conflicted: Option<bool>,
    pub vetoes: Option<Vec<String>>,
}

/// A repository of the fake server.
#[derive(Debug, Clone)]
pub struct FakeRepo {
    pub key: String,
    pub slug: String,
    pub description: String,
    pub public: bool,
    pub origin: Option<String>,
    pub default_branch: Option<String>,
    pub files: BTreeMap<String, String>,
}

/// A build status of a commit.
#[derive(Debug, Clone)]
pub struct FakeBuild {
    pub state: String,
    pub key: String,
    pub name: String,
    pub url: String,
}

impl FakeBuild {
    pub fn new(state: &str, key: &str, name: &str, url: &str) -> Self {
        Self {
            state: state.to_owned(),
            key: key.to_owned(),
            name: name.to_owned(),
            url: url.to_owned(),
        }
    }
}

/// A posted comment.
#[derive(Debug, Clone)]
pub struct FakeComment {
    pub pr: u64,
    pub id: u64,
    pub body: Value,
}

/// An uploaded SSH key.
#[derive(Debug, Clone)]
pub struct FakeSshKey {
    pub id: u64,
    pub text: String,
    pub label: String,
}

/// One request the server received (path percent-decoded, as in TS).
#[derive(Debug, Clone)]
pub struct FakeCall {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub auth: Option<String>,
    pub body: Option<Value>,
}

impl FakeCall {
    /// `URLSearchParams.get`.
    pub fn query(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// A canned answer (TS `Out`).
#[derive(Debug, Clone)]
pub struct Out {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Out {
    pub fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: vec![(
                "content-type".into(),
                "application/json;charset=UTF-8".into(),
            )],
            body: body.to_string(),
        }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: body.to_owned(),
        }
    }

    pub fn problem(status: u16, message: &str, exception_name: Option<&str>) -> Self {
        Self::problem_with(status, message, exception_name, Map::new())
    }

    pub fn problem_with(
        status: u16,
        message: &str,
        exception_name: Option<&str>,
        extra: Map<String, Value>,
    ) -> Self {
        let mut error = Map::new();
        error.insert("context".into(), Value::Null);
        error.insert("message".into(), json!(message));
        if let Some(name) = exception_name {
            error.insert("exceptionName".into(), json!(name));
        }
        error.extend(extra);
        Self::json(status, &json!({ "errors": [error] }))
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

type PathMatch = Box<dyn Fn(&str) -> bool + Send>;
type OutFn = Box<dyn Fn() -> Out + Send>;
type PrJsonHook = Box<dyn Fn(&mut Value) + Send>;

struct Failure {
    matches: PathMatch,
    out: OutFn,
    remaining: usize,
}

/// The mutable model; tests inspect and change it through [`FakeDcServer::with`].
pub struct State {
    pub users: Vec<FakeUser>,
    pub tokens: HashMap<String, String>,
    /// In insertion order (TS `Map`): replacing a repository keeps its position.
    pub repos: Vec<FakeRepo>,
    pub pulls: Vec<FakePr>,
    pub comments: Vec<FakeComment>,
    pub deleted_comments: Vec<u64>,
    pub builds: HashMap<String, Vec<FakeBuild>>,
    pub ssh_keys: Vec<FakeSshKey>,
    pub deleted_branches: Vec<String>,
    pub calls: Vec<FakeCall>,
    /// `(strategyId, message)` of every merge.
    pub merge_bodies: Vec<(String, Option<String>)>,
    /// Rewrites every pull request JSON (TS: replacing `server.prJson`).
    pub pr_json_hook: Option<PrJsonHook>,
    failures: Vec<Failure>,
    next_id: u64,
    now: i64,
    root: String,
    hostname: String,
}

fn repo_key(key: &str, slug: &str) -> String {
    format!("{}/{}", key.to_lowercase(), slug.to_lowercase())
}

impl State {
    pub fn user(&self, name: &str) -> Option<&FakeUser> {
        let lower = name.to_lowercase();
        self.users.iter().find(|u| u.name.to_lowercase() == lower)
    }

    pub fn repo(&self, key: &str) -> Option<&FakeRepo> {
        let key = key.to_lowercase();
        self.repos.iter().find(|r| repo_key(&r.key, &r.slug) == key)
    }

    pub fn repo_mut(&mut self, key: &str) -> Option<&mut FakeRepo> {
        let key = key.to_lowercase();
        self.repos
            .iter_mut()
            .find(|r| repo_key(&r.key, &r.slug) == key)
    }

    pub fn pull(&self, id: u64) -> Option<&FakePr> {
        self.pulls.iter().find(|p| p.id == id)
    }

    pub fn pull_mut(&mut self, id: u64) -> Option<&mut FakePr> {
        self.pulls.iter_mut().find(|p| p.id == id)
    }

    fn add_repo(&mut self, key: &str, slug: &str, init: impl FnOnce(&mut FakeRepo)) {
        let mut repo = FakeRepo {
            key: key.to_owned(),
            slug: slug.to_owned(),
            description: String::new(),
            public: false,
            origin: None,
            default_branch: Some("main".to_owned()),
            files: BTreeMap::new(),
        };
        init(&mut repo);
        let k = repo_key(key, slug);
        match self.repo_mut(&k) {
            Some(existing) => *existing = repo,
            None => self.repos.push(repo),
        }
    }

    fn add_pr(&mut self, key: &str, slug: &str, id: u64, init: impl FnOnce(&mut FakePr)) {
        let repo = format!("{key}/{slug}");
        let mut pr = FakePr {
            id,
            version: 0,
            title: format!("PR {id}"),
            description: String::new(),
            state: "OPEN".to_owned(),
            draft: false,
            from: FakeSide::new(&repo, "feature", sha("b")),
            to: FakeSide::new(&repo, "main", sha("a")),
            author: self
                .users
                .first()
                .map_or_else(|| "ann".to_owned(), |u| u.name.clone()),
            reviewers: Vec::new(),
            created: self.now,
            updated: self.now,
            closed: None,
            merge_commit: None,
            conflicted: None,
            vetoes: None,
        };
        init(&mut pr);
        self.pulls.push(pr);
    }

    fn page(values: &[Value], q: &[(String, String)]) -> Out {
        let get = |k: &str| q.iter().find(|(qk, _)| qk == k).map(|(_, v)| v.as_str());
        let limit: usize = get("limit").and_then(|v| v.parse().ok()).unwrap_or(25);
        let start: usize = get("start").and_then(|v| v.parse().ok()).unwrap_or(0);
        let slice: Vec<Value> = values.iter().skip(start).take(limit).cloned().collect();
        let last = start + limit >= values.len();
        let mut body = json!({
            "size": slice.len(),
            "limit": limit,
            "isLastPage": last,
            "start": start,
            "values": slice,
        });
        if !last {
            body["nextPageStart"] = json!(start + limit);
        }
        Out::json(200, &body)
    }

    pub fn repo_json(&self, r: &FakeRepo) -> Value {
        let base = &self.root;
        let origin = r.origin.as_deref().and_then(|o| self.repo(o));
        let key_lower = r.key.to_lowercase();
        let mut v = json!({
            "slug": r.slug,
            "id": 1,
            "name": r.slug,
            "scmId": "git",
            "state": "AVAILABLE",
            "forkable": true,
            "public": r.public,
            "project": {
                "key": r.key,
                "id": 1,
                "name": r.key,
                "public": false,
                "type": if r.key.starts_with('~') { "PERSONAL" } else { "NORMAL" },
            },
            "links": {
                "clone": [
                    {
                        "href": format!("{base}/scm/{key_lower}/{}.git", r.slug)
                            .replacen("https://", "https://ann@", 1),
                        "name": "http",
                    },
                    {
                        "href": format!(
                            "ssh://git@{}:7999/{key_lower}/{}.git",
                            self.hostname, r.slug
                        ),
                        "name": "ssh",
                    },
                ],
                "self": [{ "href": format!("{base}/projects/{}/repos/{}/browse", r.key, r.slug) }],
            },
        });
        if !r.description.is_empty() {
            v["description"] = json!(r.description);
        }
        if let Some(o) = origin {
            v["origin"] = self.repo_json(o);
        }
        v
    }

    pub fn user_json(&self, u: &FakeUser) -> Value {
        json!({
            "name": u.name,
            "emailAddress": format!("{}@example.test", u.name),
            "id": 7,
            "displayName": u.display_name,
            "active": true,
            "slug": u.slug,
            "type": "NORMAL",
            "links": { "self": [{ "href": format!("{}/users/{}", self.root, u.slug) }] },
        })
    }

    pub fn pr_json(&self, p: &FakePr) -> Value {
        let side = |s: &FakeSide| {
            let mut v = json!({
                "id": format!("refs/heads/{}", s.branch),
                "displayId": s.branch,
                "latestCommit": s.sha,
            });
            if let Some(r) = self.repo(&s.repo) {
                v["repository"] = self.repo_json(r);
            }
            v
        };
        let user = |n: &str| {
            let u = self.user(n).cloned().unwrap_or_else(|| FakeUser {
                name: n.to_owned(),
                slug: n.to_owned(),
                display_name: n.to_owned(),
            });
            self.user_json(&u)
        };
        let (k, sl) = p.to.repo.split_once('/').unwrap_or((&p.to.repo, ""));
        let mut properties = Map::new();
        if let Some(c) = p.conflicted {
            properties.insert(
                "mergeResult".into(),
                json!({ "outcome": if c { "CONFLICTED" } else { "CLEAN" } }),
            );
        }
        if let Some(m) = &p.merge_commit {
            properties.insert(
                "mergeCommit".into(),
                json!({ "id": m, "displayId": m.get(..11).unwrap_or(m) }),
            );
        }
        let mut v = json!({
            "id": p.id,
            "version": p.version,
            "title": p.title,
            "state": p.state,
            "open": p.state == "OPEN",
            "closed": p.state != "OPEN",
            "draft": p.draft,
            "createdDate": p.created,
            "updatedDate": p.updated,
            "fromRef": side(&p.from),
            "toRef": side(&p.to),
            "author": {
                "user": user(&p.author), "role": "AUTHOR", "approved": false, "status": "UNAPPROVED"
            },
            "reviewers": p.reviewers.iter().map(|r| json!({
                "user": user(&r.name),
                "role": "REVIEWER",
                "approved": r.status == "APPROVED",
                "status": r.status,
            })).collect::<Vec<_>>(),
            "properties": properties,
            "links": {
                "self": [{
                    "href": format!("{}/projects/{k}/repos/{sl}/pull-requests/{}", self.root, p.id)
                }],
            },
        });
        if !p.description.is_empty() {
            v["description"] = json!(p.description);
        }
        if let Some(c) = p.closed {
            v["closedDate"] = json!(c);
        }
        if let Some(hook) = &self.pr_json_hook {
            hook(&mut v);
        }
        v
    }

    fn handle(
        &mut self,
        method: &str,
        full_path: &str,
        q: &[(String, String)],
        auth: Option<&str>,
        body: Option<Value>,
        context: &str,
    ) -> Out {
        self.calls.push(FakeCall {
            method: method.to_owned(),
            path: full_path.to_owned(),
            query: q.to_vec(),
            auth: auth.map(str::to_owned),
            body: body.clone(),
        });
        for f in &mut self.failures {
            if f.remaining > 0 && (f.matches)(full_path) {
                f.remaining -= 1;
                return (f.out)();
            }
        }
        let Some(path) = full_path.strip_prefix(context) else {
            return Out::problem(404, "no such context", None);
        };
        let me = auth
            .and_then(|a| a.strip_prefix("Bearer "))
            .and_then(|t| self.tokens.get(t).cloned());
        if auth.is_some() && me.is_none() {
            return Out::problem(401, "Authentication failed", None);
        }
        let body = body.unwrap_or(Value::Null);

        if path == "/plugins/servlet/applinks/whoami" {
            return match me {
                None => Out::text(200, ""),
                Some(me) => Out::text(200, &me).header("x-ausername", &encode(&me)),
            };
        }
        if let Some(name) = path.strip_prefix("/rest/api/1.0/users/")
            && !name.contains('/')
        {
            return match self.user(name) {
                None => Out::problem(
                    404,
                    "no user",
                    Some("com.atlassian.bitbucket.user.NoSuchUserException"),
                ),
                Some(u) => Out::json(200, &self.user_json(u)),
            };
        }
        if path == "/rest/api/1.0/repos" && method == "GET" {
            let name = q
                .iter()
                .find(|(k, _)| k == "name")
                .map(|(_, v)| v.to_lowercase());
            let all = self
                .repos
                .iter()
                .filter(|r| {
                    name.as_ref()
                        .is_none_or(|n| r.slug.to_lowercase().contains(n.as_str()))
                })
                .map(|r| self.repo_json(r))
                .collect::<Vec<_>>();
            return Self::page(&all, q);
        }
        if let Some(rest) = path.strip_prefix("/rest/api/1.0/projects/") {
            let mut parts = rest.splitn(3, '/');
            let key = parts.next().unwrap_or_default().to_owned();
            if parts.next() == Some("repos") && !key.is_empty() {
                match parts.next() {
                    None => return self.project_repos(method, &key, q, &body, me.as_deref()),
                    Some(tail) => {
                        let (slug, sub) = match tail.find('/') {
                            Some(i) => (&tail[..i], &tail[i..]),
                            None => (tail, ""),
                        };
                        if !slug.is_empty() {
                            return self.repo_routes(
                                method,
                                &key,
                                slug,
                                sub,
                                q,
                                &body,
                                me.as_deref(),
                            );
                        }
                    }
                }
            }
        }
        if let Some(sha) = path.strip_prefix("/rest/build-status/1.0/commits/")
            && !sha.contains('/')
        {
            let builds = self
                .builds
                .get(&sha.to_lowercase())
                .cloned()
                .unwrap_or_default();
            let values = builds
                .iter()
                .map(|b| json!({ "state": b.state, "key": b.key, "name": b.name, "url": b.url }))
                .collect::<Vec<_>>();
            return Self::page(&values, q);
        }
        if path == "/rest/ssh/1.0/keys" && method == "POST" {
            if me.is_none() {
                return Out::problem(401, "Authentication required", None);
            }
            let text = body["text"].as_str().unwrap_or_default().to_owned();
            let label = body["label"].as_str().unwrap_or_default().to_owned();
            if self.ssh_keys.iter().any(|k| k.text == text) {
                return Out::problem(
                    409,
                    "Key already exists",
                    Some("com.atlassian.bitbucket.ssh.DuplicateKeyException"),
                );
            }
            let id = self.next_id();
            self.ssh_keys.push(FakeSshKey {
                id,
                text: text.clone(),
                label: label.clone(),
            });
            return Out::json(201, &json!({ "id": id, "text": text, "label": label }));
        }
        if method == "DELETE"
            && let Some(rest) = path.strip_prefix("/rest/branch-utils/1.0/projects/")
        {
            let parts: Vec<&str> = rest.split('/').collect();
            if let [_, "repos", _, "branches"] = parts.as_slice() {
                self.deleted_branches
                    .push(body["name"].as_str().unwrap_or_default().to_owned());
                return Out {
                    status: 204,
                    headers: Vec::new(),
                    body: String::new(),
                };
            }
        }
        Out::problem(404, &format!("Unknown endpoint {method} {path}"), None)
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn project_repos(
        &mut self,
        method: &str,
        key: &str,
        q: &[(String, String)],
        body: &Value,
        me: Option<&str>,
    ) -> Out {
        let key_lower = key.to_lowercase();
        if method == "GET" {
            let values = self
                .repos
                .iter()
                .filter(|r| r.key.to_lowercase() == key_lower)
                .map(|r| self.repo_json(r))
                .collect::<Vec<_>>();
            return Self::page(&values, q);
        }
        if method == "POST" {
            if me.is_none() {
                return Out::problem(401, "Authentication required", None);
            }
            let name = body["name"].as_str().unwrap_or_default().to_lowercase();
            if self.repo(&format!("{key_lower}/{name}")).is_some() {
                return Out::problem(
                    409,
                    "This repository URL is already taken.",
                    Some("com.atlassian.bitbucket.repository.RepositoryNameExistsException"),
                );
            }
            let description = body["description"].as_str().unwrap_or_default().to_owned();
            let public = body["public"].as_bool() == Some(true);
            self.add_repo(key, &name, |r| {
                r.description = description;
                r.public = public;
                r.default_branch = None;
            });
            let repo = self.repo(&format!("{key_lower}/{name}")).cloned();
            return Out::json(201, &repo.map(|r| self.repo_json(&r)).unwrap_or_default());
        }
        Out::problem(404, &format!("Unknown endpoint {method} {key}"), None)
    }

    #[allow(clippy::too_many_arguments, reason = "mirrors the TS route handler")]
    fn repo_routes(
        &mut self,
        method: &str,
        key: &str,
        slug: &str,
        rest: &str,
        q: &[(String, String)],
        body: &Value,
        me: Option<&str>,
    ) -> Out {
        let get = |k: &str| q.iter().find(|(qk, _)| qk == k).map(|(_, v)| v.clone());
        let this = repo_key(key, slug);
        let gone = || {
            Out::problem(
                404,
                &format!("Repository {key}/{slug} does not exist."),
                Some("com.atlassian.bitbucket.repository.NoSuchRepositoryException"),
            )
        };
        let Some(repo) = self.repo(&this).cloned() else {
            return gone();
        };
        if rest.is_empty() && method == "GET" {
            return Out::json(200, &self.repo_json(&repo));
        }
        if rest.is_empty() && method == "POST" {
            if me.is_none() {
                return Out::problem(401, "Authentication required", None);
            }
            let name = body["name"].as_str().unwrap_or(&repo.slug).to_lowercase();
            let project = body["project"]["key"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if self.repo(&repo_key(&project, &name)).is_some() {
                return Out::problem(
                    409,
                    "exists",
                    Some("com.atlassian.bitbucket.repository.RepositoryNameExistsException"),
                );
            }
            let origin = format!("{}/{}", repo.key, repo.slug);
            let default_branch = repo.default_branch.clone();
            self.add_repo(&project, &name, |r| {
                r.origin = Some(origin);
                r.default_branch = default_branch;
            });
            let fork = self.repo(&repo_key(&project, &name)).cloned();
            return Out::json(201, &fork.map(|r| self.repo_json(&r)).unwrap_or_default());
        }
        if rest == "/branches/default" {
            return match &repo.default_branch {
                None => Out::problem(
                    404,
                    "no default branch",
                    Some("com.atlassian.bitbucket.repository.NoDefaultBranchException"),
                ),
                Some(b) => Out::json(
                    200,
                    &json!({ "id": format!("refs/heads/{b}"), "displayId": b, "isDefault": true }),
                ),
            };
        }
        if rest == "/forks" {
            let values = self
                .repos
                .iter()
                .filter(|r| r.origin.as_deref().map(str::to_lowercase) == Some(this.clone()))
                .map(|r| self.repo_json(r))
                .collect::<Vec<_>>();
            return Self::page(&values, q);
        }
        if rest == "/commits" {
            let until = get("until").unwrap_or_default();
            if until == "nope" {
                return Out::problem(
                    404,
                    "no such commit",
                    Some("com.atlassian.bitbucket.commit.NoSuchCommitException"),
                );
            }
            let is_sha = until.len() == 40
                && until
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            let id = if is_sha {
                until
            } else {
                self.pulls
                    .iter()
                    .find(|p| p.from.branch == until)
                    .map_or_else(|| sha("a"), |p| p.from.sha.clone())
            };
            return Out::json(
                200,
                &json!({
                    "size": 1, "limit": 1, "isLastPage": true, "start": 0,
                    "values": [{ "id": id, "displayId": &id[..11] }],
                }),
            );
        }
        if let Some(file) = rest.strip_prefix("/raw/")
            && !file.is_empty()
        {
            return match repo.files.get(file) {
                None => Out::problem(
                    404,
                    "no such file",
                    Some("com.atlassian.bitbucket.content.NoSuchPathException"),
                ),
                Some(content) => Out::text(200, content),
            };
        }
        if rest == "/pull-requests" && method == "GET" {
            return self.list_pulls(&this, q);
        }
        if rest == "/pull-requests" && method == "POST" {
            return self.create_pull(key, slug, body, me);
        }
        if let Some(tail) = rest.strip_prefix("/pull-requests/") {
            let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
            let sub = &tail[digits.len()..];
            let valid_sub = sub.is_empty()
                || sub == ".diff"
                || sub == "/merge"
                || sub == "/comments"
                || sub
                    .strip_prefix("/comments/")
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
                || sub
                    .strip_prefix("/participants/")
                    .is_some_and(|n| !n.is_empty() && !n.contains('/'));
            if !digits.is_empty() && valid_sub {
                return self.pull_routes(method, &this, &digits, sub, q, body, me);
            }
        }
        Out::problem(404, &format!("Unknown endpoint {method} {rest}"), None)
    }

    fn list_pulls(&self, this: &str, q: &[(String, String)]) -> Out {
        let get = |k: &str| q.iter().find(|(qk, _)| qk == k).map(|(_, v)| v.clone());
        let state = get("state").unwrap_or_else(|| "OPEN".to_owned());
        let at = get("at");
        let filter = get("filterText").map(|f| f.to_lowercase());
        let mut role_filters = Vec::new();
        for i in 1..5 {
            if let (Some(role), Some(user)) =
                (get(&format!("role.{i}")), get(&format!("username.{i}")))
            {
                role_filters.push((role, user));
            }
        }
        let mut list: Vec<&FakePr> = self
            .pulls
            .iter()
            .filter(|p| p.to.repo.to_lowercase() == this)
            .filter(|p| state == "ALL" || p.state == state)
            .filter(|p| {
                at.as_ref()
                    .is_none_or(|a| format!("refs/heads/{}", p.to.branch) == *a)
            })
            .filter(|p| {
                filter
                    .as_ref()
                    .is_none_or(|f| p.title.to_lowercase().contains(f.as_str()))
            })
            .filter(|p| {
                role_filters.iter().all(|(role, user)| {
                    if role == "AUTHOR" {
                        p.author == *user
                    } else {
                        p.reviewers.iter().any(|r| r.name == *user)
                    }
                })
            })
            .collect();
        list.sort_by_key(|p| std::cmp::Reverse(p.id));
        Self::page(&list.iter().map(|p| self.pr_json(p)).collect::<Vec<_>>(), q)
    }

    fn create_pull(&mut self, key: &str, slug: &str, body: &Value, me: Option<&str>) -> Out {
        let Some(me) = me else {
            return Out::problem(401, "Authentication required", None);
        };
        let strip = |v: &Value| {
            v.as_str()
                .unwrap_or_default()
                .replacen("refs/heads/", "", 1)
        };
        let from = strip(&body["fromRef"]["id"]);
        let to = strip(&body["toRef"]["id"]);
        let reviewers: Vec<String> = body["reviewers"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| r["user"]["name"].as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        for r in &reviewers {
            if self.user(r).is_none() {
                return Out::problem(
                    400,
                    &format!("User {r} does not exist"),
                    Some("com.atlassian.bitbucket.user.NoSuchUserException"),
                );
            }
        }
        if self
            .pulls
            .iter()
            .any(|p| p.state == "OPEN" && p.from.branch == from && p.to.branch == to)
        {
            return Out::problem(
                409,
                "Only one pull request may be open for a given source and target branch",
                Some("com.atlassian.bitbucket.pull.DuplicatePullRequestException"),
            );
        }
        let id = self.pulls.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let from_repo = format!(
            "{}/{}",
            body["fromRef"]["repository"]["project"]["key"]
                .as_str()
                .unwrap_or_default(),
            body["fromRef"]["repository"]["slug"]
                .as_str()
                .unwrap_or_default()
        );
        let me = me.to_owned();
        let this_repo = format!("{key}/{slug}");
        self.add_pr(key, slug, id, |p| {
            body["title"]
                .as_str()
                .unwrap_or_default()
                .clone_into(&mut p.title);
            body["description"]
                .as_str()
                .unwrap_or_default()
                .clone_into(&mut p.description);
            p.draft = body["draft"].as_bool() == Some(true);
            p.author = me;
            p.from = FakeSide::new(&from_repo, &from, sha("d"));
            p.to = FakeSide::new(&this_repo, &to, sha("a"));
            p.reviewers = reviewers
                .iter()
                .map(|r| FakeReviewer::new(r, "UNAPPROVED"))
                .collect();
        });
        let pr = self.pull(id).cloned();
        Out::json(201, &pr.map(|p| self.pr_json(&p)).unwrap_or_default())
    }

    #[allow(clippy::too_many_arguments, reason = "mirrors the TS route handler")]
    fn pull_routes(
        &mut self,
        method: &str,
        this: &str,
        digits: &str,
        sub: &str,
        q: &[(String, String)],
        body: &Value,
        me: Option<&str>,
    ) -> Out {
        let id: u64 = digits.parse().unwrap_or(0);
        let Some(index) = self
            .pulls
            .iter()
            .position(|p| p.id == id && p.to.repo.to_lowercase() == this)
        else {
            return Out::problem(
                404,
                &format!("Pull request {digits} does not exist."),
                Some("com.atlassian.bitbucket.pull.NoSuchPullRequestException"),
            );
        };
        let get = |k: &str| q.iter().find(|(qk, _)| qk == k).map(|(_, v)| v.clone());
        if sub.is_empty() && method == "GET" {
            return Out::json(200, &self.pr_json(&self.pulls[index]));
        }
        if sub == ".diff" {
            return Out::text(
                200,
                "diff --git a/f.txt b/f.txt\r\nindex 1..2 100644\r\n--- a/f.txt\r\n+++ b/f.txt\r\n@@ -1 +1 @@\r\n-é\r\n+日本\r\n",
            );
        }
        if sub == "/merge" && method == "GET" {
            let pr = &self.pulls[index];
            let conflicted = pr.conflicted == Some(true);
            return Out::json(
                200,
                &json!({
                    "canMerge": pr.vetoes.is_none(),
                    "conflicted": conflicted,
                    "outcome": if conflicted { "CONFLICTED" } else { "CLEAN" },
                    "vetoes": [],
                }),
            );
        }
        if sub == "/merge" && method == "POST" {
            if me.is_none() {
                return Out::problem(401, "Authentication required", None);
            }
            let now = self.now;
            let pr = &mut self.pulls[index];
            if pr.state != "OPEN" {
                return Out::problem(
                    409,
                    "not open",
                    Some("com.atlassian.bitbucket.pull.PullRequestStateException"),
                );
            }
            if get("version").and_then(|v| v.parse::<u64>().ok()) != Some(pr.version) {
                return Out::problem(
                    409,
                    "out of date",
                    Some("com.atlassian.bitbucket.pull.PullRequestOutOfDateException"),
                );
            }
            if let Some(vetoes) = &pr.vetoes {
                let list: Vec<Value> = vetoes
                    .iter()
                    .map(|v| json!({ "summaryMessage": v, "detailedMessage": v }))
                    .collect();
                let mut extra = Map::new();
                extra.insert("vetoes".into(), Value::Array(list));
                return Out::problem_with(
                    409,
                    "Merge vetoed",
                    Some("com.atlassian.bitbucket.pull.PullRequestMergeVetoedException"),
                    extra,
                );
            }
            "MERGED".clone_into(&mut pr.state);
            pr.closed = Some(now + 1000);
            pr.updated = now + 1000;
            pr.version += 1;
            pr.merge_commit = Some(sha("e"));
            self.merge_bodies.push((
                body["strategyId"].as_str().unwrap_or_default().to_owned(),
                body["message"].as_str().map(str::to_owned),
            ));
            return Out::json(200, &self.pr_json(&self.pulls[index]));
        }
        if sub == "/comments" && method == "POST" {
            let comment_id = self.next_id();
            self.comments.push(FakeComment {
                pr: id,
                id: comment_id,
                body: body.clone(),
            });
            return Out::json(
                201,
                &json!({ "id": comment_id, "version": 0, "text": body["text"] }),
            );
        }
        if let Some(comment) = sub.strip_prefix("/comments/")
            && method == "DELETE"
        {
            let comment_id: u64 = comment.parse().unwrap_or(0);
            let Some(i) = self
                .comments
                .iter()
                .position(|c| c.pr == id && c.id == comment_id)
            else {
                return Out::problem(
                    404,
                    "No such comment",
                    Some("com.atlassian.bitbucket.comment.NoSuchCommentException"),
                );
            };
            if get("version").as_deref() != Some("0") {
                return Out::problem(
                    409,
                    "stale",
                    Some("com.atlassian.bitbucket.comment.CommentOutOfDateException"),
                );
            }
            self.comments.remove(i);
            self.deleted_comments.push(comment_id);
            return Out::text(204, "");
        }
        if let Some(name) = sub.strip_prefix("/participants/")
            && method == "PUT"
        {
            let status = body["status"].as_str().unwrap_or_default().to_owned();
            let pr = &mut self.pulls[index];
            match pr
                .reviewers
                .iter_mut()
                .find(|r| r.name.to_lowercase() == name.to_lowercase())
            {
                Some(existing) => existing.status.clone_from(&status),
                None => pr.reviewers.push(FakeReviewer::new(name, &status)),
            }
            return Out::json(
                200,
                &json!({
                    "user": { "name": name },
                    "role": "REVIEWER",
                    "approved": status == "APPROVED",
                    "status": status,
                }),
            );
        }
        Out::problem(404, &format!("Unknown endpoint {method} {sub}"), None)
    }
}

/// `encodeURIComponent`.
pub fn encode(text: &str) -> String {
    gitaverse_hosting_common::js::encode_uri_component(text)
}

/// `decodeURIComponent` without the error case (lossy).
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The fake server; it is also the `HttpClientPort` the provider talks to.
pub struct FakeDcServer {
    pub origin: String,
    pub context: String,
    state: Mutex<State>,
}

impl FakeDcServer {
    pub fn new() -> Self {
        Self::with_origin("https://bitbucket.example.test", "/bitbucket")
    }

    pub fn with_origin(origin: &str, context: &str) -> Self {
        let hostname = Url::parse(origin)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        Self {
            origin: origin.to_owned(),
            context: context.to_owned(),
            state: Mutex::new(State {
                users: Vec::new(),
                tokens: HashMap::new(),
                repos: Vec::new(),
                pulls: Vec::new(),
                comments: Vec::new(),
                deleted_comments: Vec::new(),
                builds: HashMap::new(),
                ssh_keys: Vec::new(),
                deleted_branches: Vec::new(),
                calls: Vec::new(),
                merge_bodies: Vec::new(),
                pr_json_hook: None,
                failures: Vec::new(),
                next_id: 100,
                now: 1_700_000_000_000,
                root: format!("{origin}{context}"),
                hostname,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f` on the model.
    pub fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.lock())
    }

    pub fn root(&self) -> String {
        format!("{}{}", self.origin, self.context)
    }

    pub fn add_user(&self, name: &str, token: &str, display_name: &str) {
        let mut s = self.lock();
        let user = FakeUser {
            name: name.to_owned(),
            slug: name.to_lowercase(),
            display_name: display_name.to_owned(),
        };
        let lower = name.to_lowercase();
        match s.users.iter_mut().find(|u| u.name.to_lowercase() == lower) {
            Some(existing) => *existing = user,
            None => s.users.push(user),
        }
        s.tokens.insert(token.to_owned(), name.to_owned());
    }

    pub fn add_repo(&self, key: &str, slug: &str) {
        self.add_repo_with(key, slug, |_| {});
    }

    pub fn add_repo_with(&self, key: &str, slug: &str, init: impl FnOnce(&mut FakeRepo)) {
        self.lock().add_repo(key, slug, init);
    }

    pub fn add_pr(&self, key: &str, slug: &str, id: u64) {
        self.add_pr_with(key, slug, id, |_| {});
    }

    pub fn add_pr_with(&self, key: &str, slug: &str, id: u64, init: impl FnOnce(&mut FakePr)) {
        self.lock().add_pr(key, slug, id, init);
    }

    /// The next `count` requests whose (decoded, full) path satisfies `matches` get `out`.
    pub fn fail_next(
        &self,
        matches: impl Fn(&str) -> bool + Send + 'static,
        out: impl Fn() -> Out + Send + 'static,
        count: usize,
    ) {
        self.lock().failures.push(Failure {
            matches: Box::new(matches),
            out: Box::new(out),
            remaining: count,
        });
    }

    /// The next `count` matching requests are answered 429 with `Retry-After`.
    pub fn rate_limit(
        &self,
        retry_after_seconds: u64,
        count: usize,
        matches: impl Fn(&str) -> bool + Send + 'static,
    ) {
        self.fail_next(
            matches,
            move || {
                let mut out = Out::problem(429, "Too many requests", None);
                out.headers = vec![
                    ("retry-after".into(), retry_after_seconds.to_string()),
                    ("content-type".into(), "application/json".into()),
                ];
                out
            },
            count,
        );
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.lock().calls.clone()
    }

    fn serve(&self, req: &HttpRequest, opts: &CallOptions) -> Result<HttpResponse> {
        opts.cancel.check()?;
        let Ok(url) = Url::parse(&req.url) else {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new("test.http.InvalidArgument", "bad url"),
            ));
        };
        if url.origin().ascii_serialization() != self.origin {
            // MockAgent with net connect disabled: a network error.
            return Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.http.Io", "network: net connect disabled"),
            )
            .retryable(true));
        }
        let path = decode(url.path());
        let query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let auth = req.headers.get("authorization").map(|v| match v {
            HeaderValue::Plain(s) => s.clone(),
            HeaderValue::Secret(s) => s.expose().to_owned(),
        });
        let body = req
            .body
            .as_ref()
            .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned())
            .filter(|b| !b.is_empty())
            .and_then(|b| serde_json::from_str(&b).ok());
        let out = self.lock().handle(
            req.method.as_str(),
            &path,
            &query,
            auth.as_deref(),
            body,
            &self.context,
        );
        if let Some(max) = req.max_response_bytes
            && u64::try_from(out.body.len()).unwrap_or(u64::MAX) > max
        {
            return Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.http.Io", "response too large"),
            )
            .retryable(false));
        }
        let mut headers = BTreeMap::new();
        for (k, v) in out.headers {
            headers.insert(k.to_lowercase(), v);
        }
        Ok(HttpResponse {
            status: out.status,
            headers,
            body: out.body.into_bytes(),
            url: req.url.clone(),
        })
    }
}

impl HttpClientPort for FakeDcServer {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(std::future::ready(self.serve(request, opts)))
    }
}
