//! A stateful in-memory Azure DevOps (REST 7.1), the port of `__fixtures__/fake-azure.ts`. It
//! speaks the JSON shapes recorded from the real service (see the TS package's `recorded/`),
//! enforces PAT authentication and can inject failures per request. Unit-style tests reach it
//! through `FakeHttpClient`, the loopback tests through a real HTTP server.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_hosting_common::js::encode_uri_component;
use gitaverse_hosting_common::web::base64;
use gitaverse_ports::{HeaderValue, HttpRequest};
use gitaverse_testing::http::FakeHttpResponse;
use serde_json::{Map, Value, json};
use url::Url;

pub const ORG: &str = "acme";
pub const PROJECT: &str = "Web";
pub const PROJECT_ID: &str = "11111111-1111-4111-8111-111111111111";
pub const REPO_ID: &str = "22222222-2222-4222-8222-222222222222";
pub const FORK_ID: &str = "33333333-3333-4333-8333-333333333333";
pub const COLLECTION_ID: &str = "44444444-4444-4444-8444-444444444444";
pub const ME_ID: &str = "55555555-5555-4555-8555-555555555555";
pub const OTHER_ID: &str = "66666666-6666-4666-8666-666666666666";
pub const FAKE_TOKEN: &str = "fake-azure-pat-0000";

