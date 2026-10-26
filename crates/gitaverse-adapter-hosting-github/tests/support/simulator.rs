//! A recorded-payload GitHub simulator (port of `__fixtures__/github-server.ts`): realistic
//! REST and GraphQL payloads for one repository (`acme/app`) behind a pure request handler. It
//! serves the github.com (`/`) and GitHub Enterprise Server (`/api/v3`) layouts. Tokens are
//! obviously fake.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use url::Url;

pub const TOKEN: &str = "ghp_FAKEtokenFAKEtokenFAKEtoken0001";
pub const BAD_TOKEN: &str = "ghp_FAKEbadtokenFAKEbadtoken00002";
pub const LIMITED_TOKEN: &str = "ghp_FAKElimitedFAKElimitedFAKE003";

/// A request as the simulator sees it.
#[derive(Debug, Clone)]
pub struct SimRequest {
    pub method: String,
    pub url: Url,
    /// Lower-case names.
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
}

impl SimRequest {
    /// TS `url.searchParams.get(name)`.
    pub fn param(&self, name: &str) -> Option<String> {
        self.url
            .query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    }

    /// TS `url.pathname`.
    pub fn path(&self) -> &str {
        self.url.path()
    }

    /// The body as JSON (`{}` when absent).
    pub fn json(&self) -> Value {
        self.body
            .as_deref()
            .map_or_else(|| json!({}), |b| serde_json::from_str(b).unwrap())
    }
}

/// A simulated response.
#[derive(Debug, Clone)]
pub struct SimResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// Where the simulator is mounted.
#[derive(Debug, Clone)]
pub struct SimOptions {
    /// `""` for github.com, `/api/v3` for GHES.
    pub api_prefix: String,
    /// `/graphql` for github.com, `/api/graphql` for GHES.
    pub graphql_path: String,
    /// `https://api.github.com` or `https://ghe.example.com/api/v3`.
    pub origin: String,
    /// Web origin for `html_url`.
    pub web: String,
}

/// TS `sha(n)`: a 40-character hex string repeating `n`.
pub fn sha(n: u32) -> String {
    format!("{n:02x}").repeat(20).chars().take(40).collect()
}

pub fn user(login: &str) -> Value {
    let id = login.len() * 1000;
    json!({
        "login": login,
        "id": id,
        "avatar_url": format!("https://avatars.githubusercontent.com/u/{id}?v=4"),
        "type": "User",
    })
}

/// TS `repoPayload(web, owner, name, extra)`; `extra` entries replace or add fields.
pub fn repo_payload(web: &str, owner: &str, name: &str, extra: &[(&str, Value)]) -> Value {
    let host = Url::parse(web).unwrap();
    let host = match host.port() {
        Some(port) => format!("{}:{port}", host.host_str().unwrap()),
        None => host.host_str().unwrap().to_owned(),
    };
    let mut payload = json!({
        "id": 1_296_269,
        "name": name,
        "full_name": format!("{owner}/{name}"),
        "owner": user(owner),
        "private": false,
        "html_url": format!("{web}/{owner}/{name}"),
        "description": "Example repository",
        "fork": false,
        "pushed_at": "2025-06-01T12:00:00Z",
        "updated_at": "2025-05-30T12:00:00Z",
        "clone_url": format!("{web}/{owner}/{name}.git"),
        "ssh_url": format!("git@{host}:{owner}/{name}.git"),
        "default_branch": "main",
    });
    let o = payload.as_object_mut().unwrap();
    for (k, v) in extra {
        o.insert((*k).to_owned(), v.clone());
    }
    payload
}

/// A simulated pull request.
#[derive(Debug, Clone)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub body: Option<String>,
    /// `open` or `closed`.
    pub state: String,
    pub draft: bool,
    pub head: String,
    pub head_repo: Option<String>,
    pub head_sha: String,
    pub merged: bool,
    pub author: String,
    pub labels: Vec<String>,
}

/// A simulated issue.
#[derive(Debug, Clone)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub body: Option<String>,
    pub state: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub author: String,
}

#[derive(Debug, Clone)]
struct Injected {
    status: u16,
    headers: Vec<(String, String)>,
    body: Option<String>,
    remaining: u32,
}

/// Options of [`GithubSimulator::fail`].
#[derive(Debug, Clone, Default)]
pub struct FailOptions {
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// How many requests fail (1 when `None`).
    pub times: Option<u32>,
}

