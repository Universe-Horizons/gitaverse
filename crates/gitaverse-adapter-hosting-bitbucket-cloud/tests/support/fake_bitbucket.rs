//! A stateful in-memory imitation of the Bitbucket Cloud 2.0 REST API (the subset the adapter
//! uses), speaking real response shapes: `values`/`next` pagination, `error.message` bodies,
//! 12-character commit hashes in pull requests, 202 merge tasks. Port of
//! `__fixtures__/fake-bitbucket.ts`. Serves `FakeHttpClient` routes and the loopback server of
//! the integration tests. Never touches the network.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_hosting_common::web::base64;
use gitaverse_kernel::Secret;
use gitaverse_ports::{HeaderValue, HttpRequest};
use gitaverse_testing::FakeHttpResponse;
use serde_json::{Map, Value, json};
use url::Url;

/// The API root of the imitation.
pub const API: &str = "https://api.bitbucket.org/2.0";

/// A user of the imitation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeUser {
    pub nickname: String,
    pub account_id: String,
    pub uuid: String,
    pub display: String,
    pub app_password: String,
    pub oauth_token: String,
}

pub fn ann() -> FakeUser {
    FakeUser {
        nickname: "ann".into(),
        account_id: "557058:aaaaaaaa-1111-2222-3333-444444444444".into(),
        uuid: "{11111111-2222-3333-4444-555555555555}".into(),
        display: "Ann Example".into(),
        app_password: "fake-app-password".into(),
        oauth_token: "fake-oauth-access-token".into(),
    }
}

pub fn bob() -> FakeUser {
    FakeUser {
        nickname: "bob".into(),
        account_id: "557058:bbbbbbbb-1111-2222-3333-444444444444".into(),
        uuid: "{22222222-2222-3333-4444-555555555555}".into(),
        display: "Bob Builder".into(),
        app_password: "fake-bob-password".into(),
        oauth_token: "fake-bob-oauth".into(),
    }
}

/// How a token authenticates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// `nickname:app_password` (HTTP Basic).
    App,
    /// An OAuth access token (Bearer).
    Oauth,
}

/// The stored token of `u` (TS `token`).
pub fn token(u: &FakeUser, kind: TokenKind) -> Secret {
    match kind {
        TokenKind::App => Secret::new(format!("{}:{}", u.nickname, u.app_password)),
        TokenKind::Oauth => Secret::new(u.oauth_token.clone()),
    }
}

pub fn user_json(u: &FakeUser) -> Value {
    json!({
        "type": "user",
        "nickname": u.nickname,
        "display_name": u.display,
        "account_id": u.account_id,
        "uuid": u.uuid,
        "links": { "avatar": { "href": format!("https://secure.gravatar.com/avatar/{}", u.nickname) } },
    })
}

/// A deterministic hex string from `seed` (TS `hex`).
fn hex(seed: &str, len: usize) -> String {
    let units: Vec<u16> = seed.encode_utf16().collect();
    let mut out = String::new();
    let mut h: u64 = 0;
    let mut i: u64 = 0;
    while out.len() < len {
        let unit = units[usize::try_from(i).unwrap() % units.len()];
        h = (h * 31 + u64::from(unit) + i) % (1 << 32);
        write!(out, "{h:08x}").unwrap();
        i += 1;
    }
    out.truncate(len);
    out
}

/// A full 40-character commit id derived from `seed` (TS `fullSha`).
pub fn full_sha(seed: &str) -> String {
    hex(seed, 40)
}

/// A request as the imitation saw it.
#[derive(Debug, Clone)]
pub struct FakeRequest {
    pub method: String,
    /// The raw (still percent-encoded) path.
    pub path: String,
    pub query: Vec<(String, String)>,
    /// The JSON body, or the raw text for other content types.
    pub body: Option<Value>,
    pub auth: Option<String>,
}

