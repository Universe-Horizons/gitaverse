//! A mocked hosting network for the end-to-end flows (port of `__fixtures__/hosting-sim.ts`):
//! small GitHub REST and GitLab v4 simulators with recorded-shape payloads (pull requests and
//! merge requests, issues, users, projects) behind an `HttpClientPort`, so nothing leaves the
//! process. TS routed undici through a `MockAgent` with network access disabled; here the port
//! itself routes by origin and refuses every other host. Tokens are obviously fake.
//!
//! Both simulators paginate (`Link: rel="next"` for GitHub, `x-next-page` for GitLab), record
//! every request and can be told to fail the next matching requests (rate limits).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{HeaderValue, HttpClientPort, HttpRequest, HttpResponse};
use serde_json::{Map, Value, json};

use super::lock;

pub const GITHUB_TOKEN: &str = "ghp_FAKEe2eTOKENfakeE2Etoken000001";
pub const GITLAB_TOKEN: &str = "glpat-FAKE-e2e-token-0001";

/// A parsed request URL (TS `URL`).
#[derive(Debug, Clone)]
pub struct SimUrl {
    pub origin: String,
    pub pathname: String,
    /// The raw query without `?` (empty when none).
    pub search: String,
}

impl SimUrl {
    fn parse(url: &str) -> Option<Self> {
        let scheme_end = url.find("://")?;
        let rest = &url[scheme_end + 3..];
        let path_start = rest.find(['/', '?']).unwrap_or(rest.len());
        let origin = format!("{}{}", &url[..scheme_end + 3], &rest[..path_start]);
        let tail = &rest[path_start..];
        let (path, query) = match tail.find('?') {
            Some(i) => (&tail[..i], &tail[i + 1..]),
            None => (tail, ""),
        };
        Some(Self {
            origin,
            pathname: if path.is_empty() {
                "/".to_owned()
            } else {
                path.to_owned()
            },
            search: query.to_owned(),
        })
    }

    /// The decoded value of query parameter `name`.
    pub fn param(&self, name: &str) -> Option<String> {
        self.search.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(k) == name).then(|| decode(v))
        })
    }

    /// This URL with query parameter `name` set to `value`.
    pub fn with_param(&self, name: &str, value: &str) -> String {
        let mut pairs: Vec<String> = self
            .search
            .split('&')
            .filter(|p| !p.is_empty())
            .filter(|p| decode(p.split_once('=').map_or(p, |(k, _)| k)) != name)
            .map(str::to_owned)
            .collect();
        pairs.push(format!("{name}={value}"));
        format!("{}{}?{}", self.origin, self.pathname, pairs.join("&"))
    }
}

/// Percent-decoding (TS `decodeURIComponent`; `+` stays as it is).
pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%' && i + 2 < bytes.len())
            .then(|| std::str::from_utf8(&bytes[i + 1..i + 3]).ok())
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(b) = hex {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A request as a simulator sees it.
#[derive(Debug, Clone)]
pub struct SimRequest {
    pub method: String,
    pub url: SimUrl,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
}

/// A simulator's answer.
#[derive(Debug, Clone)]
pub struct SimResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl SimResponse {
    fn new(status: u16, headers: &[(&str, &str)], body: Value) -> Self {
        Self {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body,
        }
    }
}

/// One request the simulator saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenRequest {
    pub method: String,
    pub path: String,
    pub authorized: bool,
}

type Matcher = Box<dyn Fn(&SimRequest) -> bool + Send + Sync>;

/// One scripted failure: answered instead of the normal response for matching requests.
struct Failure {
    matches: Matcher,
    response: SimResponse,
    remaining: usize,
}

/// Shared behaviour of the simulators: request log, scripted failures, authorization.
pub struct Simulator {
    token: &'static str,
    requests: Mutex<Vec<SeenRequest>>,
    failures: Mutex<Vec<Failure>>,
    pub(crate) items: Mutex<SimItems>,
}