/// The mutable data of the simulator.
#[derive(Debug, Clone)]
pub struct SimState {
    pub prs: Vec<Pr>,
    pub issues: Vec<Issue>,
    pub keys: Vec<(u64, String, String)>,
    pub deleted_refs: Vec<String>,
    /// Pages of this size are served when `per_page` is larger (forces pagination).
    pub max_per_page: usize,
    /// Every request, in order.
    pub log: Vec<SimRequest>,
    /// `METHOD /path-suffix` failures, in insertion order.
    failures: Vec<(String, Injected)>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "one argument per field of the TS literal"
)]
fn pr(
    number: u64,
    title: &str,
    body: Option<&str>,
    state: &str,
    draft: bool,
    head: &str,
    head_repo: Option<&str>,
    head_sha: String,
    merged: bool,
    author: &str,
    labels: &[&str],
) -> Pr {
    Pr {
        number,
        title: title.to_owned(),
        body: body.map(str::to_owned),
        state: state.to_owned(),
        draft,
        head: head.to_owned(),
        head_repo: head_repo.map(str::to_owned),
        head_sha,
        merged,
        author: author.to_owned(),
        labels: labels.iter().map(|l| (*l).to_owned()).collect(),
    }
}

fn issue(
    number: u64,
    title: &str,
    body: Option<&str>,
    state: &str,
    labels: &[&str],
    assignees: &[&str],
    author: &str,
) -> Issue {
    Issue {
        number,
        title: title.to_owned(),
        body: body.map(str::to_owned),
        state: state.to_owned(),
        labels: labels.iter().map(|l| (*l).to_owned()).collect(),
        assignees: assignees.iter().map(|l| (*l).to_owned()).collect(),
        author: author.to_owned(),
    }
}

impl Default for SimState {
    fn default() -> Self {
        Self {
            prs: vec![
                pr(
                    7,
                    "Add feature X",
                    Some("Body of 7"),
                    "open",
                    false,
                    "feature-x",
                    Some("acme/app"),
                    sha(0x6d),
                    false,
                    "octocat",
                    &["enhancement"],
                ),
                pr(
                    6,
                    "Fix typo",
                    None,
                    "open",
                    true,
                    "fix-typo",
                    Some("hubot/app"),
                    sha(0x5c),
                    false,
                    "hubot",
                    &[],
                ),
                pr(
                    5,
                    "Old merged work",
                    Some(""),
                    "closed",
                    false,
                    "old-work",
                    Some("acme/app"),
                    sha(0x4b),
                    true,
                    "octocat",
                    &[],
                ),
                pr(
                    4,
                    "Abandoned",
                    Some(""),
                    "closed",
                    false,
                    "abandoned",
                    None,
                    sha(0x3a),
                    false,
                    "ghost-user",
                    &["wontfix"],
                ),
            ],
            issues: vec![
                issue(
                    1,
                    "Crash on start",
                    Some("It crashes"),
                    "open",
                    &["bug"],
                    &["octocat"],
                    "hubot",
                ),
                issue(2, "Docs typo", None, "closed", &[], &[], "octocat"),
                issue(
                    3,
                    "Feature request: dark mode",
                    Some("Please"),
                    "open",
                    &["enhancement", "good first issue"],
                    &[],
                    "octocat",
                ),
            ],
            keys: Vec::new(),
            deleted_refs: Vec::new(),
            max_per_page: 100,
            log: Vec::new(),
            failures: Vec::new(),
        }
    }
}

/// The simulator; clones of the handle share nothing (wrap it in an `Arc`).
#[derive(Debug)]
pub struct GithubSimulator {
    pub opts: SimOptions,
    state: Mutex<SimState>,
}