impl FakeRequest {
    /// The first value of query parameter `key`.
    pub fn query_get(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Every value of query parameter `key`.
    pub fn query_all(&self, key: &str) -> Vec<&str> {
        self.query
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    /// The last path segment.
    pub fn last_segment(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }
}

/// A test hook that may answer a request instead of the imitation (TS `onRequest`).
pub type Hook = Arc<dyn Fn(&FakeRequest, &World) -> Option<FakeHttpResponse> + Send + Sync>;

/// The state of the imitation.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the switches of the TS fixture, set by individual tests"
)]
pub struct World {
    pub users: Vec<FakeUser>,
    /// Repositories by full name, in insertion order (a JavaScript `Map`).
    pub repos: Vec<(String, Value)>,
    pub prs: BTreeMap<String, Vec<Value>>,
    pub issues: BTreeMap<String, Vec<Value>>,
    pub comments: BTreeMap<String, Vec<Value>>,
    pub statuses: BTreeMap<String, Vec<Value>>,
    pub branches: BTreeMap<String, String>,
    pub ssh_keys: Vec<Value>,
    pub log: Vec<FakeRequest>,
    /// Answer 429 with `retry_after` (seconds) while `rate_limit > 0`; decremented per call.
    pub rate_limit: u32,
    pub retry_after: Option<String>,
    /// Responses to answer instead of serving the next requests (consumed in order).
    pub failures: VecDeque<FakeHttpResponse>,
    /// Merge answers 202 and completes after this many task polls.
    pub async_merge_polls: Option<u32>,
    pub tracker_enabled: bool,
    /// API root used in absolute links the server hands out (redirects, task links).
    pub api_base: String,
    pub on_request: Option<Hook>,
    pub diff_text: String,
    pub comment_failures: u32,
    pub fail_inline: bool,
    pub merge_conflict: bool,
    pub async_merge_fails: bool,
    next_pr: u64,
    next_issue: u64,
    next_comment: u64,
    merge_polls: BTreeMap<String, u32>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            users: vec![ann(), bob()],
            repos: Vec::new(),
            prs: BTreeMap::new(),
            issues: BTreeMap::new(),
            comments: BTreeMap::new(),
            statuses: BTreeMap::new(),
            branches: BTreeMap::new(),
            ssh_keys: Vec::new(),
            log: Vec::new(),
            rate_limit: 0,
            retry_after: Some("30".into()),
            failures: VecDeque::new(),
            async_merge_polls: None,
            tracker_enabled: true,
            api_base: API.into(),
            on_request: None,
            diff_text:
                "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-a\n+b\n".into(),
            comment_failures: 0,
            fail_inline: false,
            merge_conflict: false,
            async_merge_fails: false,
            next_pr: 1,
            next_issue: 1,
            next_comment: 100,
            merge_polls: BTreeMap::new(),
        }
    }
}

fn merge_into(target: &mut Value, extra: Value) {
    if let (Some(t), Value::Object(e)) = (target.as_object_mut(), extra) {
        for (k, v) in e {
            t.insert(k, v);
        }
    }
}

impl World {
    /// The repository `full`, if any.
    pub fn repo(&self, full: &str) -> Option<&Value> {
        self.repos.iter().find(|(k, _)| k == full).map(|(_, v)| v)
    }

    /// The repository `full`, mutable.
    pub fn repo_mut(&mut self, full: &str) -> Option<&mut Value> {
        self.repos
            .iter_mut()
            .find(|(k, _)| k == full)
            .map(|(_, v)| v)
    }

    pub fn add_repo(&mut self, owner: &str, name: &str, extra: Value) -> Value {
        let full = format!("{owner}/{name}");
        let mut repo = json!({
            "type": "repository",
            "full_name": full,
            "name": name,
            "slug": name,
            "description": "A repository",
            "is_private": true,
            "updated_on": "2024-05-01T10:00:00.000000+00:00",
            "mainbranch": { "type": "branch", "name": "main" },
            "links": {
                "html": { "href": format!("https://bitbucket.org/{full}") },
                "clone": [
                    { "name": "https", "href": format!("https://{owner}@bitbucket.org/{full}.git") },
                    { "name": "ssh", "href": format!("git@bitbucket.org:{full}.git") },
                ],
            },
        });
        merge_into(&mut repo, extra);
        match self.repo_mut(&full) {
            Some(slot) => *slot = repo.clone(),
            None => self.repos.push((full.clone(), repo.clone())),
        }
        self.prs.insert(full.clone(), Vec::new());
        self.issues.insert(full.clone(), Vec::new());
        self.branches
            .insert(format!("{full}#main"), full_sha(&format!("{full}#main")));
        repo
    }