/// The mutable data of a simulator.
#[derive(Default)]
pub struct SimItems {
    pub pulls: Vec<Value>,
    pub issues: Vec<Value>,
}

impl Simulator {
    fn new(token: &'static str, items: SimItems) -> Self {
        Self {
            token,
            requests: Mutex::default(),
            failures: Mutex::default(),
            items: Mutex::new(items),
        }
    }

    /// The requests seen so far.
    pub fn requests(&self) -> Vec<SeenRequest> {
        lock(&self.requests).clone()
    }

    /// The next `times` requests matching `matches` get `response`.
    pub fn fail_next(
        &self,
        matches: impl Fn(&SimRequest) -> bool + Send + Sync + 'static,
        status: u16,
        headers: &[(&str, &str)],
        body: Value,
        times: usize,
    ) {
        lock(&self.failures).push(Failure {
            matches: Box::new(matches),
            response: SimResponse::new(status, headers, body),
            remaining: times,
        });
    }

    fn handle(
        &self,
        r: &SimRequest,
        route: impl FnOnce(&Self, &SimRequest) -> SimResponse,
    ) -> SimResponse {
        let authorized = r.headers.get("authorization").map(String::as_str)
            == Some(&*format!("Bearer {}", self.token));
        let path = if r.url.search.is_empty() {
            r.url.pathname.clone()
        } else {
            format!("{}?{}", r.url.pathname, r.url.search)
        };
        lock(&self.requests).push(SeenRequest {
            method: r.method.clone(),
            path,
            authorized,
        });
        {
            let mut failures = lock(&self.failures);
            if let Some(f) = failures
                .iter_mut()
                .find(|f| f.remaining > 0 && (f.matches)(r))
            {
                f.remaining -= 1;
                return f.response.clone();
            }
        }
        if !authorized {
            return SimResponse::new(401, &[], json!({ "message": "Bad credentials" }));
        }
        route(self, r)
    }

    /// The pull requests (GitHub) or merge requests (GitLab).
    pub fn pulls(&self) -> Vec<Value> {
        lock(&self.items).pulls.clone()
    }
}

/// `per_page` items of `items` starting at `page` (1-based) and the next page.
fn slice(items: &[Value], url: &SimUrl, default_per_page: usize) -> (Vec<Value>, Option<usize>) {
    let per_page: usize = url
        .param("per_page")
        .and_then(|p| p.parse().ok())
        .unwrap_or(default_per_page);
    let page: usize = url.param("page").and_then(|p| p.parse().ok()).unwrap_or(1);
    let start = (page - 1) * per_page;
    let out: Vec<Value> = items.iter().skip(start).take(per_page).cloned().collect();
    let next = (start + per_page < items.len()).then_some(page + 1);
    (out, next)
}

fn sha(n: u64) -> String {
    format!("{n:02x}").repeat(20).chars().take(40).collect()
}

fn merge(base: &Value, extra: &Value) -> Value {
    let mut m: Map<String, Value> = base.as_object().cloned().unwrap_or_default();
    if let Some(e) = extra.as_object() {
        for (k, v) in e {
            m.insert(k.clone(), v.clone());
        }
    }
    Value::Object(m)
}

// --- GitHub (api.github.com) ---------------------------------------------------------------------

fn gh_user(login: &str) -> Value {
    let id = login.len() * 1000;
    json!({
        "login": login,
        "id": id,
        "avatar_url": format!("https://avatars.githubusercontent.com/u/{id}?v=4"),
        "type": "User",
    })
}

fn gh_repo(owner: &str, name: &str) -> Value {
    json!({
        "id": 1_296_269,
        "name": name,
        "full_name": format!("{owner}/{name}"),
        "owner": gh_user(owner),
        "private": false,
        "html_url": format!("https://github.com/{owner}/{name}"),
        "description": "Example repository",
        "fork": false,
        "pushed_at": "2025-06-01T12:00:00Z",
        "updated_at": "2025-05-30T12:00:00Z",
        "clone_url": format!("https://github.com/{owner}/{name}.git"),
        "ssh_url": format!("git@github.com:{owner}/{name}.git"),
        "default_branch": "main",
    })
}

