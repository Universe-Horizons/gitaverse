//! A small stateful GitLab API on 127.0.0.1 (ephemeral port), for integration tests that need
//! real HTTP: mutations, hangs, redirects, huge bodies (port of
//! `__fixtures__/fake-gitlab-server.ts`). It implements just what the tests use.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_hosting_common::test_support::TestHttpClient;
use gitaverse_hosting_common::test_support::{
    LoopbackResponse, LoopbackServer, RecordedRequest, Reply,
};
use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use gitaverse_ports::{HttpClientPort, HttpRequest, HttpResponse};
use serde_json::{Map, Value, json};

use super::payload;

pub const SERVER_TOKEN: &str = "glpat-FAKE-local-server";

/// What the server answers instead, for requests whose path ends with the key.
pub type Override = Arc<dyn Fn() -> Reply + Send + Sync>;

#[derive(Default)]
struct State {
    mrs: BTreeMap<u64, Map<String, Value>>,
    issues: BTreeMap<u64, Map<String, Value>>,
    overrides: Vec<(String, Override)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The server; dropping it stops it.
pub struct FakeGitlabServer {
    server: LoopbackServer,
    state: Arc<Mutex<State>>,
}

fn send(status: u16, data: &Value) -> Reply {
    LoopbackResponse::new(status).json(data).into()
}

fn send_with(status: u16, data: &Value, headers: &[(&str, &str)]) -> Reply {
    let mut res = LoopbackResponse::new(status).json(data);
    for (k, v) in headers {
        res = res.header(k, v);
    }
    res.into()
}

fn object(name: &str) -> Map<String, Value> {
    payload(name).as_object().unwrap().clone()
}

/// `decodeURIComponent` of a request path (invalid escapes kept as they are).
fn decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl FakeGitlabServer {
    pub fn start() -> Self {
        let state: Arc<Mutex<State>> = Arc::default();
        {
            let mut s = lock(&state);
            s.mrs.insert(7, object("mr-open"));
            s.issues.insert(3, object("issue"));
        }
        let handler_state = Arc::clone(&state);
        let origin: Arc<Mutex<String>> = Arc::default();
        let handler_origin = Arc::clone(&origin);
        let server =
            LoopbackServer::start(move |req| handle(&handler_state, &lock(&handler_origin), req))
                .unwrap();
        server.base_url().clone_into(&mut lock(&origin));
        Self { server, state }
    }

    /// `http://127.0.0.1:<port>`.
    pub fn origin(&self) -> String {
        self.server.base_url().to_owned()
    }

    /// `127.0.0.1:<port>`.
    pub fn host(&self) -> String {
        self.server.host()
    }

    /// Requests received so far.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.server.requests()
    }

    /// Answers requests whose path ends with `suffix` with `reply` (TS `overrides`).
    pub fn set_override(&self, suffix: &str, reply: impl Fn() -> Reply + Send + Sync + 'static) {
        lock(&self.state)
            .overrides
            .push((suffix.to_owned(), Arc::new(reply)));
    }
}