    pub fn add_pull(&mut self, full: &str, over: Value) -> Value {
        let id = self.next_pr;
        self.next_pr += 1;
        let mut pr = json!({
            "type": "pullrequest",
            "id": id,
            "title": format!("PR {id}"),
            "description": "PR body",
            "state": "OPEN",
            "draft": false,
            "author": user_json(&ann()),
            "source": {
                "branch": { "name": format!("feature-{id}") },
                "commit": { "hash": &full_sha(&format!("pr{id}"))[..12] },
                "repository": { "full_name": full },
            },
            "destination": {
                "branch": { "name": "main" },
                "commit": { "hash": &full_sha(&format!("{full}#main"))[..12] },
                "repository": { "full_name": full },
            },
            "reviewers": [],
            "participants": [],
            "created_on": "2024-05-01T10:00:00.000000+00:00",
            "updated_on": "2024-05-02T10:00:00.000000+00:00",
            "links": { "html": { "href": format!("https://bitbucket.org/{full}/pull-requests/{id}") } },
        });
        merge_into(&mut pr, over);
        if let Some(list) = self.prs.get_mut(full) {
            list.push(pr.clone());
        }
        pr
    }

    pub fn add_issue(&mut self, full: &str, over: Value) -> Value {
        let id = self.next_issue;
        self.next_issue += 1;
        let mut issue = json!({
            "type": "issue",
            "id": id,
            "title": format!("Issue {id}"),
            "content": { "raw": "issue body" },
            "state": "new",
            "reporter": user_json(&ann()),
            "created_on": "2024-05-01T10:00:00.000000+00:00",
            "updated_on": "2024-05-02T10:00:00.000000+00:00",
            "links": { "html": { "href": format!("https://bitbucket.org/{full}/issues/{id}") } },
        });
        merge_into(&mut issue, over);
        if let Some(list) = self.issues.get_mut(full) {
            list.push(issue.clone());
        }
        issue
    }

    fn find_user(&self, reference: &Value) -> Option<FakeUser> {
        self.users
            .iter()
            .find(|u| {
                reference.get("account_id").and_then(Value::as_str) == Some(u.account_id.as_str())
                    || reference.get("uuid").and_then(Value::as_str) == Some(u.uuid.as_str())
            })
            .cloned()
    }

    /// The user a credential belongs to; `Err` when presented but unknown.
    fn authenticate(&self, auth: Option<&str>) -> Result<Option<FakeUser>, ()> {
        let Some(auth) = auth else {
            return Ok(None);
        };
        if let Some(encoded) = auth.strip_prefix("Basic ") {
            let text = decode_base64(encoded).ok_or(())?;
            let (nick, password) = text.split_once(':').ok_or(())?;
            return self
                .users
                .iter()
                .find(|u| u.nickname == nick && u.app_password == password)
                .cloned()
                .map(Some)
                .ok_or(());
        }
        if let Some(bearer) = auth.strip_prefix("Bearer ") {
            return self
                .users
                .iter()
                .find(|u| u.oauth_token == bearer)
                .cloned()
                .map(Some)
                .ok_or(());
        }
        Err(())
    }

    /// Answers one request (TS `respond`).
    pub fn respond(&mut self, req: &HttpRequest) -> FakeHttpResponse {
        let url = Url::parse(&req.url).expect("absolute request URL");
        let auth = req.headers.get("authorization").map(|v| match v {
            HeaderValue::Plain(s) => s.clone(),
            HeaderValue::Secret(s) => s.expose().to_owned(),
        });
        let body = req.body.as_ref().and_then(|b| {
            let text = String::from_utf8_lossy(b.as_bytes()).into_owned();
            if text.is_empty() {
                return None;
            }
            let json_type = matches!(
                req.headers.get("content-type"),
                Some(HeaderValue::Plain(t)) if t == "application/json"
            );
            Some(if json_type {
                serde_json::from_str(&text).expect("JSON body")
            } else {
                Value::String(text)
            })
        });
        let rec = FakeRequest {
            method: req.method.as_str().to_owned(),
            path: url.path().to_owned(),
            query: url.query_pairs().into_owned().collect(),
            body,
            auth,
        };
        self.log.push(rec.clone());
        if let Some(injected) = self.failures.pop_front() {
            return injected;
        }
        if self.rate_limit > 0 {
            self.rate_limit -= 1;
            let mut res = json_response(
                429,
                &json!({
                    "type": "error",
                    "error": { "message": "Rate limit for this resource has been exceeded" },
                }),
            );
            if let Some(after) = &self.retry_after {
                res = res.header("Retry-After", after);
            }
            return res;
        }
        if let Some(hook) = self.on_request.clone()
            && let Some(answer) = hook(&rec, self)
        {
            return answer;
        }
        if !rec.path.starts_with("/2.0/") {
            return error(404, "Not found");
        }
        let Ok(me) = self.authenticate(rec.auth.as_deref()) else {
            return error(401, "Invalid credentials");
        };
        self.route(&rec, &url, me.as_ref())
    }