fn gh_pull(n: u64, head: &str, base: &str, title: &str) -> Value {
    let repo = gh_repo("acme", "app");
    json!({
        "number": n,
        "state": "open",
        "title": title,
        "body": format!("Body of {n}"),
        "draft": false,
        "user": gh_user("ann"),
        "html_url": format!("https://github.com/acme/app/pull/{n}"),
        "head": { "ref": head, "sha": sha(n), "repo": repo },
        "base": { "ref": base, "sha": sha(200), "repo": repo },
        "labels": [{ "name": "enhancement" }],
        "assignees": [],
        "requested_reviewers": [],
        "mergeable": null,
        "created_at": "2025-05-01T10:00:00Z",
        "updated_at": "2025-05-02T10:00:00Z",
        "merged_at": null,
    })
}

fn gh_issue(n: u64, title: &str) -> Value {
    json!({
        "number": n,
        "state": "open",
        "title": title,
        "body": "",
        "user": gh_user("bob"),
        "html_url": format!("https://github.com/acme/app/issues/{n}"),
        "labels": [{ "name": "bug" }],
        "assignees": [],
        "created_at": "2025-04-01T10:00:00Z",
        "updated_at": "2025-04-02T10:00:00Z",
    })
}

/// GitHub REST for the repository `acme/app` and the user `ann`.
pub fn github_sim() -> Simulator {
    let mut items = SimItems::default();
    // 5 open pull requests (newest first, as `sort=created&direction=desc` asks).
    for n in (11..=15).rev() {
        items.pulls.push(gh_pull(
            n,
            &format!("feature/f{n}"),
            "main",
            &format!("Pull {n}"),
        ));
    }
    items.issues.push(gh_issue(7, "Crash on start"));
    items.issues.push(gh_issue(6, "Slow graph"));
    // The issues endpoint also returns pull requests; the adapter must filter them out.
    items.issues.push(merge(
        &gh_issue(15, "Pull 15"),
        &json!({ "pull_request": { "url": "x" } }),
    ));
    Simulator::new(GITHUB_TOKEN, items)
}

fn github_route(sim: &Simulator, r: &SimRequest) -> SimResponse {
    let path = r.url.pathname.as_str();
    let json_type = [("content-type", "application/json; charset=utf-8")];
    let paged = |items: &[Value]| {
        let (page, next) = slice(items, &r.url, 30);
        let mut res = SimResponse::new(200, &json_type, Value::Array(page));
        if let Some(next) = next {
            res.headers.insert(
                "link".to_owned(),
                format!(
                    "<{}>; rel=\"next\"",
                    r.url.with_param("page", &next.to_string())
                ),
            );
        }
        res
    };
    match (r.method.as_str(), path) {
        ("GET", "/user") => SimResponse::new(
            200,
            &json_type,
            merge(&gh_user("ann"), &json!({ "name": "Ann A" })),
        ),
        ("GET", "/repos/acme/app") => SimResponse::new(200, &json_type, gh_repo("acme", "app")),
        ("GET", "/repos/acme/app/pulls") => paged(&sim.pulls()),
        ("POST", "/repos/acme/app/pulls") => {
            let req: Value =
                serde_json::from_str(r.body.as_deref().unwrap_or("{}")).unwrap_or_default();
            let mut items = lock(&sim.items);
            let n = 16 + items.pulls.len() as u64 - 5;
            let text = |k: &str| req[k].as_str().unwrap_or_default().to_owned();
            let pr = merge(
                &gh_pull(n, &text("head"), &text("base"), &text("title")),
                &json!({ "body": req["body"], "draft": req["draft"] == true }),
            );
            items.pulls.insert(0, pr.clone());
            SimResponse::new(201, &json_type, pr)
        }
        ("GET", "/repos/acme/app/issues") => {
            let issues = lock(&sim.items).issues.clone();
            paged(&issues)
        }
        _ => SimResponse::new(404, &json_type, json!({ "message": "Not Found" })),
    }
}