/// `n` as a 40-digit lower-case hex sha.
pub fn sha(n: u64) -> String {
    format!("{n:040x}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeUser {
    pub id: String,
    pub unique_name: String,
    pub display_name: String,
}

pub fn me() -> FakeUser {
    FakeUser {
        id: ME_ID.into(),
        unique_name: "ada@example.com".into(),
        display_name: "Ada Lovelace".into(),
    }
}

pub fn other() -> FakeUser {
    FakeUser {
        id: OTHER_ID.into(),
        unique_name: "grace@example.com".into(),
        display_name: "Grace Hopper".into(),
    }
}

#[derive(Debug, Clone)]
pub struct FakeReviewer {
    pub user: FakeUser,
    pub vote: i64,
    pub is_container: bool,
}

#[derive(Debug, Clone)]
pub struct FakePr {
    pub id: u64,
    pub title: String,
    pub description: Option<String>,
    /// `active`, `completed` or `abandoned`.
    pub status: String,
    pub is_draft: bool,
    pub creator: FakeUser,
    pub source: String,
    pub target: String,
    pub source_sha: String,
    pub target_sha: String,
    pub merge_sha: Option<String>,
    pub merge_status: String,
    pub reviewers: Vec<FakeReviewer>,
    pub labels: Vec<String>,
    pub created: String,
    pub closed: Option<String>,
    pub fork_repo_id: Option<String>,
    /// Polls of GET before a PATCH-completed PR shows as completed.
    pub completion_polls: u32,
    pub pending_polls: u32,
}

impl FakePr {
    /// A PR with the TS `makePr` defaults.
    pub fn new(id: u64, title: &str, source: &str, target: &str, source_sha: String) -> Self {
        Self {
            id,
            title: title.into(),
            description: None,
            status: "active".into(),
            is_draft: false,
            creator: me(),
            source: source.into(),
            target: target.into(),
            source_sha,
            target_sha: sha(1),
            merge_sha: None,
            merge_status: "succeeded".into(),
            reviewers: vec![FakeReviewer {
                user: other(),
                vote: 0,
                is_container: false,
            }],
            labels: vec!["ui".into()],
            created: "2024-01-15T09:30:00.1234567Z".into(),
            closed: None,
            fork_repo_id: None,
            completion_polls: 0,
            pending_polls: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FakeWorkItem {
    pub id: u64,
    pub project: String,
    pub fields: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub struct FakeRepo {
    pub id: String,
    pub name: String,
    pub default_branch: Option<String>,
    pub parent_id: Option<String>,
    pub initialized: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FakeChange {
    pub path: String,
    pub original_path: Option<String>,
    pub change_type: String,
    pub folder: bool,
}

impl FakeChange {
    pub fn new(path: &str, change_type: &str) -> Self {
        Self {
            path: path.into(),
            change_type: change_type.into(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct FakeStatus {
    pub state: String,
    pub genre: Option<String>,
    pub name: String,
    pub target_url: Option<String>,
    pub description: Option<String>,
}

impl FakeStatus {
    pub fn new(state: &str, genre: Option<&str>, name: &str) -> Self {
        Self {
            state: state.into(),
            genre: genre.map(str::to_owned),
            name: name.into(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct FakeBuild {
    pub source_version: String,
    pub status: String,
    pub result: Option<String>,
    pub definition: String,
    pub number: String,
}

#[derive(Debug, Clone)]
pub struct FakeThread {
    pub id: u64,
    pub pr_id: u64,
    pub content: String,
    pub comments: Vec<u64>,
    pub deleted: bool,
    pub context: Option<Value>,
}

/// One logged request.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Option<Value>,
    pub headers: BTreeMap<String, String>,
}

impl LogEntry {
    /// `URLSearchParams.get`.
    pub fn q(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// `URLSearchParams.has`.
    pub fn has(&self, key: &str) -> bool {
        self.q(key).is_some()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// How the fake answers a refused credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignIn {
    /// 401 with a JSON body (default).
    Status,
    /// The 203 HTML sign-in page Azure serves for a bad PAT.
    Html203,
    /// A 302 to the sign-in page.
    Redirect302,
}

type Matcher = Box<dyn Fn(&str, &str) -> bool + Send>;
type Responder = Box<dyn FnMut() -> Option<FakeHttpResponse> + Send>;

struct Injection {
    matcher: Matcher,
    respond: Responder,
    once: bool,
}

/// An insertion-ordered string map (TS `Map<string, string>`).
#[derive(Debug, Clone, Default)]
pub struct OrderedMap(pub Vec<(String, String)>);

impl OrderedMap {
    pub fn set(&mut self, key: &str, value: &str) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => value.clone_into(&mut slot.1),
            None => self.0.push((key.to_owned(), value.to_owned())),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The mutable state of the fake (TS `FakeAzure` fields).
pub struct AzureState {
    pub repos: Vec<FakeRepo>,
    pub prs: Vec<FakePr>,
    pub work_items: Vec<FakeWorkItem>,
    /// `<sha>:<path>` to content.
    pub files: BTreeMap<String, Vec<u8>>,
    pub changes: Vec<FakeChange>,
    pub statuses: Vec<FakeStatus>,
    pub builds: Vec<FakeBuild>,
    pub refs: OrderedMap,
    pub identities: Vec<FakeUser>,
    pub threads: Vec<FakeThread>,
    pub templates: OrderedMap,
    injections: Vec<Injection>,
    pub log: Vec<LogEntry>,
    pub token: Option<String>,
    pub sign_in: SignIn,
    pub public_reads: bool,
    pub fail_push: bool,
    pub fail_thread_at: Option<u32>,
    pub next_thread: u64,
    pub next_comment: u64,
    pub next_pr: u64,
    pub next_item: u64,
    pub threads_created: u32,
    pub page_size_cap: usize,
    /// When set, repository, fork and ref listings page with `x-ms-continuationtoken`.
    pub continuation_page_size: Option<usize>,
}

impl AzureState {
    pub fn make_item(
        &self,
        id: u64,
        work_item_type: &str,
        fields: Value,
        project: &str,
    ) -> FakeWorkItem {
        let me = me();
        let mut all = Map::new();
        all.insert("System.TeamProject".into(), project.into());
        all.insert("System.WorkItemType".into(), work_item_type.into());
        all.insert(
            "System.CreatedBy".into(),
            json!({ "displayName": me.display_name, "uniqueName": me.unique_name }),
        );
        all.insert("System.CreatedDate".into(), "2024-01-10T08:00:00Z".into());
        all.insert(
            "System.ChangedDate".into(),
            format!("2024-01-1{}T08:00:00Z", id % 10).into(),
        );
        if let Value::Object(extra) = fields {
            all.extend(extra);
        }
        FakeWorkItem {
            id,
            project: project.into(),
            fields: all,
        }
    }

    /// Requests with `method` whose decoded path satisfies `pattern`.
    pub fn count(&self, method: &str, pattern: impl Fn(&str) -> bool) -> usize {
        self.log
            .iter()
            .filter(|l| l.method == method && pattern(&l.path))
            .count()
    }

    pub fn file(&mut self, sha: &str, path: &str, content: impl AsRef<[u8]>) {
        self.files
            .insert(format!("{sha}:{path}"), content.as_ref().to_vec());
    }
}

/// The fake service; clones share the state.
#[derive(Clone)]
pub struct FakeAzure {
    inner: Arc<Mutex<AzureState>>,
}

impl Default for FakeAzure {
    fn default() -> Self {
        Self::new()
    }
}

fn json_response(status: u16, body: &Value) -> FakeHttpResponse {
    FakeHttpResponse::status(status)
        .header("content-type", "application/json; charset=utf-8")
        .body(body.to_string())
}

fn not_found(message: &str, type_key: &str) -> FakeHttpResponse {
    json_response(404, &json!({ "message": message, "typeKey": type_key }))
}

fn no_route(method: &str, rest: &str) -> FakeHttpResponse {
    not_found(
        &format!("No route {method} {rest}"),
        "VssResourceNotFoundException",
    )
}

/// `decodeURIComponent` of a path (lossless for the paths the tests use).
fn decode_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let (b'%', Some(v)) = (b, hex) {
            out.push(v);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The content of a `'…'` WIQL literal at the start of `s` (quotes doubled inside) and the rest.
fn wiql_literal(s: &str) -> Option<(String, &str)> {
    let body = s.strip_prefix('\'')?;
    let mut out = String::new();
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\'' {
            if chars.peek().map(|(_, n)| *n) == Some('\'') {
                chars.next();
                out.push('\'');
                continue;
            }
            return Some((out, body.get(i + 1..).unwrap_or_default()));
        }
        out.push(c);
    }
    None
}

/// Every literal following `prefix` in `query` (TS `matchAll(/<prefix>'((?:[^']|'')*)'/g)`).
fn literals_after(query: &str, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = query;
    while let Some(at) = rest.find(prefix) {
        let from = rest.get(at + prefix.len()..).unwrap_or_default();
        match wiql_literal(from) {
            Some((lit, after)) => {
                out.push(lit);
                rest = after;
            }
            None => rest = from,
        }
    }
    out
}

impl FakeAzure {
    pub fn new() -> Self {
        let mut state = AzureState {
            repos: vec![
                FakeRepo {
                    id: REPO_ID.into(),
                    name: "app".into(),
                    default_branch: Some("refs/heads/main".into()),
                    parent_id: None,
                    initialized: true,
                },
                FakeRepo {
                    id: FORK_ID.into(),
                    name: "app-fork".into(),
                    default_branch: Some("refs/heads/main".into()),
                    parent_id: Some(REPO_ID.into()),
                    initialized: true,
                },
            ],
            prs: Vec::new(),
            work_items: Vec::new(),
            files: BTreeMap::new(),
            changes: Vec::new(),
            statuses: Vec::new(),
            builds: Vec::new(),
            refs: OrderedMap::default(),
            identities: vec![me(), other()],
            threads: Vec::new(),
            templates: OrderedMap::default(),
            injections: Vec::new(),
            log: Vec::new(),
            token: Some(FAKE_TOKEN.into()),
            sign_in: SignIn::Status,
            public_reads: false,
            fail_push: false,
            fail_thread_at: None,
            next_thread: 100,
            next_comment: 1,
            next_pr: 100,
            next_item: 500,
            threads_created: 0,
            page_size_cap: 1000,
            continuation_page_size: None,
        };
        state.refs.set("refs/heads/main", &sha(1));
        state.refs.set("refs/heads/feature", &sha(2));
        state.prs.push(FakePr::new(
            7,
            "Add login page",
            "refs/heads/feature",
            "refs/heads/main",
            sha(2),
        ));
        let mut old = FakePr::new(8, "Old idea", "refs/heads/old", "refs/heads/main", sha(3));
        old.status = "abandoned".into();
        old.closed = Some("2024-02-01T10:00:00Z".into());
        state.prs.push(old);
        let mut shipped = FakePr::new(
            9,
            "Shipped fix",
            "refs/heads/fix",
            "refs/heads/main",
            sha(4),
        );
        shipped.status = "completed".into();
        shipped.merge_sha = Some(sha(5));
        shipped.closed = Some("2024-03-01T10:00:00Z".into());
        state.prs.push(shipped);
        let items = [
            state.make_item(
                12,
                "Issue",
                json!({
                    "System.Title": "Crash on start",
                    "System.State": "To Do",
                    "System.StateCategory": "Proposed",
                    "System.Description": "<div>It <b>crashes</b><br>always &amp; ever</div>",
                    "System.Tags": "bug; urgent",
                    "System.AssignedTo": { "displayName": "Grace Hopper", "uniqueName": "grace@example.com" },
                }),
                PROJECT,
            ),
            state.make_item(
                13,
                "Issue",
                json!({
                    "System.Title": "Old thing",
                    "System.State": "Done",
                    "System.StateCategory": "Completed",
                }),
                PROJECT,
            ),
            state.make_item(
                14,
                "Issue",
                json!({
                    "System.Title": "Other project item",
                    "System.State": "To Do",
                    "System.StateCategory": "Proposed",
                }),
                "Elsewhere",
            ),
        ];
        state.work_items.extend(items);
        state.file(&sha(1), "/src/a.txt", "one\ntwo\nthree\n");
        state.file(&sha(2), "/src/a.txt", "one\nTWO\nthree\nfour\n");
        state.file(&sha(2), "/src/new.txt", "fresh\n");
        state.file(&sha(1), "/src/gone.txt", "bye\n");
        state.file(&sha(1), "/img.bin", [0u8, 1]);
        state.file(&sha(2), "/img.bin", [0u8, 2]);
        state.changes.extend([
            FakeChange {
                folder: true,
                ..FakeChange::new("/src", "edit")
            },
            FakeChange::new("/src/a.txt", "edit"),
            FakeChange::new("/src/new.txt", "add"),
            FakeChange::new("/src/gone.txt", "delete"),
            FakeChange::new("/img.bin", "edit"),
        ]);
        state.statuses.push(FakeStatus {
            target_url: Some("https://ci.example.com/1".into()),
            description: Some("passed".into()),
            ..FakeStatus::new("succeeded", Some("ci"), "unit")
        });
        state
            .templates
            .set("/.azuredevops/pull_request_template.md", "## Summary\n");
        Self {
            inner: Arc::new(Mutex::new(state)),
        }
    }

    /// The state, locked.
    pub fn state(&self) -> MutexGuard<'_, AzureState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes the next matching request answer with `respond` (once unless `once` is false); a
    /// responder returning `None` lets the request through.
    pub fn inject(
        &self,
        matcher: impl Fn(&str, &str) -> bool + Send + 'static,
        respond: impl FnMut() -> Option<FakeHttpResponse> + Send + 'static,
        once: bool,
    ) {
        self.state().injections.push(Injection {
            matcher: Box::new(matcher),
            respond: Box::new(respond),
            once,
        });
    }

    /// Answers like `inject` with a fixed status and JSON-ish body text.
    pub fn inject_status(
        &self,
        matcher: impl Fn(&str, &str) -> bool + Send + 'static,
        status: u16,
        body: &str,
        once: bool,
    ) {
        let body = body.to_owned();
        self.inject(
            matcher,
            move || Some(FakeHttpResponse::status(status).body(&body)),
            once,
        );
    }

    pub fn count(&self, method: &str, pattern: impl Fn(&str) -> bool) -> usize {
        self.state().count(method, pattern)
    }

    pub fn log(&self) -> Vec<LogEntry> {
        self.state().log.clone()
    }

    /// Serves one request (TS `handler`).
    pub fn handle(&self, req: &HttpRequest) -> FakeHttpResponse {
        let Ok(url) = Url::parse(&req.url) else {
            return FakeHttpResponse::status(400);
        };
        let path = decode_path(url.path());
        let body = match &req.body {
            Some(b) if !b.as_bytes().is_empty() => serde_json::from_slice(b.as_bytes()).ok(),
            _ => None,
        };
        let headers: BTreeMap<String, String> = req
            .headers
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    HeaderValue::Plain(s) => s.clone(),
                    HeaderValue::Secret(s) => s.expose().to_owned(),
                };
                (k.to_lowercase(), value)
            })
            .collect();
        let query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let method = req.method.as_str().to_owned();
        let mut state = self.state();
        state.log.push(LogEntry {
            method: method.clone(),
            path: path.clone(),
            query: query.clone(),
            body: body.clone(),
            headers: headers.clone(),
        });
        let mut i = 0;
        while i < state.injections.len() {
            let hit = state
                .injections
                .get(i)
                .is_some_and(|inj| (inj.matcher)(&method, &path));
            if hit {
                let answer = state.injections.get_mut(i).and_then(|inj| (inj.respond)());
                if let Some(answer) = answer {
                    if state.injections.get(i).is_some_and(|inj| inj.once) {
                        state.injections.remove(i);
                    }
                    return answer;
                }
            }
            i += 1;
        }
        if let Some(denied) = state.authenticate(headers.get("authorization"), &method) {
            return denied;
        }
        let host = url.host_str().unwrap_or_default().to_owned();
        state.route(&method, &path, &query, body.as_ref(), &host)
    }
}

fn q<'a>(query: &'a [(String, String)], key: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

impl AzureState {
    fn authenticate(&self, header: Option<&String>, method: &str) -> Option<FakeHttpResponse> {
        if let (Some(token), Some(header)) = (&self.token, header) {
            let basic = format!("Basic {}", base64(format!(":{token}").as_bytes()));
            let bearer = format!("Bearer {token}");
            if *header == basic || *header == bearer {
                return None;
            }
        }
        if header.is_none() && self.public_reads && method == "GET" {
            return None;
        }
        Some(match self.sign_in {
            SignIn::Html203 => FakeHttpResponse::status(203)
                .header("content-type", "text/html")
                .body("<html><title>Sign In</title></html>"),
            SignIn::Redirect302 => FakeHttpResponse::status(302).header(
                "location",
                "https://spsprodweu1.vssps.visualstudio.com/_signin?realm=dev.azure.com",
            ),
            SignIn::Status => json_response(
                401,
                &json!({
                    "message": "TF400813: The user is not authorized to access this resource.",
                    "typeKey": "UnauthorizedRequestException",
                }),
            ),
        })
    }

    fn repo_index(&self, name_or_id: &str) -> Option<usize> {
        self.repos
            .iter()
            .position(|r| r.id == name_or_id || r.name.to_lowercase() == name_or_id.to_lowercase())
    }

    pub fn repo_json(&self, r: &FakeRepo, project: &str) -> Value {
        let (p, n) = (encode_uri_component(project), encode_uri_component(&r.name));
        let base = format!("https://dev.azure.com/{ORG}/{p}/_git/{n}");
        let mut out = json!({
            "id": r.id,
            "name": r.name,
            "url": format!("https://dev.azure.com/{ORG}/{PROJECT_ID}/_apis/git/repositories/{}", r.id),
            "project": {
                "id": PROJECT_ID,
                "name": project,
                "state": "wellFormed",
                "visibility": "private",
                "lastUpdateTime": "2024-02-20T12:00:00.5Z",
            },
            "size": 1024,
            "remoteUrl": format!("https://{ORG}@dev.azure.com/{ORG}/{p}/_git/{n}"),
            "sshUrl": format!("git@ssh.dev.azure.com:v3/{ORG}/{p}/{n}"),
            "webUrl": base,
            "isDisabled": false,
        });
        if let Some(branch) = &r.default_branch {
            out["defaultBranch"] = branch.as_str().into();
        }
        let parent = r
            .parent_id
            .as_ref()
            .and_then(|pid| self.repos.iter().find(|x| &x.id == pid));
        if let Some(parent) = parent {
            out["isFork"] = true.into();
            out["parentRepository"] = json!({
                "id": parent.id,
                "name": parent.name,
                "project": { "id": PROJECT_ID, "name": project },
                "remoteUrl": format!("https://{ORG}@dev.azure.com/{ORG}/{project}/_git/{}", parent.name),
            });
        }
        out
    }

    fn user_json(u: &FakeUser) -> Value {
        json!({
            "id": u.id,
            "displayName": u.display_name,
            "uniqueName": u.unique_name,
            "url": format!("https://spsprodweu1.vssps.visualstudio.com/A1/_apis/Identities/{}", u.id),
            "imageUrl": format!("https://dev.azure.com/{ORG}/_apis/GraphProfile/MemberAvatars/{}", u.id),
        })
    }

    pub fn pr_json(&self, p: &FakePr) -> Value {
        let repo = self.repos.first().cloned().unwrap_or_else(|| FakeRepo {
            id: REPO_ID.into(),
            name: "app".into(),
            default_branch: None,
            parent_id: None,
            initialized: true,
        });
        let fork = p
            .fork_repo_id
            .as_ref()
            .and_then(|f| self.repos.iter().find(|r| &r.id == f));
        let reviewers: Vec<Value> = p
            .reviewers
            .iter()
            .map(|r| {
                let mut v = Self::user_json(&r.user);
                v["vote"] = r.vote.into();
                v["isRequired"] = false.into();
                if r.is_container {
                    v["isContainer"] = true.into();
                }
                v
            })
            .collect();
        let labels: Vec<Value> = p
            .labels
            .iter()
            .enumerate()
            .map(|(i, name)| json!({ "id": format!("l{i}"), "name": name, "active": true }))
            .collect();
        let mut out = json!({
            "repository": self.repo_json(&repo, PROJECT),
            "pullRequestId": p.id,
            "codeReviewId": p.id,
            "status": p.status,
            "createdBy": Self::user_json(&p.creator),
            "creationDate": p.created,
            "title": p.title,
            "sourceRefName": p.source,
            "targetRefName": p.target,
            "mergeStatus": p.merge_status,
            "isDraft": p.is_draft,
            "mergeId": "x",
            "lastMergeSourceCommit": { "commitId": p.source_sha },
            "lastMergeTargetCommit": { "commitId": p.target_sha },
            "reviewers": reviewers,
            "labels": labels,
            "url": format!("https://dev.azure.com/{ORG}/{PROJECT_ID}/_apis/git/repositories/{}/pullRequests/{}", repo.id, p.id),
            "supportsIterations": true,
        });
        if let Some(closed) = &p.closed {
            out["closedDate"] = closed.as_str().into();
        }
        if let Some(d) = &p.description {
            out["description"] = d.as_str().into();
        }
        if let Some(m) = &p.merge_sha {
            out["lastMergeCommit"] = json!({ "commitId": m });
        }
        if let Some(fork) = fork {
            out["forkSource"] =
                json!({ "repository": self.repo_json(fork, PROJECT), "name": p.source });
        }
        out
    }

    fn item_json(w: &FakeWorkItem) -> Value {
        json!({
            "id": w.id,
            "rev": 1,
            "fields": Value::Object(w.fields.clone()),
            "url": format!("https://dev.azure.com/{ORG}/_apis/wit/workItems/{}", w.id),
        })
    }

    fn continued(&self, all: &[Value], query: &[(String, String)]) -> FakeHttpResponse {
        let Some(size) = self.continuation_page_size else {
            return json_response(200, &json!({ "count": all.len(), "value": all }));
        };
        let start = match q(query, "continuationToken") {
            None => Some(0),
            Some(token) => token
                .strip_prefix("ct-")
                .and_then(|n| n.parse::<usize>().ok()),
        };
        let Some(start) = start else {
            return json_response(
                400,
                &json!({ "message": "Invalid continuation token.", "typeKey": "ArgumentException" }),
            );
        };
        let value: Vec<Value> = all.iter().skip(start).take(size).cloned().collect();
        let res = json_response(200, &json!({ "count": value.len(), "value": value }));
        let next = start + size;
        if next < all.len() {
            res.header("x-ms-continuationtoken", &format!("ct-{next}"))
        } else {
            res
        }
    }

    fn route(
        &mut self,
        method: &str,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        host: &str,
    ) -> FakeHttpResponse {
        if host == "vssps.dev.azure.com" && path == format!("/{ORG}/_apis/identities") {
            let f = q(query, "filterValue").unwrap_or_default().to_lowercase();
            let value: Vec<Value> = self
                .identities
                .iter()
                .filter(|u| {
                    u.unique_name.to_lowercase().contains(&f)
                        || u.display_name.to_lowercase().contains(&f)
                })
                .map(|u| {
                    json!({
                        "id": u.id,
                        "providerDisplayName": u.display_name,
                        "properties": { "Account": { "$type": "System.String", "$value": u.unique_name } },
                    })
                })
                .collect();
            return json_response(200, &json!({ "count": 0, "value": value }));
        }
        if host == "app.vssps.visualstudio.com" && path == "/_apis/accounts" {
            return json_response(
                200,
                &json!({ "count": 1, "value": [{ "accountId": COLLECTION_ID, "accountName": ORG }] }),
            );
        }
        let org_prefix = format!("/{ORG}");
        let stripped = path.strip_prefix(&org_prefix).unwrap_or(path);
        if stripped == "/_apis/connectionData" {
            let me = me();
            return json_response(
                200,
                &json!({
                    "authenticatedUser": {
                        "id": ME_ID,
                        "descriptor": "aad.xyz",
                        "providerDisplayName": me.display_name,
                        "customDisplayName": me.display_name,
                        "properties": { "Account": { "$type": "System.String", "$value": me.unique_name } },
                        "isActive": true,
                    },
                    "instanceId": COLLECTION_ID,
                }),
            );
        }
        if let Some(name) = stripped.strip_prefix("/_apis/projects/")
            && !name.is_empty()
            && !name.contains('/')
        {
            return if name.to_lowercase() == PROJECT.to_lowercase() {
                json_response(
                    200,
                    &json!({ "id": PROJECT_ID, "name": PROJECT, "state": "wellFormed" }),
                )
            } else {
                not_found(
                    &format!("TF200016: The following project does not exist: {name}."),
                    "ProjectDoesNotExistWithNameException",
                )
            };
        }
        if method == "GET" && stripped == "/_apis/projectCollections" {
            return json_response(
                200,
                &json!({ "count": 1, "value": [{ "id": COLLECTION_ID, "name": ORG }] }),
            );
        }
        if stripped == "/_apis/git/repositories"
            || stripped == format!("/{PROJECT}/_apis/git/repositories")
        {
            if method == "GET" {
                let all: Vec<Value> = self
                    .repos
                    .iter()
                    .map(|r| self.repo_json(r, PROJECT))
                    .collect();
                return self.continued(&all, query);
            }
            if method == "POST" {
                return self.create_repo(body);
            }
        }
        if stripped == "/_apis/wit/workitemsbatch" && method == "POST" {
            let ids: Vec<u64> = body
                .and_then(|b| b.get("ids"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default();
            let value: Vec<Value> = self
                .work_items
                .iter()
                .filter(|w| ids.contains(&w.id))
                .rev()
                .map(Self::item_json)
                .collect();
            return json_response(200, &json!({ "count": ids.len(), "value": value }));
        }
        if let Some(after) = stripped.strip_prefix('/')
            && let Some((proj, rest)) = after.split_once("/_apis/")
            && !proj.is_empty()
            && !proj.contains('/')
        {
            if proj.to_lowercase() != PROJECT.to_lowercase() && !rest.starts_with("wit/") {
                return not_found(
                    &format!("TF200016: The following project does not exist: {proj}."),
                    "ProjectDoesNotExistWithNameException",
                );
            }
            let (proj, rest) = (proj.to_owned(), rest.to_owned());
            return self.project_route(method, &proj, &rest, query, body);
        }
        no_route(method, path)
    }

    fn create_repo(&mut self, body: Option<&Value>) -> FakeHttpResponse {
        let name = body
            .and_then(|b| b.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if self
            .repos
            .iter()
            .any(|r| r.name.to_lowercase() == name.to_lowercase())
        {
            return json_response(
                409,
                &json!({
                    "message": format!("TF401025: A Git repository with the name {name} already exists."),
                    "typeKey": "GitRepositoryNameAlreadyExistsException",
                }),
            );
        }
        let parent_id = body
            .and_then(|b| b.get("parentRepository"))
            .and_then(|p| p.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let r = FakeRepo {
            id: format!("77777777-7777-4777-8777-{:012}", self.repos.len()),
            name,
            default_branch: None,
            parent_id,
            initialized: false,
        };
        self.repos.push(r.clone());
        json_response(201, &self.repo_json(&r, PROJECT))
    }

    fn project_route(
        &mut self,
        method: &str,
        proj: &str,
        rest: &str,
        query: &[(String, String)],
        body: Option<&Value>,
    ) -> FakeHttpResponse {
        if let Some(tail) = rest.strip_prefix("git/repositories/") {
            let (name, sub) = tail.split_once('/').unwrap_or((tail, ""));
            if !name.is_empty() {
                let Some(index) = self.repo_index(name) else {
                    return not_found(
                        &format!(
                            "TF401019: The Git repository with name or identifier {name} does not exist or you do not have permissions for the operation you are attempting."
                        ),
                        "GitRepositoryNotFoundException",
                    );
                };
                return self.git_route(method, index, sub, query, body, proj);
            }
        }
        if rest == "build/builds" {
            let value: Vec<Value> = self
                .builds
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let mut v = json!({
                        "id": i + 1,
                        "buildNumber": b.number,
                        "status": b.status,
                        "sourceVersion": b.source_version,
                        "definition": { "name": b.definition },
                        "_links": { "web": { "href": format!("https://dev.azure.com/{ORG}/{PROJECT}/_build/results?buildId={}", i + 1) } },
                    });
                    if let Some(result) = &b.result {
                        v["result"] = result.as_str().into();
                    }
                    v
                })
                .collect();
            return json_response(200, &json!({ "count": value.len(), "value": value }));
        }
        if rest == "wit/workitemtypes" {
            return json_response(
                200,
                &json!({ "count": 2, "value": [{ "name": "Epic" }, { "name": "Issue" }, { "name": "Task" }] }),
            );
        }
        if let Some(t) = rest.strip_prefix("wit/workitemtypes/")
            && let Some(name) = t.strip_suffix("/states")
            && !name.is_empty()
            && !name.contains('/')
        {
            return json_response(
                200,
                &json!({ "count": 3, "value": [
                    { "name": "To Do", "category": "Proposed" },
                    { "name": "Doing", "category": "InProgress" },
                    { "name": "Done", "category": "Completed" },
                ] }),
            );
        }
        if rest == "wit/wiql" && method == "POST" {
            let text = body
                .and_then(|b| b.get("query"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let top = q(query, "$top")
                .and_then(|t| t.parse::<usize>().ok())
                .unwrap_or(20_000);
            return self.wiql(&text, proj, top);
        }
        if let Some(id) = rest.strip_prefix("wit/workitems/")
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
        {
            let id: u64 = id.parse().unwrap_or(0);
            let Some(index) = self.work_items.iter().position(|w| w.id == id) else {
                return not_found(
                    &format!(
                        "TF401232: Work item {id} does not exist, or you do not have permissions to read it."
                    ),
                    "WorkItemDoesNotExistException",
                );
            };
            if method == "GET" {
                return json_response(200, &Self::item_json(&self.work_items[index]));
            }
            if method == "PATCH" {
                let item = &mut self.work_items[index];
                apply_patch(item, body);
                return json_response(200, &Self::item_json(item));
            }
        }
        if let Some(work_item_type) = rest.strip_prefix("wit/workitems/$")
            && !work_item_type.is_empty()
            && method == "POST"
        {
            let id = self.next_item;
            self.next_item += 1;
            let mut item = self.make_item(
                id,
                work_item_type,
                json!({ "System.State": "To Do", "System.StateCategory": "Proposed" }),
                proj,
            );
            let blank_title = body.and_then(Value::as_array).is_some_and(|ops| {
                ops.iter().any(|o| {
                    o.get("path").and_then(Value::as_str) == Some("/fields/System.Title")
                        && o.get("value").and_then(Value::as_str) == Some("")
                })
            });
            if blank_title {
                return json_response(
                    400,
                    &json!({
                        "message": "TF401320: Rule Error for field Title. Error code: Required, InvalidEmpty.",
                        "typeKey": "RuleValidationException",
                    }),
                );
            }
            apply_patch(&mut item, body);
            let out = Self::item_json(&item);
            self.work_items.push(item);
            return json_response(200, &out);
        }
        no_route(method, rest)
    }

    fn wiql(&self, query: &str, proj: &str, top: usize) -> FakeHttpResponse {
        let mut items: Vec<&FakeWorkItem> = self
            .work_items
            .iter()
            .filter(|w| w.project.to_lowercase() == proj.to_lowercase())
            .collect();
        let field = |w: &FakeWorkItem, name: &str| -> String {
            w.fields
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let category_prefix = "[System.StateCategory] IN (";
        if let Some(at) = query.find(category_prefix) {
            let rest = query.get(at + category_prefix.len()..).unwrap_or_default();
            let list = rest.split(')').next().unwrap_or_default();
            let set: Vec<String> = list
                .split(',')
                .map(|s| s.trim().replace('\'', ""))
                .collect();
            items.retain(|w| set.contains(&field(w, "System.StateCategory")));
        }
        for title in literals_after(query, "[System.Title] CONTAINS ") {
            items.retain(|w| {
                field(w, "System.Title")
                    .to_lowercase()
                    .contains(&title.to_lowercase())
            });
        }
        for tag in literals_after(query, "[System.Tags] CONTAINS ") {
            items.retain(|w| {
                field(w, "System.Tags")
                    .split(';')
                    .map(str::trim)
                    .any(|x| x == tag)
            });
        }
        for assignee in literals_after(query, "[System.AssignedTo] = ") {
            items.retain(|w| {
                w.fields
                    .get("System.AssignedTo")
                    .and_then(|a| a.get("uniqueName"))
                    .and_then(Value::as_str)
                    == Some(assignee.as_str())
            });
        }
        items.sort_by_key(|w| std::cmp::Reverse(field(w, "System.ChangedDate")));
        let work_items: Vec<Value> = items
            .iter()
            .take(top)
            .map(|w| json!({ "id": w.id, "url": format!("https://dev.azure.com/{ORG}/_apis/wit/workItems/{}", w.id) }))
            .collect();
        json_response(
            200,
            &json!({ "queryType": "flat", "workItems": work_items }),
        )
    }

    fn git_route(
        &mut self,
        method: &str,
        index: usize,
        rest: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        proj: &str,
    ) -> FakeHttpResponse {
        let repo = self.repos[index].clone();
        if rest.is_empty() {
            if method == "GET" {
                return json_response(200, &self.repo_json(&repo, proj));
            }
            if method == "DELETE" {
                self.repos.remove(index);
                return FakeHttpResponse::status(204);
            }
        }
        if rest == "pushes" && method == "POST" {
            if self.fail_push {
                return json_response(500, &json!({ "message": "Push failed." }));
            }
            let r = &mut self.repos[index];
            r.initialized = true;
            r.default_branch = Some("refs/heads/main".into());
            return json_response(201, &json!({ "pushId": 1 }));
        }
        if let Some(id) = rest.strip_prefix("forks/")
            && !id.is_empty()
            && !id.contains('/')
        {
            let all: Vec<Value> = self
                .repos
                .iter()
                .filter(|r| r.parent_id.as_deref() == Some(repo.id.as_str()))
                .map(|r| self.repo_json(r, proj))
                .collect();
            return self.continued(&all, query);
        }
        if rest == "refs" {
            let f = q(query, "filter").unwrap_or_default();
            let all: Vec<Value> = self
                .refs
                .0
                .iter()
                .filter(|(n, _)| n.get(5..).unwrap_or_default().starts_with(f))
                .map(|(name, object_id)| json!({ "name": name, "objectId": object_id }))
                .collect();
            return self.continued(&all, query);
        }
        if let Some(commit) = rest
            .strip_prefix("commits/")
            .and_then(|r| r.strip_suffix("/statuses"))
            && commit.len() == 40
            && commit
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            let known = commit == sha(2) || commit == sha(1);
            let value: Vec<Value> = if known {
                self.statuses
                    .iter()
                    .map(|s| {
                        json!({
                            "state": s.state,
                            "description": s.description,
                            "targetUrl": s.target_url,
                            "context": { "genre": s.genre, "name": s.name },
                        })
                    })
                    .map(strip_nulls)
                    .collect()
            } else {
                Vec::new()
            };
            return json_response(200, &json!({ "count": value.len(), "value": value }));
        }
        if rest == "items" && method == "GET" {
            return self.items(query);
        }
        if rest == "pullrequests" && method == "GET" {
            return self.list_prs(query);
        }
        if rest == "pullrequests" && method == "POST" {
            return self.create_pr(body);
        }
        if let Some(tail) = rest.strip_prefix("pullrequests/") {
            let (id, sub) = tail.split_once('/').unwrap_or((tail, ""));
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                let id: u64 = id.parse().unwrap_or(0);
                let Some(pr) = self.prs.iter().position(|p| p.id == id) else {
                    return not_found(
                        "TF401180: The requested pull request was not found.",
                        "GitPullRequestNotFoundException",
                    );
                };
                return self.pr_route(method, pr, sub, body);
            }
        }
        no_route(method, rest)
    }

    fn items(&self, query: &[(String, String)]) -> FakeHttpResponse {
        if let Some(scope) = q(query, "scopePath") {
            let prefix = format!("{}/", scope.to_lowercase());
            let files: Vec<&String> = self
                .templates
                .0
                .iter()
                .map(|(k, _)| k)
                .filter(|p| p.to_lowercase().starts_with(&prefix))
                .collect();
            if files.is_empty() {
                return not_found(
                    "TF401174: The item could not be found.",
                    "GitItemNotFoundException",
                );
            }
            let mut value = vec![json!({ "path": scope, "isFolder": true })];
            value.extend(
                files
                    .iter()
                    .map(|p| json!({ "path": p, "gitObjectType": "blob" })),
            );
            return json_response(200, &json!({ "count": files.len(), "value": value }));
        }
        let path = q(query, "path").unwrap_or_default();
        let content: Option<Vec<u8>> = match q(query, "versionDescriptor.version") {
            None => self
                .templates
                .get(path)
                .or_else(|| {
                    self.templates
                        .0
                        .iter()
                        .find(|(k, _)| k.to_lowercase() == path.to_lowercase())
                        .map(|(_, v)| v.as_str())
                })
                .map(|s| s.as_bytes().to_vec()),
            Some(version) => self.files.get(&format!("{version}:{path}")).cloned(),
        };
        match content {
            Some(bytes) => FakeHttpResponse::status(200)
                .header("content-type", "application/octet-stream")
                .body(bytes),
            None => not_found(
                &format!("TF401174: The item '{path}' could not be found."),
                "GitItemNotFoundException",
            ),
        }
    }

    fn list_prs(&self, query: &[(String, String)]) -> FakeHttpResponse {
        let status = q(query, "searchCriteria.status").unwrap_or("active");
        let mut list: Vec<&FakePr> = self
            .prs
            .iter()
            .filter(|p| status == "all" || p.status == status)
            .collect();
        if let Some(src) = q(query, "searchCriteria.sourceRefName") {
            list.retain(|p| p.source == src);
        }
        if let Some(tgt) = q(query, "searchCriteria.targetRefName") {
            list.retain(|p| p.target == tgt);
        }
        if let Some(creator) = q(query, "searchCriteria.creatorId") {
            list.retain(|p| p.creator.id == creator);
        }
        if let Some(reviewer) = q(query, "searchCriteria.reviewerId") {
            list.retain(|p| p.reviewers.iter().any(|r| r.user.id == reviewer));
        }
        list.sort_by_key(|p| std::cmp::Reverse(p.id));
        let skip: usize = q(query, "$skip").and_then(|s| s.parse().ok()).unwrap_or(0);
        let top: usize = q(query, "$top")
            .and_then(|s| s.parse().ok())
            .unwrap_or(100)
            .min(self.page_size_cap);
        let value: Vec<Value> = list
            .iter()
            .skip(skip)
            .take(top)
            .map(|p| self.pr_json(p))
            .collect();
        json_response(200, &json!({ "count": value.len(), "value": value }))
    }

    fn create_pr(&mut self, body: Option<&Value>) -> FakeHttpResponse {
        let b = body.cloned().unwrap_or(Value::Null);
        let s = |k: &str| {
            b.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let (source, target) = (s("sourceRefName"), s("targetRefName"));
        if self
            .prs
            .iter()
            .any(|p| p.status == "active" && p.source == source && p.target == target)
        {
            return json_response(
                409,
                &json!({
                    "message": "TF401179: An active pull request for the source and target branch already exists.",
                    "typeKey": "GitPullRequestExistsException",
                }),
            );
        }
        let source_sha = self.refs.get(&source).map_or_else(|| sha(9), str::to_owned);
        let id = self.next_pr;
        self.next_pr += 1;
        let mut pr = FakePr::new(id, &s("title"), &source, &target, source_sha);
        pr.description = Some(s("description"));
        pr.is_draft = b.get("isDraft").and_then(Value::as_bool).unwrap_or(false);
        pr.reviewers = b
            .get("reviewers")
            .and_then(Value::as_array)
            .map(|rs| {
                rs.iter()
                    .map(|r| {
                        let rid = r.get("id").and_then(Value::as_str).unwrap_or_default();
                        let user = self
                            .identities
                            .iter()
                            .find(|u| u.id == rid)
                            .cloned()
                            .unwrap_or_else(other);
                        FakeReviewer {
                            user,
                            vote: 0,
                            is_container: false,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        pr.labels = b
            .get("labels")
            .and_then(Value::as_array)
            .map(|ls| {
                ls.iter()
                    .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        pr.fork_repo_id = b
            .get("forkSource")
            .and_then(|f| f.get("repository"))
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let out = self.pr_json(&pr);
        self.prs.push(pr);
        json_response(201, &out)
    }

    fn complete(pr: &mut FakePr) {
        pr.status = "completed".into();
        pr.merge_sha = Some(sha(0xabc));
        pr.closed = Some("2024-04-01T10:00:00Z".into());
    }

    fn pr_route(
        &mut self,
        method: &str,
        index: usize,
        rest: &str,
        body: Option<&Value>,
    ) -> FakeHttpResponse {
        if rest.is_empty() {
            if method == "GET" {
                let pr = &mut self.prs[index];
                if pr.pending_polls > 0 {
                    pr.pending_polls -= 1;
                    if pr.pending_polls == 0 {
                        Self::complete(pr);
                    }
                }
                let pr = self.prs[index].clone();
                return json_response(200, &self.pr_json(&pr));
            }
            if method == "PATCH" {
                let status = body.and_then(|b| b.get("status")).and_then(Value::as_str);
                if status == Some("completed") {
                    let commit = body
                        .and_then(|b| b.get("lastMergeSourceCommit"))
                        .and_then(|c| c.get("commitId"))
                        .and_then(Value::as_str);
                    let pr = self.prs[index].clone();
                    if commit != Some(pr.source_sha.as_str()) {
                        return json_response(
                            400,
                            &json!({
                                "message": "TF401181: The pull request source branch has changed (lastMergeSourceCommit).",
                                "typeKey": "GitPullRequestUpdateException",
                            }),
                        );
                    }
                    if pr.merge_status == "conflicts" {
                        let mut v = self.pr_json(&pr);
                        v["mergeStatus"] = "conflicts".into();
                        v["mergeFailureMessage"] = "Merge conflicts".into();
                        return json_response(200, &v);
                    }
                    if pr.completion_polls > 0 {
                        self.prs[index].pending_polls = pr.completion_polls;
                        let mut v = self.pr_json(&self.prs[index].clone());
                        v["mergeStatus"] = "queued".into();
                        return json_response(200, &v);
                    }
                    Self::complete(&mut self.prs[index]);
                } else if status == Some("abandoned") {
                    self.prs[index].status = "abandoned".into();
                }
                let pr = self.prs[index].clone();
                return json_response(200, &self.pr_json(&pr));
            }
        }
        let pr = self.prs[index].clone();
        if rest == "iterations" {
            return json_response(
                200,
                &json!({ "count": 1, "value": [
                    { "id": 1, "commonRefCommit": { "commitId": pr.target_sha }, "sourceRefCommit": { "commitId": pr.source_sha } },
                    { "id": 2, "commonRefCommit": { "commitId": sha(1) }, "sourceRefCommit": { "commitId": pr.source_sha } },
                ] }),
            );
        }
        if let Some(tail) = rest.strip_prefix("iterations/")
            && let Some(n) = tail.strip_suffix("/changes")
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
        {
            let all: Vec<Value> = self
                .changes
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let mut item = json!({ "path": c.path });
                    if c.folder {
                        item["isFolder"] = true.into();
                    }
                    let mut v = json!({
                        "changeTrackingId": i,
                        "changeId": i,
                        "item": item,
                        "changeType": c.change_type,
                    });
                    if let Some(o) = &c.original_path {
                        v["originalPath"] = o.as_str().into();
                    }
                    v
                })
                .collect();
            return json_response(200, &json!({ "changeEntries": all }));
        }
        if rest == "threads" && method == "POST" {
            self.threads_created += 1;
            if self
                .fail_thread_at
                .is_some_and(|at| self.threads_created >= at)
            {
                return json_response(500, &json!({ "message": "thread failed" }));
            }
            let content = body
                .and_then(|b| b.get("comments"))
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("content"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let thread = FakeThread {
                id: self.next_thread,
                pr_id: pr.id,
                content: content.clone(),
                comments: vec![self.next_comment],
                deleted: false,
                context: body.and_then(|b| b.get("threadContext")).cloned(),
            };
            self.next_thread += 1;
            self.next_comment += 1;
            let out = json!({ "id": thread.id, "comments": [{ "id": thread.comments[0], "content": content }] });
            self.threads.push(thread);
            return json_response(201, &out);
        }
        if let Some(tail) = rest.strip_prefix("threads/")
            && method == "DELETE"
            && let Some((thread, comment)) = tail.split_once("/comments/")
            && comment.bytes().all(|b| b.is_ascii_digit())
        {
            let id: u64 = thread.parse().unwrap_or(0);
            if let Some(t) = self.threads.iter_mut().find(|t| t.id == id) {
                t.deleted = true;
            }
            return FakeHttpResponse::status(204);
        }
        if let Some(user_id) = rest.strip_prefix("reviewers/")
            && !user_id.is_empty()
            && !user_id.contains('/')
            && method == "PUT"
        {
            let user = self
                .identities
                .iter()
                .find(|u| u.id == user_id)
                .cloned()
                .unwrap_or_else(me);
            let vote = body
                .and_then(|b| b.get("vote"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let pr = &mut self.prs[index];
            match pr.reviewers.iter_mut().find(|r| r.user.id == user.id) {
                Some(existing) => existing.vote = vote,
                None => pr.reviewers.push(FakeReviewer {
                    user: user.clone(),
                    vote,
                    is_container: false,
                }),
            }
            let mut out = Self::user_json(&user);
            out["vote"] = vote.into();
            return json_response(200, &out);
        }
        no_route(method, rest)
    }
}

/// Drops `null` members (TS `JSON.stringify` omits `undefined` ones).
fn strip_nulls(mut v: Value) -> Value {
    if let Value::Object(map) = &mut v {
        map.retain(|_, x| !x.is_null());
        for x in map.values_mut() {
            *x = strip_nulls(x.take());
        }
    }
    v
}

fn apply_patch(w: &mut FakeWorkItem, body: Option<&Value>) {
    let ops = body.and_then(Value::as_array).cloned().unwrap_or_default();
    for op in ops {
        let path = op.get("path").and_then(Value::as_str).unwrap_or_default();
        let field = path.replacen("/fields/", "", 1);
        let value = op.get("value").cloned().unwrap_or(Value::Null);
        if field == "System.AssignedTo" {
            if value.as_str() == Some("") {
                w.fields.remove(&field);
            } else {
                let s = value.as_str().unwrap_or_default();
                w.fields
                    .insert(field.clone(), json!({ "displayName": s, "uniqueName": s }));
            }
        } else {
            w.fields.insert(field.clone(), value.clone());
        }
        if field == "System.State" {
            let category = match value.as_str() {
                Some("Done") => "Completed",
                Some("To Do") => "Proposed",
                _ => "InProgress",
            };
            w.fields
                .insert("System.StateCategory".into(), category.into());
        }
    }
}