    fn page(values: &[Value], url: &Url) -> FakeHttpResponse {
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let pagelen: usize = get("pagelen").map_or(10, |v| v.parse().unwrap());
        let page: usize = get("page").map_or(1, |v| v.parse().unwrap());
        let slice: Vec<Value> = values
            .iter()
            .skip((page - 1) * pagelen)
            .take(pagelen)
            .cloned()
            .collect();
        let mut out =
            json!({ "pagelen": pagelen, "page": page, "size": values.len(), "values": slice });
        if page * pagelen < values.len() {
            // URLSearchParams.set: replace the first `page`, drop the others, or append.
            let mut next_pairs: Vec<(String, String)> = Vec::new();
            let mut replaced = false;
            for (k, v) in pairs {
                if k == "page" {
                    if !replaced {
                        next_pairs.push((k, (page + 1).to_string()));
                        replaced = true;
                    }
                } else {
                    next_pairs.push((k, v));
                }
            }
            if !replaced {
                next_pairs.push(("page".into(), (page + 1).to_string()));
            }
            let mut next = url.clone();
            next.query_pairs_mut().clear().extend_pairs(next_pairs);
            out["next"] = json!(next.as_str());
        }
        json_response(200, &out)
    }

    fn route(&mut self, rec: &FakeRequest, url: &Url, me: Option<&FakeUser>) -> FakeHttpResponse {
        let p = &rec.path["/2.0".len()..];
        let m = rec.method.as_str();
        let q = |k: &str| rec.query_get(k);
        if p == "/user" {
            return me.map_or_else(
                || error(401, "Authentication required"),
                |me| json_response(200, &user_json(me)),
            );
        }
        if let Some(rest) = p.strip_prefix("/users/")
            && let Some((_, "ssh-keys")) = rest.split_once('/')
            && m == "POST"
        {
            if me.is_none() {
                return error(401, "Authentication required");
            }
            let b = rec.body.clone().unwrap_or_default();
            let key = b["key"].as_str().unwrap_or_default().to_owned();
            if !key.starts_with("ssh-") {
                return error(400, "Key is invalid");
            }
            if self.ssh_keys.iter().any(|k| k["key"] == json!(key)) {
                return error(400, "This key is already in use");
            }
            let created = json!({
                "uuid": format!("{{key-{}}}", self.ssh_keys.len() + 1),
                "label": b["label"],
                "key": key,
            });
            self.ssh_keys.push(created.clone());
            return json_response(201, &created);
        }
        if let Some(rest) = p.strip_prefix("/workspaces/")
            && rest.ends_with("/members")
            && rest.matches('/').count() == 1
        {
            let members: Vec<Value> = self
                .users
                .iter()
                .map(|u| json!({ "user": user_json(u) }))
                .collect();
            return Self::page(&members, url);
        }
        let parts: Vec<&str> = p.split('/').collect();
        // ["", "repositories", owner?, slug?, rest...]
        if parts.get(1) == Some(&"repositories") && parts.len() <= 3 {
            if me.is_none() && q("role").is_some() {
                return error(401, "Authentication required");
            }
            let owner = parts.get(2).map(|o| percent_decode(o));
            let mut list: Vec<Value> = self
                .repos
                .iter()
                .filter(|(full, _)| {
                    owner
                        .as_ref()
                        .is_none_or(|o| full.starts_with(&format!("{o}/")))
                })
                .map(|(_, r)| r.clone())
                .collect();
            if q("role") == Some("owner")
                && let Some(me) = me
            {
                list.retain(|x| {
                    x["full_name"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with(&format!("{}/", me.nickname))
                });
            }
            if let Some(name) = q("q").and_then(|qq| between(qq, "name ~ \"", "\"")) {
                list.retain(|x| x["name"].as_str().unwrap_or_default().contains(&name));
            }
            return Self::page(&list, url);
        }
        if parts.get(1) != Some(&"repositories") || parts.len() < 4 || parts[3].is_empty() {
            return error(404, "Not found");
        }
        let full = format!("{}/{}", percent_decode(parts[2]), percent_decode(parts[3]));
        let rest = if parts.len() > 4 {
            format!("/{}", parts[4..].join("/"))
        } else {
            String::new()
        };
        if rest.is_empty() && m == "POST" {
            if me.is_none() {
                return error(401, "Authentication required");
            }
            if self.repo(&full).is_some() {
                return error(400, "Repository with this Slug and Owner already exists");
            }
            let b = rec.body.clone().unwrap_or_default();
            let (owner, name) = full.split_once('/').unwrap();
            let repo = self.add_repo(
                owner,
                name,
                json!({ "is_private": b["is_private"], "description": b["description"] }),
            );
            return json_response(200, &repo);
        }
        let Some(repo) = self.repo(&full).cloned() else {
            return error(404, &format!("{full} not found"));
        };
        if repo["is_private"] == json!(true) && me.is_none() {
            return error(401, "Authentication required");
        }
        if rest.is_empty() {
            return json_response(200, &repo);
        }
        if rest == "/forks" {
            if m == "GET" {
                let forks: Vec<Value> = self
                    .repos
                    .iter()
                    .filter(|(_, x)| x["parent"]["full_name"] == json!(full))
                    .map(|(_, x)| x.clone())
                    .collect();
                return Self::page(&forks, url);
            }
            let Some(me) = me else {
                return error(401, "Authentication required");
            };
            let b = rec.body.clone().unwrap_or_default();
            let target = b["workspace"]["slug"]
                .as_str()
                .unwrap_or(&me.nickname)
                .to_owned();
            let name = b["name"]
                .as_str()
                .or_else(|| repo["name"].as_str())
                .unwrap_or_default()
                .to_owned();
            let fork = self.add_repo(&target, &name, json!({ "parent": { "full_name": full } }));
            return json_response(201, &fork);
        }
        if rest == "/src" && m == "POST" {
            self.branches
                .insert(format!("{full}#main"), full_sha(&format!("{full}#init")));
            return FakeHttpResponse::status(201);
        }
        if let Some(commit) = rest.strip_prefix("/commit/") {
            if let Some(sha) = commit.strip_suffix("/statuses")
                && !sha.contains('/')
            {
                let key = format!("{full}#{}", percent_decode(sha));
                let statuses = self.statuses.get(&key).cloned().unwrap_or_default();
                return Self::page(&statuses, url);
            }
            if !commit.contains('/') {
                let wanted = percent_decode(commit);
                for pr in self.prs.get(&full).cloned().unwrap_or_default() {
                    let sha = full_sha(&format!("pr{}", pr["id"]));
                    if sha.starts_with(&wanted) && wanted.len() <= 40 {
                        return json_response(200, &json!({ "hash": sha }));
                    }
                }
                if wanted.len() == 40
                    && wanted
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return json_response(200, &json!({ "hash": wanted }));
                }
                return error(404, "Commit not found");
            }
        }
        for kind in ["branches", "tags"] {
            if let Some(name) = rest.strip_prefix(&format!("/refs/{kind}/"))
                && !name.is_empty()
            {
                let hash = self
                    .branches
                    .get(&format!("{full}#{}", percent_decode(name)));
                return match hash {
                    Some(hash) if kind == "branches" => {
                        json_response(200, &json!({ "name": name, "target": { "hash": hash } }))
                    }
                    _ => error(404, "No such ref"),
                };
            }
        }
        if rest.starts_with("/diff/") {
            return FakeHttpResponse::status(200).body(self.diff_text.as_bytes());
        }
        if rest == "/pullrequests" {
            return self.pulls(rec, url, &full, me);
        }
        if let Some(after) = rest.strip_prefix("/pullrequests/") {
            let (id, tail) = after
                .split_once('/')
                .map_or((after, String::new()), |(a, b)| (a, format!("/{b}")));
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                return self.pull(rec, &full, id.parse().unwrap(), &tail, me);
            }
        }
        if rest == "/issues" || rest.starts_with("/issues/") {
            return self.issue_route(rec, url, &full, &rest, me);
        }
        error(404, "Not found")
    }

    fn pulls(
        &mut self,
        rec: &FakeRequest,
        url: &Url,
        full: &str,
        me: Option<&FakeUser>,
    ) -> FakeHttpResponse {
        let list = self.prs.get(full).cloned().unwrap_or_default();
        if rec.method == "GET" {
            let states = rec.query_all("state");
            let wanted: Vec<&str> = if states.is_empty() {
                vec!["OPEN"]
            } else {
                states
            };
            let mut out: Vec<Value> = list
                .into_iter()
                .filter(|x| wanted.contains(&x["state"].as_str().unwrap_or_default()))
                .collect();
            if let Some(branch) = rec
                .query_get("q")
                .and_then(|qq| between(qq, "source.branch.name = \"", "\""))
            {
                out.retain(|x| x["source"]["branch"]["name"] == json!(branch));
            }
            return Self::page(&out, url);
        }
        let Some(me) = me else {
            return error(401, "Authentication required");
        };
        let b = rec.body.clone().unwrap_or_default();
        let source_name = b["source"]["branch"]["name"].clone();
        let destination_name = b["destination"]["branch"]["name"].clone();
        let dup = list.iter().any(|x| {
            x["state"] == "OPEN"
                && x["source"]["branch"]["name"] == source_name
                && x["destination"]["branch"]["name"] == destination_name
        });
        if dup {
            return error(
                400,
                "There is already an open pull request for this source and destination branches",
            );
        }
        if source_name == destination_name {
            return error_with(
                400,
                "Source and destination are the same",
                json!({ "fields": {} }),
            );
        }
        let reviewers: Vec<Value> = b["reviewers"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|r| self.find_user(r))
            .map(|u| user_json(&u))
            .collect();
        let source_repo = b["source"]["repository"]["full_name"]
            .as_str()
            .unwrap_or(full)
            .to_owned();
        let next_hash = full_sha(&format!("pr{}", self.next_pr))[..12].to_owned();
        let pr = self.add_pull(
            full,
            json!({
                "title": b["title"],
                "description": b["description"],
                "draft": b["draft"],
                "reviewers": reviewers,
                "source": {
                    "branch": { "name": source_name },
                    "commit": { "hash": next_hash },
                    "repository": { "full_name": source_repo },
                },
                "destination": {
                    "branch": b["destination"]["branch"],
                    "commit": { "hash": "0123456789ab" },
                    "repository": { "full_name": full },
                },
                "author": user_json(me),
            }),
        );
        json_response(201, &pr)
    }

    fn pr_mut(&mut self, full: &str, id: u64) -> Option<&mut Value> {
        self.prs
            .get_mut(full)?
            .iter_mut()
            .find(|x| x["id"] == json!(id))
    }

    fn mark_merged(&mut self, full: &str, id: u64) -> Value {
        let pr = self.pr_mut(full, id).expect("pull request");
        pr["state"] = json!("MERGED");
        pr["merge_commit"] = json!({ "hash": &full_sha(&format!("merge{id}"))[..12] });
        pr.clone()
    }

    fn pull(
        &mut self,
        rec: &FakeRequest,
        full: &str,
        id: u64,
        rest: &str,
        me: Option<&FakeUser>,
    ) -> FakeHttpResponse {
        let Some(pr) = self.pr_mut(full, id).map(|p| p.clone()) else {
            return error(404, "No pull request");
        };
        if rest.is_empty() {
            return json_response(200, &pr);
        }
        if rest == "/diff" {
            let owner = full.split('/').next().unwrap_or_default();
            return FakeHttpResponse::status(302).header(
                "location",
                &format!(
                    "{}/repositories/{full}/diff/{owner}:abc..def",
                    self.api_base
                ),
            );
        }
        let Some(me) = me else {
            return error(401, "Authentication required");
        };
        if rest == "/approve" || rest == "/request-changes" {
            let state = if rest == "/approve" {
                "approved"
            } else {
                "changes_requested"
            };
            let pr = self.pr_mut(full, id).unwrap();
            pr["participants"].as_array_mut().unwrap().push(json!({
                "user": user_json(me),
                "role": "REVIEWER",
                "approved": state == "approved",
                "state": state,
            }));
            return json_response(200, &json!({ "approved": true }));
        }
        if rest == "/comments" && rec.method == "POST" {
            let b = rec.body.clone().unwrap_or_default();
            let inline = b.get("inline").cloned();
            if self.comment_failures > 0 && inline.is_some() == self.fail_inline {
                self.comment_failures -= 1;
                return error(500, "boom");
            }
            let comment_id = self.next_comment;
            self.next_comment += 1;
            let mut c = json!({
                "id": comment_id,
                "content": b["content"],
                "links": {
                    "html": {
                        "href": format!(
                            "https://bitbucket.org/{full}/pull-requests/{id}/_/diff#comment-{comment_id}"
                        ),
                    },
                },
            });
            if let Some(inline) = inline {
                c["inline"] = inline;
            }
            self.comments
                .entry(format!("{full}#{id}"))
                .or_default()
                .push(c.clone());
            return json_response(201, &c);
        }
        if let Some(comment) = rest.strip_prefix("/comments/")
            && rec.method == "DELETE"
            && let Ok(comment_id) = comment.parse::<u64>()
        {
            self.comments
                .entry(format!("{full}#{id}"))
                .or_default()
                .retain(|c| c["id"] != json!(comment_id));
            return FakeHttpResponse::status(204);
        }
        if rest == "/merge" && rec.method == "POST" {
            if self.merge_conflict {
                return error(409, "Merge conflicts");
            }
            let Some(polls) = self.async_merge_polls else {
                let merged = self.mark_merged(full, id);
                return json_response(200, &merged);
            };
            self.merge_polls.insert(format!("{full}#{id}"), polls);
            return FakeHttpResponse::status(202).header(
                "location",
                &format!(
                    "{}/repositories/{full}/pullrequests/{id}/merge/task-status/t1",
                    self.api_base
                ),
            );
        }
        if rest.starts_with("/merge/task-status/") {
            let key = format!("{full}#{id}");
            let left = self.merge_polls.get(&key).copied().unwrap_or(0);
            if left > 0 {
                self.merge_polls.insert(key, left - 1);
                return json_response(202, &json!({ "task_status": "PENDING" }));
            }
            let merged = self.mark_merged(full, id);
            let status = if self.async_merge_fails {
                "FAILED"
            } else {
                "SUCCESS"
            };
            return json_response(
                200,
                &json!({ "task_status": status, "merge_result": merged }),
            );
        }
        error(404, "Not found")
    }

    fn issue_route(
        &mut self,
        rec: &FakeRequest,
        url: &Url,
        full: &str,
        rest: &str,
        me: Option<&FakeUser>,
    ) -> FakeHttpResponse {
        if !self.tracker_enabled {
            return error(404, "Repository has no issue tracker.");
        }
        let list = self.issues.get(full).cloned().unwrap_or_default();
        if rest == "/issues" && rec.method == "GET" {
            let mut out = list;
            if let Some(qq) = rec.query_get("q") {
                let states = all_between(qq, "state = \"", "\"");
                if !states.is_empty() {
                    out.retain(|x| states.iter().any(|s| x["state"] == json!(s)));
                }
                if let Some(title) = between(qq, "title ~ \"", "\"") {
                    out.retain(|x| x["title"].as_str().unwrap_or_default().contains(&title));
                }
            }
            return Self::page(&out, url);
        }
        if me.is_none() && rec.method != "GET" {
            return error(401, "Authentication required");
        }
        if rest == "/issues" && rec.method == "POST" {
            let b = rec.body.clone().unwrap_or_default();
            if b["title"].as_str().unwrap_or_default().trim().is_empty() {
                return error(400, "title: required");
            }
            let mut over = json!({ "title": b["title"], "content": b["content"] });
            if let Some(u) = b.get("assignee").and_then(|a| self.find_user(a)) {
                over["assignee"] = user_json(&u);
            }
            let issue = self.add_issue(full, over);
            return json_response(201, &issue);
        }
        let id: Option<u64> = rest.split('/').nth(2).and_then(|s| s.parse().ok());
        let users = self.users.clone();
        let Some(issue) = self.issues.get_mut(full).and_then(|l| {
            l.iter_mut()
                .find(|x| id.is_some_and(|id| x["id"] == json!(id)))
        }) else {
            return error(404, "No issue");
        };
        if rec.method == "GET" {
            return json_response(200, issue);
        }
        if rec.method == "PUT" {
            let b = rec.body.clone().unwrap_or_default();
            for k in ["title", "content", "state"] {
                if let Some(v) = b.get(k) {
                    issue[k] = v.clone();
                }
            }
            if let Some(a) = b.get("assignee") {
                let found = users.iter().find(|u| {
                    a.get("account_id").and_then(Value::as_str) == Some(u.account_id.as_str())
                        || a.get("uuid").and_then(Value::as_str) == Some(u.uuid.as_str())
                });
                match found {
                    Some(u) => issue["assignee"] = user_json(u),
                    None => {
                        issue.as_object_mut().unwrap().remove("assignee");
                    }
                }
            }
            return json_response(200, issue);
        }
        error(404, "Not found")
    }
}