// --- GitLab (gitlab.com/api/v4) ------------------------------------------------------------------

fn gl_user(id: u64, username: &str, name: &str) -> Value {
    json!({
        "id": id,
        "username": username,
        "name": name,
        "state": "active",
        "avatar_url": null,
        "web_url": format!("https://gitlab.com/{username}"),
    })
}

fn gl_project() -> Value {
    json!({
        "id": 42,
        "description": "The app",
        "name": "app",
        "name_with_namespace": "Acme / app",
        "path": "app",
        "path_with_namespace": "acme/app",
        "created_at": "2023-05-01T10:00:00.000Z",
        "default_branch": "main",
        "visibility": "private",
        "ssh_url_to_repo": "git@gitlab.com:acme/app.git",
        "http_url_to_repo": "https://gitlab.com/acme/app.git",
        "web_url": "https://gitlab.com/acme/app",
        "last_activity_at": "2024-03-05T12:30:45.123Z",
        "namespace": { "id": 7, "name": "acme", "path": "acme", "kind": "group", "full_path": "acme" },
    })
}

fn gl_mr(iid: u64, source: &str, title: &str, target: &str) -> Value {
    json!({
        "id": 9000 + iid,
        "iid": iid,
        "project_id": 42,
        "title": title,
        "description": format!("Description {iid}"),
        "state": "opened",
        "created_at": "2024-03-01T08:00:00.000Z",
        "updated_at": "2024-03-02T09:15:30.500Z",
        "merged_at": null,
        "closed_at": null,
        "target_branch": target,
        "source_branch": source,
        "source_project_id": 42,
        "target_project_id": 42,
        "labels": ["backend"],
        "draft": false,
        "work_in_progress": false,
        "assignees": [],
        "reviewers": [],
        "author": gl_user(1, "ann", "Ann A"),
        "sha": sha(iid),
        "merge_status": "can_be_merged",
        "detailed_merge_status": "mergeable",
        "has_conflicts": false,
        "web_url": format!("https://gitlab.com/acme/app/-/merge_requests/{iid}"),
        "diff_refs": { "base_sha": sha(201), "head_sha": sha(iid), "start_sha": sha(202) },
    })
}

fn gl_issue(iid: u64, title: &str) -> Value {
    json!({
        "id": 5000 + iid,
        "iid": iid,
        "project_id": 42,
        "title": title,
        "description": "",
        "state": "opened",
        "created_at": "2024-02-10T10:00:00Z",
        "updated_at": "2024-02-11T11:00:00Z",
        "labels": ["bug"],
        "assignees": [],
        "author": gl_user(2, "bob", "Bob"),
        "web_url": format!("https://gitlab.com/acme/app/-/issues/{iid}"),
    })
}

/// GitLab v4 for the project `acme/app` and the user `ann`.
pub fn gitlab_sim() -> Simulator {
    let mut items = SimItems::default();
    for iid in (1..=5).rev() {
        items.pulls.push(gl_mr(
            iid,
            &format!("topic-{iid}"),
            &format!("MR {iid}"),
            "main",
        ));
    }
    items.issues.push(gl_issue(3, "Retries missing"));
    Simulator::new(GITLAB_TOKEN, items)
}