fn handle(state: &Mutex<State>, origin: &str, req: &RecordedRequest) -> Reply {
    let path = req.path().to_owned();
    let overrides: Vec<(String, Override)> = lock(state).overrides.clone();
    for (suffix, reply) in overrides {
        if path.ends_with(&suffix) {
            return reply();
        }
    }
    if req.header("authorization") != Some(&format!("Bearer {SERVER_TOKEN}")) {
        return send(401, &json!({ "message": "401 Unauthorized" }));
    }
    let path = decode(path.strip_prefix("/api/v4/").unwrap_or(&path));
    let body = req.body_text();
    let data: Map<String, Value> = if body.is_empty() {
        Map::new()
    } else {
        serde_json::from_str::<Value>(&body)
            .unwrap()
            .as_object()
            .cloned()
            .unwrap_or_default()
    };
    let m = req.method.as_str();
    if path == "user" {
        return send(200, &payload("user"));
    }
    let Some(rest) = path
        .strip_prefix("projects/acme/platform/app")
        .filter(|r| r.is_empty() || r.starts_with('/'))
    else {
        return send(404, &json!({ "message": "404 Project Not Found" }));
    };
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let mut s = lock(state);
    if rest.is_empty() {
        return send(200, &payload("project"));
    }
    if rest == "merge_requests" && m == "GET" {
        let list: Vec<Value> = s.mrs.values().cloned().map(Value::Object).collect();
        return send_with(200, &Value::Array(list), &[("x-next-page", "")]);
    }
    if rest == "merge_requests" && m == "POST" {
        let dup = s.mrs.values().any(|x| {
            x.get("state") == Some(&json!("opened"))
                && x.get("source_branch") == data.get("source_branch")
        });
        if dup {
            return send(
                409,
                &json!({ "message": ["Another open merge request already exists for this source branch: !7"] }),
            );
        }
        let iid = s.mrs.keys().max().copied().unwrap_or(0) + 1;
        let title = data
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut mr = object("mr-open");
        mr.insert("iid".into(), json!(iid));
        mr.insert(
            "draft".into(),
            json!(title.to_ascii_lowercase().starts_with("draft:")),
        );
        mr.insert("title".into(), json!(title));
        mr.insert("state".into(), json!("opened"));
        mr.insert("sha".into(), json!("e".repeat(40)));
        for k in ["source_branch", "target_branch", "description"] {
            mr.insert(k.into(), data.get(k).cloned().unwrap_or(Value::Null));
        }
        mr.insert(
            "web_url".into(),
            json!(format!("{origin}/acme/platform/app/-/merge_requests/{iid}")),
        );
        s.mrs.insert(iid, mr.clone());
        return send(201, &Value::Object(mr));
    }
    if let Some(one) = rest.strip_prefix("merge_requests/") {
        let (number, action) = match one.split_once('/') {
            Some((n, a)) => (n, Some(a)),
            None => (one, None),
        };
        if let Ok(number) = number.parse::<u64>() {
            let Some(mr) = s.mrs.get_mut(&number) else {
                return send(404, &json!({ "message": "404 Merge Request Not Found" }));
            };
            match action {
                None => return send(200, &Value::Object(mr.clone())),
                Some("approvals") => {
                    return send(200, &json!({ "approved_by": [], "approvals_left": 1 }));
                }
                Some("raw_diffs") => {
                    return LoopbackResponse::new(200)
                        .header("content-type", "text/plain")
                        .body("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n")
                        .into();
                }
                Some("merge") if m == "PUT" => {
                    if let Some(sha) = data.get("sha").and_then(Value::as_str)
                        && Some(sha) != mr.get("sha").and_then(Value::as_str)
                    {
                        return send(
                            409,
                            &json!({ "message": "SHA does not match HEAD of source branch" }),
                        );
                    }
                    mr.insert("state".into(), json!("merged"));
                    mr.insert("merge_commit_sha".into(), json!("f".repeat(40)));
                    return send(200, &Value::Object(mr.clone()));
                }
                _ => {}
            }
        }
    }
    if rest == "issues" && m == "GET" {
        let list: Vec<Value> = s.issues.values().cloned().map(Value::Object).collect();
        return send_with(200, &Value::Array(list), &[("x-next-page", "")]);
    }
    if rest == "issues" && m == "POST" {
        let title = data
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if title.trim().is_empty() {
            return send(400, &json!({ "message": "title is missing" }));
        }
        let iid = s.issues.keys().max().copied().unwrap_or(0) + 1;
        let mut issue = object("issue");
        issue.insert("iid".into(), json!(iid));
        issue.insert(
            "title".into(),
            data.get("title").cloned().unwrap_or(Value::Null),
        );
        issue.insert(
            "description".into(),
            data.get("description").cloned().unwrap_or(Value::Null),
        );
        issue.insert("state".into(), json!("opened"));
        s.issues.insert(iid, issue.clone());
        return send(201, &Value::Object(issue));
    }
    if let Some(number) = rest
        .strip_prefix("issues/")
        .and_then(|n| n.parse::<u64>().ok())
    {
        let Some(issue) = s.issues.get_mut(&number) else {
            return send(404, &json!({ "message": "404 Not found" }));
        };
        if m == "PUT" {
            if let Some(title) = data.get("title").filter(|t| t.is_string()) {
                issue.insert("title".into(), title.clone());
            }
            match data.get("state_event").and_then(Value::as_str) {
                Some("close") => {
                    issue.insert("state".into(), json!("closed"));
                }
                Some("reopen") => {
                    issue.insert("state".into(), json!("opened"));
                }
                _ => {}
            }
        }
        return send(200, &Value::Object(issue.clone()));
    }
    if rest == "repository/commits/b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3" {
        return send(
            200,
            &json!({ "id": "b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3" }),
        );
    }
    if rest.ends_with("/statuses") {
        return send_with(200, &payload("statuses"), &[("x-next-page", "")]);
    }
    if rest == "pipelines" || rest == "templates/merge_requests" {
        return send(200, &json!([]));
    }
    send(404, &json!({ "message": "404 Not Found" }))
}

/// A `TestHttpClient` that keeps a server alive as long as the connection using it (the
/// contract subject has no dispose hook; TS `dispose` stops the server).
pub struct ServerBoundClient {
    pub client: TestHttpClient,
    pub server: Arc<FakeGitlabServer>,
}

impl HttpClientPort for ServerBoundClient {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        self.client.request(request, opts)
    }
}