/// The text between `start` and the next `end` (TS `/start([^"]*)"/` captures).
fn between(text: &str, start: &str, end: &str) -> Option<String> {
    let from = text.find(start)? + start.len();
    let rest = &text[from..];
    let to = rest.find(end)?;
    Some(rest[..to].to_owned())
}

/// Every capture of `start(...)end`.
fn all_between(text: &str, start: &str, end: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(from) = rest.find(start) {
        let tail = &rest[from + start.len()..];
        let Some(to) = tail.find(end) else {
            break;
        };
        out.push(tail[..to].to_owned());
        rest = &tail[to + end.len()..];
    }
    out
}

/// `decodeURIComponent` for well-formed input.
pub fn percent_decode(text: &str) -> String {
    let hex = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let pair = (bytes[i] == b'%')
            .then(|| Some((hex(*bytes.get(i + 1)?)?, hex(*bytes.get(i + 2)?)?)))
            .flatten();
        if let Some((hi, lo)) = pair {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_base64(text: &str) -> Option<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits: u32 = 0;
    let mut count = 0;
    let mut out = Vec::new();
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = u32::try_from(ALPHABET.iter().position(|&a| a == c)?).ok()?;
        bits = (bits << 6) | v;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).ok()?);
        }
    }
    String::from_utf8(out).ok()
}