fn json_response(status: u16, body: &Value, headers: &[(String, String)]) -> SimResponse {
    let mut all = vec![
        (
            "content-type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        ),
        ("x-ratelimit-remaining".to_owned(), "4999".to_owned()),
    ];
    for (k, v) in headers {
        if let Some(slot) = all.iter_mut().find(|(n, _)| n == k) {
            slot.1.clone_from(v);
        } else {
            all.push((k.clone(), v.clone()));
        }
    }
    SimResponse {
        status,
        headers: all,
        body: body.to_string(),
    }
}

fn error(
    status: u16,
    message: &str,
    errors: Option<Value>,
    headers: &[(String, String)],
) -> SimResponse {
    let mut body =
        json!({ "message": message, "documentation_url": "https://docs.github.com/rest" });
    if let Some(errors) = errors {
        body["errors"] = errors;
    }
    json_response(status, &body, headers)
}

fn not_found() -> SimResponse {
    error(404, "Not Found", None, &[])
}

fn requires_auth() -> SimResponse {
    error(401, "Requires authentication", None, &[])
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// `decodeURIComponent` (lossy for invalid sequences).
fn decode(segment: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", segment.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

impl GithubSimulator {
    pub fn new(opts: SimOptions) -> Self {
        Self {
            opts,
            state: Mutex::new(SimState::default()),
        }
    }

    /// The mutable data (lock held until the guard drops).
    pub fn state(&self) -> MutexGuard<'_, SimState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every request so far.
    pub fn log(&self) -> Vec<SimRequest> {
        self.state().log.clone()
    }

    /// Makes the next `times` requests whose `METHOD path` ends with `key` fail with `status`.
    pub fn fail(&self, key: &str, status: u16, extra: FailOptions) {
        let injected = Injected {
            status,
            headers: extra.headers,
            body: extra.body,
            remaining: extra.times.unwrap_or(1),
        };
        let mut state = self.state();
        if let Some(slot) = state.failures.iter_mut().find(|(k, _)| k == key) {
            slot.1 = injected;
        } else {
            state.failures.push((key.to_owned(), injected));
        }
    }

    /// Answers one request.
    pub fn handle(&self, req: &SimRequest) -> SimResponse {
        let mut state = self.state();
        state.log.push(req.clone());
        self.route(&mut state, req)
    }

    fn auth(req: &SimRequest) -> Result<Option<&'static str>, SimResponse> {
        let Some(h) = req.headers.get("authorization") else {
            return Ok(None);
        };
        let token = h.strip_prefix("Bearer ").unwrap_or(h);
        if token == TOKEN {
            return Ok(Some("octocat"));
        }
        if token == LIMITED_TOKEN {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            return Err(error(
                403,
                "API rate limit exceeded for user ID 1.",
                None,
                &[
                    ("x-ratelimit-remaining".to_owned(), "0".to_owned()),
                    ("x-ratelimit-reset".to_owned(), (now + 3000).to_string()),
                    ("retry-after".to_owned(), "3000".to_owned()),
                ],
            ));
        }
        Err(error(401, "Bad credentials", None, &[]))
    }

    fn paginate<T: Clone>(
        state: &SimState,
        req: &SimRequest,
        items: &[T],
    ) -> (Vec<T>, Vec<(String, String)>) {
        let per_page = req
            .param("per_page")
            .map_or(30, |p| p.parse::<usize>().unwrap())
            .min(state.max_per_page);
        let page = req.param("page").map_or(1, |p| p.parse::<usize>().unwrap());
        let slice: Vec<T> = items
            .iter()
            .skip((page - 1) * per_page)
            .take(per_page)
            .cloned()
            .collect();
        let last = items.len().div_ceil(per_page).max(1);
        let mut headers = Vec::new();
        if page < last {
            let with_page = |n: usize| {
                let mut url = req.url.clone();
                let mut pairs: Vec<(String, String)> = url
                    .query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                let mut seen = false;
                pairs.retain_mut(|(k, v)| {
                    if k != "page" {
                        return true;
                    }
                    if seen {
                        return false;
                    }
                    seen = true;
                    *v = n.to_string();
                    true
                });
                if !seen {
                    pairs.push(("page".to_owned(), n.to_string()));
                }
                url.query_pairs_mut().clear().extend_pairs(pairs);
                url.to_string()
            };
            headers.push((
                "link".to_owned(),
                format!(
                    "<{}>; rel=\"next\", <{}>; rel=\"last\"",
                    with_page(page + 1),
                    with_page(last)
                ),
            ));
        }
        (slice, headers)
    }

    pub fn pr_payload(&self, p: &Pr, full: bool) -> Value {
        let web = &self.opts.web;
        let base = repo_payload(web, "acme", "app", &[]);
        let head_repo = p.head_repo.as_ref().map_or(Value::Null, |hr| {
            let (owner, name) = hr.split_once('/').unwrap();
            let extra: Vec<(&str, Value)> = if hr == "acme/app" {
                Vec::new()
            } else {
                vec![("fork", json!(true))]
            };
            repo_payload(web, owner, name, &extra)
        });
        let mut out = json!({
            "url": format!("{}/repos/acme/app/pulls/{}", self.opts.origin, p.number),
            "id": 1000 + p.number,
            "number": p.number,
            "state": p.state,
            "draft": p.draft,
            "title": p.title,
            "body": p.body,
            "user": if p.author == "ghost-user" { Value::Null } else { user(&p.author) },
            "html_url": format!("{web}/acme/app/pull/{}", p.number),
            "created_at": "2025-05-01T10:00:00Z",
            "updated_at": "2025-05-02T11:30:00Z",
            "closed_at": if p.state == "closed" { json!("2025-05-03T00:00:00Z") } else { Value::Null },
            "merged_at": if p.merged { json!("2025-05-03T00:00:00Z") } else { Value::Null },
            "labels": p.labels.iter().enumerate().map(|(i, name)| json!({ "id": i, "name": name, "color": "ededed" })).collect::<Vec<_>>(),
            "assignees": if p.number == 7 { vec![user("hubot")] } else { Vec::new() },
            "requested_reviewers": if p.number == 7 { vec![user("monalisa")] } else { Vec::new() },
            "head": { "label": format!("acme:{}", p.head), "ref": p.head, "sha": p.head_sha, "repo": head_repo },
            "base": { "label": "acme:main", "ref": "main", "sha": sha(0x11), "repo": base },
        });
        if full {
            out["merged"] = json!(p.merged);
            out["mergeable"] = if p.state == "open" {
                if p.number == 6 {
                    Value::Null
                } else {
                    json!(true)
                }
            } else {
                Value::Null
            };
        }
        out
    }

    pub fn issue_payload(&self, i: &Issue) -> Value {
        json!({
            "number": i.number,
            "title": i.title,
            "body": i.body,
            "state": i.state,
            "user": user(&i.author),
            "html_url": format!("{}/acme/app/issues/{}", self.opts.web, i.number),
            "labels": i.labels.iter().enumerate().map(|(n, name)| json!({ "id": n, "name": name })).collect::<Vec<_>>(),
            "assignees": i.assignees.iter().map(|a| user(a)).collect::<Vec<_>>(),
            "created_at": "2025-04-01T10:00:00Z",
            "updated_at": "2025-04-02T10:00:00Z",
        })
    }

    /// What `/issues` lists: issues and (as GitHub does) pull requests.
    fn all_issue_entries(&self, state: &SimState) -> Vec<Value> {
        let mut out: Vec<Value> = state.issues.iter().map(|i| self.issue_payload(i)).collect();
        for p in &state.prs {
            let mut entry = self.pr_payload(p, false);
            entry["pull_request"] = json!({
                "url": format!("{}/repos/acme/app/pulls/{}", self.opts.origin, p.number),
            });
            out.push(entry);
        }
        out
    }

    fn next_number(state: &SimState) -> u64 {
        state
            .prs
            .iter()
            .map(|p| p.number)
            .chain(state.issues.iter().map(|i| i.number))
            .max()
            .unwrap_or(0)
            + 1
    }

    fn route(&self, state: &mut SimState, req: &SimRequest) -> SimResponse {
        let login = match Self::auth(req) {
            Ok(login) => login,
            Err(response) => return response,
        };
        let prefix = self.opts.api_prefix.as_str();
        let graphql = self.opts.graphql_path.as_str();
        let full_path = req.path().to_owned();
        let key = format!("{} {full_path}", req.method);
        for (k, f) in &mut state.failures {
            if key.ends_with(k.as_str()) && f.remaining > 0 {
                f.remaining -= 1;
                let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
                headers.extend(f.headers.iter().cloned());
                return SimResponse {
                    status: f.status,
                    headers,
                    body: f.body.clone().unwrap_or_else(|| {
                        json!({ "message": format!("injected {}", f.status) }).to_string()
                    }),
                };
            }
        }
        if full_path == graphql && req.method == "POST" {
            return Self::graphql(state, req, login);
        }
        if !prefix.is_empty() && !full_path.starts_with(&format!("{prefix}/")) {
            return not_found();
        }
        let path = &full_path[prefix.len()..];
        let body = req.json();
        let web = self.opts.web.clone();
        let seg: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let method = req.method.as_str();

        if path == "/user" && method == "GET" {
            return match login {
                None => requires_auth(),
                Some(login) => {
                    let mut u = user(login);
                    u["name"] = json!("The Octocat");
                    json_response(200, &u, &[])
                }
            };
        }
        if path == "/user/repos" {
            if login.is_none() {
                return requires_auth();
            }
            let all = [
                repo_payload(&web, "octocat", "hello-world", &[]),
                repo_payload(&web, "octocat", "spoon-knife", &[]),
                repo_payload(&web, "acme", "app", &[]),
            ];
            let (slice, headers) = Self::paginate(state, req, &all);
            return json_response(200, &json!(slice), &headers);
        }
        if seg.first() == Some(&"orgs") && seg.get(2) == Some(&"repos") {
            if seg.get(1) != Some(&"acme") {
                return not_found();
            }
            let all = [
                repo_payload(&web, "acme", "app", &[]),
                repo_payload(&web, "acme", "tools", &[]),
            ];
            let (slice, headers) = Self::paginate(state, req, &all);
            return json_response(200, &json!(slice), &headers);
        }
        if seg.first() == Some(&"users") && seg.get(2) == Some(&"repos") {
            let all = [repo_payload(
                &web,
                seg.get(1).copied().unwrap_or_default(),
                "dotfiles",
                &[],
            )];
            let (slice, headers) = Self::paginate(state, req, &all);
            return json_response(200, &json!(slice), &headers);
        }
        if path == "/search/repositories" {
            let all = [repo_payload(&web, "octocat", "hello-world", &[])];
            let (slice, headers) = Self::paginate(state, req, &all);
            return json_response(
                200,
                &json!({ "total_count": 1, "incomplete_results": false, "items": slice }),
                &headers,
            );
        }
        if path == "/user/keys" && method == "POST" {
            if login.is_none() {
                return requires_auth();
            }
            let key = match body.get("key") {
                Some(Value::String(s)) => s.clone(),
                other => other.map_or_else(|| "undefined".to_owned(), Value::to_string),
            };
            if state.keys.iter().any(|(_, _, k)| *k == key) {
                return error(
                    422,
                    "Validation Failed",
                    Some(
                        json!([{ "resource": "PublicKey", "code": "custom", "field": "key", "message": "key is already in use" }]),
                    ),
                    &[],
                );
            }
            let id = 100 + state.keys.len() as u64;
            let title = text(body.get("title"));
            state.keys.push((id, title.clone(), key.clone()));
            return json_response(201, &json!({ "id": id, "title": title, "key": key }), &[]);
        }
        if path == "/user/repos" || path == "/repos" {
            return not_found();
        }
        if path == "/search/issues" {
            return self.search(state, req);
        }

        if seg.first() != Some(&"repos") || seg.len() < 3 {
            return not_found();
        }
        if format!("{}/{}", seg[1], seg[2]).to_lowercase() != "acme/app" {
            return not_found();
        }
        let rest: Vec<&str> = seg[3..].to_vec();
        let head = rest.first().copied();

        if rest.is_empty() && method == "GET" {
            return json_response(200, &repo_payload(&web, "acme", "app", &[]), &[]);
        }
        if head == Some("forks") {
            if method == "POST" {
                let Some(login) = login else {
                    return requires_auth();
                };
                let owner = body
                    .get("organization")
                    .and_then(Value::as_str)
                    .unwrap_or(login);
                let name = body.get("name").and_then(Value::as_str).unwrap_or("app");
                return json_response(
                    202,
                    &repo_payload(
                        &web,
                        owner,
                        name,
                        &[
                            ("fork", json!(true)),
                            ("parent", repo_payload(&web, "acme", "app", &[])),
                        ],
                    ),
                    &[],
                );
            }
            let all = [repo_payload(
                &web,
                "hubot",
                "app",
                &[
                    ("fork", json!(true)),
                    ("parent", repo_payload(&web, "acme", "app", &[])),
                ],
            )];
            let (slice, headers) = Self::paginate(state, req, &all);
            return json_response(200, &json!(slice), &headers);
        }
        match head {
            Some("pulls") => self.pulls(state, req, &rest, &body, login),
            Some("issues") => self.issues(state, req, &rest, &body, login),
            Some("commits") => self.commits(state, &rest),
            Some("contents") => Self::contents(&rest),
            Some("git") if rest.get(1) == Some(&"refs") && method == "DELETE" => {
                state.deleted_refs.push(rest[3..].join("/"));
                SimResponse {
                    status: 204,
                    headers: Vec::new(),
                    body: String::new(),
                }
            }
            _ => not_found(),
        }
    }

    fn pulls(
        &self,
        state: &mut SimState,
        req: &SimRequest,
        rest: &[&str],
        body: &Value,
        login: Option<&str>,
    ) -> SimResponse {
        if rest.len() == 1 {
            if req.method == "POST" {
                let Some(login) = login else {
                    return requires_auth();
                };
                let head_ref = match body.get("head") {
                    Some(Value::String(s)) => s.clone(),
                    other => other.map_or_else(|| "undefined".to_owned(), Value::to_string),
                };
                let branch = match head_ref.split_once(':') {
                    Some(_) => head_ref.split(':').nth(1).unwrap_or_default().to_owned(),
                    None => head_ref.clone(),
                };
                if state
                    .prs
                    .iter()
                    .any(|p| p.state == "open" && p.head == branch)
                {
                    return error(
                        422,
                        "Validation Failed",
                        Some(json!([{
                            "resource": "PullRequest",
                            "code": "custom",
                            "message": format!("A pull request already exists for acme:{branch}."),
                        }])),
                        &[],
                    );
                }
                let n = Self::next_number(state);
                let new = Pr {
                    number: n,
                    title: match body.get("title") {
                        Some(Value::String(s)) => s.clone(),
                        other => other.map_or_else(|| "undefined".to_owned(), Value::to_string),
                    },
                    body: Some(text(body.get("body"))),
                    state: "open".to_owned(),
                    draft: body.get("draft") == Some(&json!(true)),
                    head: branch,
                    head_repo: Some("acme/app".to_owned()),
                    head_sha: sha(0x70 + u32::try_from(n).unwrap()),
                    merged: false,
                    author: login.to_owned(),
                    labels: Vec::new(),
                };
                let payload = self.pr_payload(&new, true);
                state.prs.insert(0, new);
                return json_response(201, &payload, &[]);
            }
            let wanted = req.param("state").unwrap_or_else(|| "open".to_owned());
            let mut list: Vec<Pr> = state
                .prs
                .iter()
                .filter(|p| {
                    wanted == "all"
                        || if wanted == "open" {
                            p.state == "open"
                        } else {
                            p.state == "closed"
                        }
                })
                .cloned()
                .collect();
            if let Some(head) = req.param("head") {
                list.retain(|p| {
                    let owner = p
                        .head_repo
                        .as_deref()
                        .unwrap_or("x/x")
                        .split('/')
                        .next()
                        .unwrap();
                    format!("{owner}:{}", p.head) == head
                });
            }
            if req.param("base").is_some_and(|b| b != "main") {
                list.clear();
            }
            let (slice, headers) = Self::paginate(state, req, &list);
            let payloads: Vec<Value> = slice.iter().map(|p| self.pr_payload(p, false)).collect();
            return json_response(200, &json!(payloads), &headers);
        }
        let n: u64 = rest[1].parse().unwrap_or(0);
        let Some(index) = state.prs.iter().position(|p| p.number == n) else {
            return not_found();
        };
        if rest.len() == 2 && req.method == "GET" {
            if req
                .headers
                .get("accept")
                .is_some_and(|a| a.contains("diff"))
            {
                return SimResponse {
                    status: 200,
                    headers: vec![(
                        "content-type".to_owned(),
                        "application/vnd.github.v3.diff".to_owned(),
                    )],
                    body: "diff --git a/f.txt b/f.txt\nindex 1..2 100644\n--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-héllo\n+wörld\n".to_owned(),
                };
            }
            return json_response(200, &self.pr_payload(&state.prs[index], true), &[]);
        }
        if rest.get(2) == Some(&"merge") && req.method == "PUT" {
            if login.is_none() {
                return requires_auth();
            }
            let pr = &mut state.prs[index];
            if pr.state != "open" || pr.draft {
                return error(405, "Pull Request is not mergeable", None, &[]);
            }
            if let Some(Value::String(expected)) = body.get("sha")
                && *expected != pr.head_sha
            {
                return error(
                    409,
                    "Head branch was modified. Review and try the merge again.",
                    None,
                    &[],
                );
            }
            "closed".clone_into(&mut pr.state);
            pr.merged = true;
            return json_response(
                200,
                &json!({ "sha": sha(0xaa), "merged": true, "message": "Pull Request successfully merged" }),
                &[],
            );
        }
        if rest.get(2) == Some(&"requested_reviewers") && req.method == "POST" {
            return json_response(201, &self.pr_payload(&state.prs[index], true), &[]);
        }
        if rest.get(2) == Some(&"reviews") && req.method == "POST" {
            if login.is_none() {
                return requires_auth();
            }
            let event = match body.get("event") {
                Some(Value::String(s)) => s.clone(),
                other => other.map_or_else(|| "undefined".to_owned(), Value::to_string),
            };
            if event != "APPROVE"
                && text(body.get("body")).is_empty()
                && !body.get("comments").is_some_and(Value::is_array)
            {
                return error(422, "Validation Failed", None, &[]);
            }
            return json_response(
                200,
                &json!({
                    "id": 8000 + n,
                    "state": event,
                    "html_url": format!("{}/acme/app/pull/{n}#pullrequestreview-{}", self.opts.web, 8000 + n),
                }),
                &[],
            );
        }
        not_found()
    }

    fn issues(
        &self,
        state: &mut SimState,
        req: &SimRequest,
        rest: &[&str],
        body: &Value,
        login: Option<&str>,
    ) -> SimResponse {
        if rest.len() == 1 {
            if req.method == "POST" {
                let Some(login) = login else {
                    return requires_auth();
                };
                let title = text(body.get("title"));
                if title.trim().is_empty() {
                    return error(
                        422,
                        "Validation Failed",
                        Some(
                            json!([{ "resource": "Issue", "code": "missing_field", "field": "title" }]),
                        ),
                        &[],
                    );
                }
                let strings = |key: &str| -> Vec<String> {
                    body.get(key)
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let new = Issue {
                    number: Self::next_number(state),
                    title,
                    body: Some(text(body.get("body"))),
                    state: "open".to_owned(),
                    labels: strings("labels"),
                    assignees: strings("assignees"),
                    author: login.to_owned(),
                };
                let payload = self.issue_payload(&new);
                state.issues.push(new);
                return json_response(201, &payload, &[]);
            }
            let wanted = req.param("state").unwrap_or_else(|| "open".to_owned());
            let mut entries: Vec<Value> = self
                .all_issue_entries(state)
                .into_iter()
                .filter(|e| wanted == "all" || e["state"] == json!(wanted))
                .collect();
            if let Some(labels) = req.param("labels") {
                let want: Vec<&str> = labels.split(',').collect();
                entries.retain(|e| {
                    want.iter().all(|l| {
                        e["labels"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|x| x["name"] == json!(l))
                    })
                });
            }
            if let Some(assignee) = req.param("assignee") {
                entries.retain(|e| {
                    e["assignees"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a["login"] == json!(assignee))
                });
            }
            if let Some(creator) = req.param("creator") {
                entries.retain(|e| e["user"]["login"] == json!(creator));
            }
            let (slice, headers) = Self::paginate(state, req, &entries);
            return json_response(200, &json!(slice), &headers);
        }
        let n: u64 = rest[1].parse().unwrap_or(0);
        let entry = self
            .all_issue_entries(state)
            .into_iter()
            .find(|e| e["number"] == json!(n));
        let Some(entry) = entry else {
            return not_found();
        };
        if req.method == "PATCH" {
            if login.is_none() {
                return requires_auth();
            }
            let Some(issue) = state.issues.iter_mut().find(|i| i.number == n) else {
                return json_response(200, &entry, &[]);
            };
            if let Some(Value::String(t)) = body.get("title") {
                issue.title.clone_from(t);
            }
            if let Some(Value::String(b)) = body.get("body") {
                issue.body = Some(b.clone());
            }
            if let Some(Value::String(s)) = body.get("state")
                && (s == "open" || s == "closed")
            {
                issue.state.clone_from(s);
            }
            let strings = |v: &Value| -> Vec<String> {
                v.as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            };
            if let Some(labels) = body.get("labels").filter(|v| v.is_array()) {
                issue.labels = strings(labels);
            }
            if let Some(assignees) = body.get("assignees").filter(|v| v.is_array()) {
                issue.assignees = strings(assignees);
            }
            let issue = issue.clone();
            return json_response(200, &self.issue_payload(&issue), &[]);
        }
        json_response(200, &entry, &[])
    }

    fn search(&self, state: &SimState, req: &SimRequest) -> SimResponse {
        let q = req.param("q").unwrap_or_default();
        let wants_pr = q.contains("is:pr");
        let mut items: Vec<Value> = if wants_pr {
            state
                .prs
                .iter()
                .map(|p| {
                    let mut e = self.pr_payload(p, false);
                    e["pull_request"] = json!({});
                    e
                })
                .collect()
        } else {
            state.issues.iter().map(|i| self.issue_payload(i)).collect()
        };
        let wanted_state = ["is:open", "is:closed", "is:merged"]
            .iter()
            .filter_map(|s| q.find(s).map(|at| (at, &s[3..])))
            .min_by_key(|(at, _)| *at)
            .map(|(_, s)| s);
        match wanted_state {
            Some("merged") => items.retain(|e| !e["merged_at"].is_null()),
            Some(s) => items.retain(|e| e["state"] == json!(s)),
            None => {}
        }
        if q.contains("is:unmerged") {
            items.retain(|e| e["merged_at"].is_null());
        }
        if let Some(at) = q.find("author:") {
            let author: String = q[at + 7..]
                .chars()
                .take_while(|c| !c.is_whitespace())
                .collect();
            if !author.is_empty() {
                items.retain(|e| e["user"]["login"] == json!(author));
            }
        }
        let words: Vec<&str> = q
            .split(' ')
            .filter(|t| !t.contains(':') && !t.is_empty())
            .collect();
        let free = words.join(" ");
        if !free.is_empty() {
            let needle = free.to_lowercase();
            items.retain(|e| {
                e["title"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            });
        }
        let total = items.len();
        let (slice, headers) = Self::paginate(state, req, &items);
        json_response(
            200,
            &json!({ "total_count": total, "incomplete_results": false, "items": slice }),
            &headers,
        )
    }

    fn commits(&self, state: &SimState, rest: &[&str]) -> SimResponse {
        let reference = decode(rest.get(1).copied().unwrap_or_default());
        let known = state
            .prs
            .iter()
            .find(|p| p.head_sha == reference || p.head == reference);
        if known.is_none() && reference != "main" {
            return error(
                422,
                &format!("No commit found for SHA: {reference}"),
                None,
                &[],
            );
        }
        let commit_sha = known.map_or_else(|| sha(0x11), |p| p.head_sha.clone());
        match rest.get(2) {
            Some(&"status") => json_response(
                200,
                &json!({
                    "state": "pending",
                    "sha": commit_sha,
                    "total_count": 1,
                    "statuses": [{
                        "context": "ci/legacy",
                        "state": if known.is_some_and(|p| p.number == 7) { "success" } else { "pending" },
                        "target_url": "https://ci.example/1",
                        "description": "Legacy CI",
                    }],
                    "repository": repo_payload(&self.opts.web, "acme", "app", &[]),
                }),
                &[],
            ),
            Some(&"check-runs") => json_response(
                200,
                &json!({
                    "total_count": 2,
                    "check_runs": [
                        {
                            "name": "build",
                            "status": "completed",
                            "conclusion": "success",
                            "html_url": format!("{}/acme/app/runs/1", self.opts.web),
                            "output": { "title": "Build passed" },
                        },
                        {
                            "name": "lint",
                            "status": "completed",
                            "conclusion": "neutral",
                            "html_url": format!("{}/acme/app/runs/2", self.opts.web),
                            "output": { "title": null },
                        },
                    ],
                }),
                &[],
            ),
            _ => not_found(),
        }
    }

    fn contents(rest: &[&str]) -> SimResponse {
        let path = rest[1..]
            .iter()
            .map(|s| decode(s))
            .collect::<Vec<_>>()
            .join("/");
        let file =
            |name: &str, p: &str| json!({ "name": name, "path": p, "type": "file", "size": 10 });
        let dir =
            |name: &str, p: &str| json!({ "name": name, "path": p, "type": "dir", "size": 0 });
        let files: BTreeMap<&str, &str> = [
            (
                ".github/PULL_REQUEST_TEMPLATE.md",
                "## Summary\n\r\nWhat changed? ✨\n",
            ),
            ("PULL_REQUEST_TEMPLATE/bugfix.md", "## Bug\n"),
            ("PULL_REQUEST_TEMPLATE/feature.md", "## Feature\n"),
        ]
        .into_iter()
        .collect();
        if let Some(body) = files.get(path.as_str()) {
            return SimResponse {
                status: 200,
                headers: vec![(
                    "content-type".to_owned(),
                    "application/vnd.github.raw+json".to_owned(),
                )],
                body: (*body).to_owned(),
            };
        }
        match path.as_str() {
            ".github" => json_response(
                200,
                &json!([
                    dir("ISSUE_TEMPLATE", ".github/ISSUE_TEMPLATE"),
                    file(
                        "PULL_REQUEST_TEMPLATE.md",
                        ".github/PULL_REQUEST_TEMPLATE.md"
                    ),
                ]),
                &[],
            ),
            "" => json_response(
                200,
                &json!([
                    file("README.md", "README.md"),
                    dir("PULL_REQUEST_TEMPLATE", "PULL_REQUEST_TEMPLATE"),
                ]),
                &[],
            ),
            "PULL_REQUEST_TEMPLATE" => json_response(
                200,
                &json!([
                    file("bugfix.md", "PULL_REQUEST_TEMPLATE/bugfix.md"),
                    file("feature.md", "PULL_REQUEST_TEMPLATE/feature.md"),
                    file("notes.png", "PULL_REQUEST_TEMPLATE/notes.png"),
                ]),
                &[],
            ),
            _ => not_found(),
        }
    }

    fn graphql(state: &SimState, req: &SimRequest, login: Option<&str>) -> SimResponse {
        if login.is_none() {
            return error(
                401,
                "This endpoint requires you to be authenticated.",
                None,
                &[],
            );
        }
        let num = req.json()["variables"]["num"].as_u64();
        let Some(pr) = state.prs.iter().find(|p| Some(p.number) == num) else {
            return json_response(
                200,
                &json!({
                    "data": { "repository": { "pullRequest": null } },
                    "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve" }],
                }),
                &[],
            );
        };
        let decision = match pr.number {
            7 => json!("REVIEW_REQUIRED"),
            6 => json!("CHANGES_REQUESTED"),
            _ => Value::Null,
        };
        let mergeable = if pr.number == 6 {
            "CONFLICTING"
        } else {
            "MERGEABLE"
        };
        json_response(
            200,
            &json!({ "data": { "repository": { "pullRequest": { "reviewDecision": decision, "mergeable": mergeable } } } }),
            &[],
        )
    }
}

/// The github.com layout.
pub fn github_com_sim() -> GithubSimulator {
    GithubSimulator::new(SimOptions {
        origin: "https://api.github.com".to_owned(),
        web: "https://github.com".to_owned(),
        api_prefix: String::new(),
        graphql_path: "/graphql".to_owned(),
    })
}

/// The GitHub Enterprise Server layout.
pub fn ghes_sim() -> GithubSimulator {
    GithubSimulator::new(SimOptions {
        origin: "https://ghe.example.com/api/v3".to_owned(),
        web: "https://ghe.example.com".to_owned(),
        api_prefix: "/api/v3".to_owned(),
        graphql_path: "/api/graphql".to_owned(),
    })
}