fn gitlab_route(sim: &Simulator, r: &SimRequest) -> SimResponse {
    let json_type = [("content-type", "application/json")];
    let decoded = decode(&r.url.pathname);
    let path = decoded.strip_prefix("/api/v4/").unwrap_or(&decoded);
    let paged = |items: &[Value]| {
        let (page, next) = slice(items, &r.url, 20);
        let next = next.map(|n| n.to_string()).unwrap_or_default();
        SimResponse::new(
            200,
            &[("content-type", "application/json"), ("x-next-page", &next)],
            Value::Array(page),
        )
    };
    if r.method == "GET" && path == "user" {
        return SimResponse::new(200, &json_type, gl_user(1, "ann", "Ann A"));
    }
    let Some(rest) = path.strip_prefix("projects/acme/app") else {
        return SimResponse::new(
            404,
            &json_type,
            json!({ "message": "404 Project Not Found" }),
        );
    };
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    match (r.method.as_str(), rest) {
        ("GET", "") => SimResponse::new(200, &json_type, gl_project()),
        ("GET", "merge_requests") => paged(&sim.pulls()),
        ("POST", "merge_requests") => {
            let req: Value =
                serde_json::from_str(r.body.as_deref().unwrap_or("{}")).unwrap_or_default();
            let mut items = lock(&sim.items);
            let iid = 6 + items.pulls.len() as u64 - 5;
            let text = |k: &str| req[k].as_str().unwrap_or_default().to_owned();
            let mr = merge(
                &gl_mr(
                    iid,
                    &text("source_branch"),
                    &text("title"),
                    &text("target_branch"),
                ),
                &json!({ "description": req["description"] }),
            );
            items.pulls.insert(0, mr.clone());
            SimResponse::new(201, &json_type, mr)
        }
        ("GET", "issues") => {
            let issues = lock(&sim.items).issues.clone();
            paged(&issues)
        }
        (_, "templates/merge_requests") => SimResponse::new(200, &json_type, json!([])),
        _ => SimResponse::new(404, &json_type, json!({ "message": "404 Not Found" })),
    }
}

// --- the HTTP client ---------------------------------------------------------------------------

/// The mocked network: both simulators behind one `HttpClientPort` (no other host is reachable).
pub struct HostingNetwork {
    pub github: Arc<Simulator>,
    pub gitlab: Arc<Simulator>,
}

impl HostingNetwork {
    /// Mounts the simulators (TS `mockHostingNetwork`).
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            github: Arc::new(github_sim()),
            gitlab: Arc::new(gitlab_sim()),
        })
    }
}

fn header_text(v: &HeaderValue) -> String {
    match v {
        HeaderValue::Plain(s) => s.clone(),
        HeaderValue::Secret(s) => s.expose().to_owned(),
    }
}

impl HttpClientPort for HostingNetwork {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        let answer = (|| {
            opts.cancel.check()?;
            let url = SimUrl::parse(&request.url).ok_or_else(|| {
                AppError::new(
                    ErrorCode::InvalidArgument,
                    Message::new("test.net", "bad URL"),
                )
            })?;
            let r = SimRequest {
                method: request.method.as_str().to_owned(),
                headers: request
                    .headers
                    .iter()
                    .map(|(k, v)| (k.to_lowercase(), header_text(v)))
                    .collect(),
                body: request
                    .body
                    .as_ref()
                    .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned()),
                url,
            };
            let res = match r.url.origin.as_str() {
                "https://api.github.com" => self.github.handle(&r, github_route),
                "https://gitlab.com" => self.gitlab.handle(&r, gitlab_route),
                other => {
                    // Net connect is disabled: every other origin fails.
                    return Err(AppError::new(
                        ErrorCode::Io,
                        Message::new("test.net", format!("network disabled for {other}")),
                    )
                    .retryable(true));
                }
            };
            let body = match &res.body {
                Value::String(s) => s.clone().into_bytes(),
                other => serde_json::to_vec(other).unwrap_or_default(),
            };
            Ok(HttpResponse {
                status: res.status,
                headers: res.headers,
                body,
                url: request.url.clone(),
            })
        })();
        Box::pin(std::future::ready(answer))
    }
}