/// `base64` of `text`'s UTF-8 bytes (TS `btoa` on ASCII).
pub fn btoa(text: &str) -> String {
    base64(text.as_bytes())
}

/// A JSON response (TS `json`).
pub fn json_response(status: u16, body: &Value) -> FakeHttpResponse {
    FakeHttpResponse::status(status)
        .header("content-type", "application/json")
        .body(body.to_string())
}

/// A Bitbucket error body (TS `err`).
pub fn error(status: u16, message: &str) -> FakeHttpResponse {
    error_with(status, message, json!({}))
}

/// A Bitbucket error body with extra fields in `error`.
pub fn error_with(status: u16, message: &str, extra: Value) -> FakeHttpResponse {
    let mut e = Map::new();
    e.insert("message".into(), json!(message));
    if let Value::Object(extra) = extra {
        e.extend(extra);
    }
    json_response(status, &json!({ "type": "error", "error": e }))
}

/// The shared imitation: tests mutate it between calls, the routes answer from it.
#[derive(Clone, Default)]
pub struct FakeBitbucket {
    world: Arc<Mutex<World>>,
}

impl FakeBitbucket {
    pub fn new() -> Self {
        Self::default()
    }

    /// Locks the state.
    pub fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add_repo(&self, owner: &str, name: &str) -> Value {
        self.world().add_repo(owner, name, json!({}))
    }

    pub fn add_repo_with(&self, owner: &str, name: &str, extra: Value) -> Value {
        self.world().add_repo(owner, name, extra)
    }

    pub fn add_pull(&self, full: &str) -> Value {
        self.world().add_pull(full, json!({}))
    }

    pub fn add_pull_with(&self, full: &str, over: Value) -> Value {
        self.world().add_pull(full, over)
    }

    pub fn add_issue(&self, full: &str) -> Value {
        self.world().add_issue(full, json!({}))
    }

    pub fn add_issue_with(&self, full: &str, over: Value) -> Value {
        self.world().add_issue(full, over)
    }

    /// Installs a hook that may answer instead of the imitation.
    pub fn on_request(
        &self,
        hook: impl Fn(&FakeRequest, &World) -> Option<FakeHttpResponse> + Send + Sync + 'static,
    ) {
        self.world().on_request = Some(Arc::new(hook));
    }

    /// Every request so far.
    pub fn log(&self) -> Vec<FakeRequest> {
        self.world().log.clone()
    }

    /// The last request.
    pub fn last(&self) -> FakeRequest {
        self.world().log.last().cloned().expect("a request")
    }

    /// Answers one request.
    pub fn respond(&self, req: &HttpRequest) -> FakeHttpResponse {
        self.world().respond(req)
    }
}
