//! Port of `schemas.test.ts` (the method and event tables, the boundary checks of parameters,
//! and the structural guarantee that no result or event type can carry a secret) and of the
//! run-time case of `api-hosting.type.test.ts` (every declared method has a handler, the events
//! are declared).
//!
//! TS walks the zod schemas for property names; Rust has no schema objects, so the walk runs
//! over a fully populated sample of every parameter, result and payload type (every optional
//! field set), decoded into the type and serialised again.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::collections::BTreeSet;

use gitaverse_api::{Event, Method, Payload, decode_params, decode_payload};
use gitaverse_api_hosting::events::{
    AccountConnected, AccountDisconnected, AccountUpdated, CircuitClosed, CircuitHalfOpened,
    CircuitOpened, OauthCompleted, OauthFailed, OauthStarted,
};
use gitaverse_api_hosting::methods::{
    HostingAccountConnect, HostingAccountDisconnect, HostingAccountList, HostingAccountSetDefault,
    HostingAccountUpdate, HostingAccountUser, HostingCiStatus, HostingDecorationsGet,
    HostingDecorationsRefresh, HostingForkCreate, HostingForkList, HostingIssueBranchName,
    HostingIssueCreate, HostingIssueCreateBranch, HostingIssueGet, HostingIssueList,
    HostingIssueUpdate, HostingOauthActive, HostingOauthCancel, HostingOauthStart,
    HostingProviderList, HostingPullCheckout, HostingPullCreate, HostingPullDiff,
    HostingPullForBranch, HostingPullGet, HostingPullList, HostingPullMerge, HostingPullReview,
    HostingPullTemplates, HostingRemoteList, HostingRepoCreate, HostingRepoGet, HostingRepoList,
    HostingSshKeyUpload, HostingTrackerClear, HostingTrackerGet, HostingTrackerSet,
};
use gitaverse_api_hosting::{
    HOSTING_EVENT_NAMES, HOSTING_METHOD_NAMES, HostingApiServices, HostingDeps, HostingSessions,
    has_control, hosting_methods,
};
use serde_json::{Value, json};

const REPO_ID: &str = "r-1";

fn accepts<M: Method>(params: Value) -> bool {
    decode_params::<M::Params>(Payload::Json(params)).is_ok()
}

/// Every property name reachable in a JSON value.
fn property_names(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                out.push(k.clone());
                property_names(x, out);
            }
        }
        Value::Array(items) => {
            for x in items {
                property_names(x, out);
            }
        }
        _ => {}
    }
}

// --- samples ----------------------------------------------------------------------------------

fn user() -> Value {
    json!({ "login": "ann", "name": "Ann", "avatarUrl": "https://h/a.png" })
}

fn repo_id() -> Value {
    json!({ "host": "h", "owner": "o", "name": "n" })
}

fn repo() -> Value {
    json!({
        "id": repo_id(), "description": "d", "private": false, "fork": true,
        "parent": repo_id(), "defaultBranch": "main", "webUrl": "https://h/o/n",
        "httpsCloneUrl": "https://h/o/n.git", "sshCloneUrl": "git@h:o/n.git", "updatedAt": 1,
    })
}

fn side() -> Value {
    json!({ "ref": "b", "sha": "a", "repo": repo_id(), "cloneUrl": "https://h/o/n.git" })
}

fn pull() -> Value {
    json!({
        "number": 1, "title": "t", "body": "b", "state": "open", "draft": false,
        "author": user(), "webUrl": "https://h/p/1", "head": side(), "base": side(),
        "checkoutRef": "refs/pull/1/head", "labels": ["l"], "assignees": [user()],
        "reviewers": [user()], "reviewState": "none", "mergeable": true,
        "createdAt": 1, "updatedAt": 2, "mergedAt": 3,
    })
}

fn issue() -> Value {
    json!({
        "number": 1, "key": "#1", "title": "t", "body": "b", "state": "open", "author": user(),
        "webUrl": "https://h/i/1", "labels": ["l"], "assignees": [user()],
        "createdAt": 1, "updatedAt": 2,
    })
}

fn account() -> Value {
    json!({
        "id": "fake:h:ann", "providerId": "fake", "host": "h", "baseUrl": "https://h/api",
        "login": "ann", "displayName": "Ann", "avatarUrl": "https://h/a", "auth": "pat",
        "scopes": ["repo"], "owners": ["o"], "isDefault": true, "addedAt": 1,
    })
}

fn flows() -> Value {
    json!([
        { "kind": "pkce", "flowId": "f", "providerId": "p", "host": "h",
          "authorizeUrl": "https://h/a", "expiresAt": 1 },
        { "kind": "device", "flowId": "g", "providerId": "p", "host": "h", "userCode": "U",
          "verificationUri": "https://h/d", "verificationUriComplete": "https://h/d?c",
          "expiresAt": 1 },
    ])
}

fn ci() -> Value {
    json!({
        "sha": "a", "state": "success",
        "checks": [{ "name": "c", "state": "failure", "url": "https://ci", "description": "d" }],
        "url": "https://ci",
    })
}

fn decorations() -> Value {
    json!({
        "providerId": "p", "partial": false,
        "entries": [{ "remote": "origin", "branch": "b", "pullRequest": pull() }],
        "ci": { "a": ci() },
        "issueLinks": { "b": {
            "providerId": "p", "host": "h", "owner": "o", "name": "n", "number": 1,
            "key": "#1", "title": "t", "webUrl": "https://h/i/1",
        } },
    })
}

fn page(item: &Value) -> Value {
    json!({ "items": [item], "nextCursor": "2" })
}

const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5 me@host";

/// One method's full parameter and result samples, decoded and serialised again.
struct Sample {
    name: &'static str,
    params: Value,
    result: Value,
    takes_repo_id: bool,
    refuses_bad_repo_ids: bool,
    /// The parameters are refused unless they are an object (zod `z.object`), also as an
    /// array of the sample's values (serde would read a struct from it positionally).
    refuses_non_objects: bool,
    /// The members of the sample that accept `null` (none: zod `.optional()` refuses it, and
    /// no parameter of the group is `.nullable()`).
    null_accepted: Vec<String>,
}

fn sample<M: Method>(params: Value, result: Value) -> Sample {
    let typed: M::Params = decode_params(Payload::Json(params.clone()))
        .unwrap_or_else(|i| panic!("{}: sample params refused: {i:?}", M::NAME));
    let result: M::Result = serde_json::from_value(result)
        .unwrap_or_else(|e| panic!("{}: sample result refused: {e}", M::NAME));
    let params_back = serde_json::to_value(&typed).unwrap();
    assert_eq!(
        params_back,
        params,
        "{}: every sample field is declared",
        M::NAME
    );
    let takes_repo_id = params.get("repoId").is_some();
    let refuses_bad_repo_ids = takes_repo_id
        && ["", "not an id"].iter().all(|bad| {
            let mut p = params.clone();
            p["repoId"] = json!(bad);
            !accepts::<M>(p)
        });
    let positional = Value::Array(
        params
            .as_object()
            .map(|o| o.values().cloned().collect())
            .unwrap_or_default(),
    );
    let refuses_non_objects = [
        json!(null),
        json!("x"),
        json!(3),
        json!(true),
        json!([]),
        json!([REPO_ID]),
        positional,
    ]
    .into_iter()
    .all(|bad| !accepts::<M>(bad));
    let null_accepted = params
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| {
            let mut p = params.clone();
            p[key.as_str()] = Value::Null;
            accepts::<M>(p)
        })
        .map(|(key, _)| key.clone())
        .collect();
    Sample {
        name: M::NAME,
        params,
        result: serde_json::to_value(&result).unwrap(),
        takes_repo_id,
        refuses_bad_repo_ids,
        refuses_non_objects,
        null_accepted,
    }
}

fn samples() -> Vec<Sample> {
    let r = || json!(REPO_ID);
    let acct = "fake:h:ann";
    vec![
        sample::<HostingProviderList>(
            json!({}),
            json!({ "providers": [{ "id": "p", "displayName": "P", "defaultHosts": ["h"], "oauth": true }] }),
        ),
        sample::<HostingAccountList>(json!({}), json!({ "accounts": [account()] })),
        sample::<HostingAccountConnect>(
            json!({
                "providerId": "fake", "host": "h", "baseUrl": "https://h/api",
                "token": "fake-token-0001", "scopes": ["repo"], "owners": ["o"],
                "makeDefault": true,
            }),
            json!({ "account": account() }),
        ),
        sample::<HostingAccountUpdate>(
            json!({ "accountId": acct, "owners": ["o"], "displayName": "Ann" }),
            json!({ "account": account() }),
        ),
        sample::<HostingAccountSetDefault>(
            json!({ "accountId": acct }),
            json!({ "account": account() }),
        ),
        sample::<HostingAccountDisconnect>(json!({ "accountId": acct }), Value::Null),
        sample::<HostingAccountUser>(json!({ "accountId": acct }), json!({ "user": user() })),
        sample::<HostingOauthStart>(
            json!({
                "providerId": "fake", "host": "h", "baseUrl": "https://h/api", "flow": "auto",
                "owners": ["o"], "makeDefault": false,
            }),
            json!({ "flow": flows()[0] }),
        ),
        sample::<HostingOauthCancel>(json!({ "flowId": "f" }), json!({ "cancelled": true })),
        sample::<HostingOauthActive>(json!({}), json!({ "flows": flows() })),
        sample::<HostingRepoList>(
            json!({
                "accountId": acct, "affiliation": "member", "owner": "o", "search": "s",
                "cursor": "c", "perPage": 10,
            }),
            page(&repo()),
        ),
        sample::<HostingRepoGet>(
            json!({ "accountId": acct, "owner": "o", "name": "n" }),
            json!({ "repo": repo() }),
        ),
        sample::<HostingRepoCreate>(
            json!({
                "accountId": acct, "name": "n", "owner": "o", "description": "d",
                "private": true, "initialize": true,
            }),
            json!({ "repo": repo() }),
        ),
        sample::<HostingForkList>(
            json!({ "accountId": acct, "owner": "o", "name": "n", "cursor": "c", "perPage": 5 }),
            page(&repo()),
        ),
        sample::<HostingForkCreate>(
            json!({
                "accountId": acct, "owner": "o", "name": "n", "forkOwner": "f", "forkName": "m",
            }),
            json!({ "repo": repo() }),
        ),
        sample::<HostingSshKeyUpload>(
            json!({ "accountId": acct, "title": "t", "publicKey": KEY }),
            json!({ "id": "1", "title": "t" }),
        ),
        sample::<HostingRemoteList>(
            json!({ "repoId": r() }),
            json!({ "remotes": [{
                "remote": "origin", "url": "https://h/o/n.git", "providerId": "p",
                "repo": repo_id(), "accountId": acct,
            }] }),
        ),
        sample::<HostingPullList>(
            json!({
                "repoId": r(), "remote": "origin", "state": "all", "filter": "mine",
                "author": "a", "assignee": "b", "reviewer": "c", "head": "h", "base": "main",
                "search": "s", "cursor": "c", "perPage": 3,
            }),
            page(&pull()),
        ),
        sample::<HostingPullGet>(
            json!({ "repoId": r(), "number": 1, "remote": "origin" }),
            json!({ "pullRequest": pull() }),
        ),
        sample::<HostingPullForBranch>(
            json!({ "repoId": r(), "branch": "b" }),
            json!({ "pullRequest": pull() }),
        ),
        sample::<HostingPullTemplates>(
            json!({ "repoId": r() }),
            json!({ "templates": [{ "name": "default", "body": "b" }] }),
        ),
        sample::<HostingPullCreate>(
            json!({
                "repoId": r(), "title": "t", "body": "b", "template": "default", "branch": "b",
                "headRemote": "fork", "base": "main", "draft": true, "reviewers": ["r"],
                "assignees": ["a"], "labels": ["l"], "remote": "origin",
            }),
            json!({ "pullRequest": pull() }),
        ),
        sample::<HostingPullMerge>(
            json!({
                "repoId": r(), "number": 1, "method": "squash", "expectedHeadSha": "a".repeat(40),
                "title": "t", "message": "m", "deleteBranch": true,
            }),
            json!({ "merged": true, "sha": "a" }),
        ),
        sample::<HostingPullReview>(
            json!({
                "repoId": r(), "number": 1, "event": "approve", "body": "b",
                "comments": [{ "path": "a", "line": 1, "side": "left", "body": "c", "suggestion": "s" }],
            }),
            json!({ "id": "r1", "state": "approve", "webUrl": "https://h/r" }),
        ),
        sample::<HostingPullDiff>(
            json!({ "repoId": r(), "number": 1 }),
            json!({ "diff": "d", "truncated": false }),
        ),
        sample::<HostingPullCheckout>(
            json!({
                "repoId": r(), "number": 1, "mode": "worktree", "worktreePath": "/w",
                "branchName": "b", "policy": "force", "remote": "origin",
            }),
            json!({ "opId": "c1:r1", "journalEntryIds": ["j"], "checkout": {
                "pullRequest": pull(), "branch": "b", "remote": "origin", "addedRemote": false,
                "reusedBranch": false, "tracking": true, "startPoint": "origin/b",
                "worktreePath": "/w", "journalEntryIds": ["j"],
            } }),
        ),
        sample::<HostingCiStatus>(
            json!({ "repoId": r(), "ref": "main", "remote": "origin" }),
            json!({ "status": ci() }),
        ),
        sample::<HostingDecorationsRefresh>(json!({ "repoId": r() }), decorations()),
        sample::<HostingDecorationsGet>(json!({ "repoId": r() }), decorations()),
        sample::<HostingTrackerGet>(
            json!({ "repoId": r() }),
            json!({ "config": { "kind": "remote", "remote": "origin" }, "source": "global" }),
        ),
        sample::<HostingTrackerSet>(
            json!({ "repoId": r(), "config": {
                "kind": "repository", "providerId": "p", "host": "h", "owner": "o", "name": "n",
            } }),
            Value::Null,
        ),
        sample::<HostingTrackerClear>(json!({ "repoId": r() }), Value::Null),
        sample::<HostingIssueList>(
            json!({
                "repoId": r(), "state": "closed", "assignee": "a", "author": "b",
                "labels": ["l"], "search": "s", "cursor": "c", "perPage": 2,
            }),
            page(&issue()),
        ),
        sample::<HostingIssueGet>(
            json!({ "repoId": r(), "number": 1 }),
            json!({ "issue": issue() }),
        ),
        sample::<HostingIssueCreate>(
            json!({ "repoId": r(), "title": "t", "body": "b", "labels": ["l"], "assignees": ["a"] }),
            json!({ "issue": issue() }),
        ),
        sample::<HostingIssueUpdate>(
            json!({
                "repoId": r(), "number": 1, "title": "t", "body": "b", "state": "closed",
                "labels": ["l"], "assignees": ["a"],
            }),
            json!({ "issue": issue() }),
        ),
        sample::<HostingIssueBranchName>(
            json!({
                "repoId": r(), "number": 1, "template": "{number}", "maxLength": 40,
                "lowercase": true, "separator": "_",
            }),
            json!({ "name": "1" }),
        ),
        sample::<HostingIssueCreateBranch>(
            json!({
                "repoId": r(), "number": 1, "name": "b", "startPoint": "main",
                "checkout": "refuse", "template": "{number}", "maxLength": 40,
                "lowercase": false, "separator": ".",
            }),
            json!({
                "opId": "o", "journalEntryId": "j", "branch": "b", "linked": true, "issue": issue(),
            }),
        ),
    ]
}

/// The payload of every event, fully populated, decoded and serialised again.
fn event_samples() -> Vec<(&'static str, Value)> {
    fn one<E: Event>(payload: Value) -> (&'static str, Value) {
        let typed: E::Payload = serde_json::from_value(payload)
            .unwrap_or_else(|e| panic!("{}: sample refused: {e}", E::NAME));
        (E::NAME, serde_json::to_value(&typed).unwrap())
    }
    vec![
        one::<OauthStarted>(json!({ "info": flows()[1] })),
        one::<OauthCompleted>(json!({ "flowId": "f", "accountId": "a" })),
        one::<OauthFailed>(json!({ "flowId": "f", "code": "AuthFailed", "reason": "denied" })),
        one::<AccountConnected>(json!({ "account": account() })),
        one::<AccountUpdated>(json!({ "account": account() })),
        one::<AccountDisconnected>(json!({ "id": "a", "providerId": "p", "host": "h" })),
        one::<CircuitOpened>(json!({ "name": "n", "retryAt": 1, "reason": "failures" })),
        one::<CircuitHalfOpened>(json!({ "name": "n" })),
        one::<CircuitClosed>(json!({ "name": "n" })),
    ]
}

// --- tables -----------------------------------------------------------------------------------

#[test]
fn lists_every_method_under_the_hosting_prefix_once() {
    let unique: BTreeSet<&str> = HOSTING_METHOD_NAMES.iter().copied().collect();
    assert_eq!(unique.len(), HOSTING_METHOD_NAMES.len());
    for n in HOSTING_METHOD_NAMES {
        let parts: Vec<&str> = n.split('.').collect();
        assert_eq!(parts.len(), 3, "{n}");
        assert_eq!(parts[0], "hosting", "{n}");
        assert!(
            parts[1..]
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphabetic())),
            "{n}"
        );
    }
    let names: Vec<&str> = samples().iter().map(|s| s.name).collect();
    assert_eq!(names, HOSTING_METHOD_NAMES);
}

#[test]
fn pins_the_method_names_a_rename_is_a_wire_breaking_change() {
    let mut methods = HOSTING_METHOD_NAMES.to_vec();
    methods.sort_unstable();
    assert_eq!(
        methods,
        [
            "hosting.account.connect",
            "hosting.account.disconnect",
            "hosting.account.list",
            "hosting.account.setDefault",
            "hosting.account.update",
            "hosting.account.user",
            "hosting.ci.status",
            "hosting.decorations.get",
            "hosting.decorations.refresh",
            "hosting.fork.create",
            "hosting.fork.list",
            "hosting.issue.branchName",
            "hosting.issue.create",
            "hosting.issue.createBranch",
            "hosting.issue.get",
            "hosting.issue.list",
            "hosting.issue.update",
            "hosting.oauth.active",
            "hosting.oauth.cancel",
            "hosting.oauth.start",
            "hosting.provider.list",
            "hosting.pull.checkout",
            "hosting.pull.create",
            "hosting.pull.diff",
            "hosting.pull.forBranch",
            "hosting.pull.get",
            "hosting.pull.list",
            "hosting.pull.merge",
            "hosting.pull.review",
            "hosting.pull.templates",
            "hosting.remote.list",
            "hosting.repo.create",
            "hosting.repo.get",
            "hosting.repo.list",
            "hosting.sshKey.upload",
            "hosting.tracker.clear",
            "hosting.tracker.get",
            "hosting.tracker.set",
        ]
    );
    let mut events = HOSTING_EVENT_NAMES.to_vec();
    events.sort_unstable();
    assert_eq!(
        events,
        [
            "account.connected",
            "account.disconnected",
            "account.updated",
            "circuit.closed",
            "circuit.halfOpened",
            "circuit.opened",
            "oauth.completed",
            "oauth.failed",
            "oauth.started",
        ]
    );
    let declared: Vec<&str> = event_samples().iter().map(|(n, _)| *n).collect();
    assert_eq!(declared, HOSTING_EVENT_NAMES);
}

// --- no secret can leave through a result or an event -----------------------------------------

fn secretish(p: &str) -> bool {
    let p = p.to_lowercase();
    [
        "token",
        "password",
        "passwd",
        "secret",
        "credential",
        "authorization",
        "apikey",
        "refresh",
    ]
    .iter()
    .any(|w| p.contains(w))
}

#[test]
fn no_result_schema_has_a_token_like_property() {
    for s in samples() {
        let mut names = Vec::new();
        property_names(&s.result, &mut names);
        let bad: Vec<&String> = names.iter().filter(|p| secretish(p)).collect();
        assert!(bad.is_empty(), "{}: {bad:?}", s.name);
    }
}

#[test]
fn no_event_schema_has_a_token_like_property() {
    for (name, payload) in event_samples() {
        let mut names = Vec::new();
        property_names(&payload, &mut names);
        let bad: Vec<&String> = names.iter().filter(|p| secretish(p)).collect();
        assert!(bad.is_empty(), "{name}: {bad:?}");
    }
}

#[test]
fn the_only_parameter_that_carries_a_token_is_hosting_account_connect() {
    let carriers: Vec<&str> = samples()
        .into_iter()
        .filter(|s| {
            let mut names = Vec::new();
            property_names(&s.params, &mut names);
            names.iter().any(|p| {
                let p = p.to_lowercase();
                p.contains("token") || p.contains("password") || p.contains("secret")
            })
        })
        .map(|s| s.name)
        .collect();
    assert_eq!(carriers, ["hosting.account.connect"]);
}

// --- parameters -------------------------------------------------------------------------------

#[test]
fn every_repository_method_requires_a_valid_repo_id() {
    let repo_methods: Vec<Sample> = samples().into_iter().filter(|s| s.takes_repo_id).collect();
    assert!(repo_methods.len() > 20);
    for s in repo_methods {
        assert!(s.refuses_bad_repo_ids, "{}", s.name);
    }
}

#[test]
fn no_parameter_member_takes_null() {
    // Every sample sets every optional member; each one refuses `null`.
    for s in samples() {
        assert!(
            s.null_accepted.is_empty(),
            "{}: {:?}",
            s.name,
            s.null_accepted
        );
    }
    // Nested: the tracker's optional remote.
    assert!(!accepts::<HostingTrackerSet>(
        json!({ "repoId": REPO_ID, "config": { "kind": "remote", "remote": null } })
    ));
    assert!(accepts::<HostingTrackerSet>(
        json!({ "repoId": REPO_ID, "config": { "kind": "remote" } })
    ));
}

#[test]
fn every_method_refuses_non_objects() {
    // zod `z.object` refuses every non-object, strict or not.
    let all = samples();
    assert_eq!(all.len(), HOSTING_METHOD_NAMES.len());
    for s in all {
        assert!(s.refuses_non_objects, "{}", s.name);
    }
}

fn connect(token: &str) -> bool {
    accepts::<HostingAccountConnect>(json!({ "providerId": "github", "token": token }))
}

#[test]
fn tokens_length_whitespace_and_control_characters() {
    assert!(connect("ghp_abcdefghijklmnop"));
    assert!(connect(&"x".repeat(4096)));
    assert!(!connect(&"x".repeat(4097)));
    assert!(!connect("1234567"));
    assert!(connect("12345678"));
    assert!(!connect("abcd efgh"));
    assert!(!connect("abcdefgh\t"));
    assert!(!connect("abcdefgh\u{7f}"));
    assert!(!connect(" abcdefgh"));
}

#[test]
fn base_urls_http_s_without_credentials() {
    let p = |base_url: &str| {
        accepts::<HostingAccountConnect>(json!({
            "providerId": "github", "token": "ghp_abcdefghijklmnop", "baseUrl": base_url,
        }))
    };
    assert!(p("https://ghe.example.com/api/v3"));
    assert!(p("http://127.0.0.1:8080"));
    assert!(p("https://[::1]:3000/x"));
    assert!(!p("https://u:p@ghe.example.com"));
    assert!(!p("https://u@ghe.example.com"));
    assert!(!p("javascript:alert(1)"));
    assert!(!p("file:///etc/passwd"));
    assert!(!p(""));
    assert!(!p(&format!("https://h/{}", "a".repeat(2048))));
}

#[test]
fn hosts() {
    let p =
        |host: &str| accepts::<HostingOauthStart>(json!({ "providerId": "github", "host": host }));
    assert!(p("github.com"));
    assert!(p("ghe.example.com:8443"));
    assert!(p("[::1]:3000"));
    assert!(!p("a/b"));
    assert!(!p("a b"));
    assert!(!p("a@b"));
    assert!(!p(""));
}

#[test]
fn numbers_are_positive_safe_integers() {
    let p =
        |number: Value| accepts::<HostingPullGet>(json!({ "repoId": REPO_ID, "number": number }));
    assert!(p(json!(1)));
    assert!(p(json!(9_007_199_254_740_991_u64)));
    // NaN and Infinity reach a JSON boundary as `null`.
    for bad in [
        json!(0),
        json!(-1),
        json!(1.1),
        Value::Null,
        json!(9_007_199_254_740_993_u64),
        json!("1"),
    ] {
        assert!(!p(bad.clone()), "{bad}");
    }
}

#[test]
fn free_text_accepts_tabs_and_line_breaks_but_not_other_control_characters() {
    let p = |body: &str| {
        accepts::<HostingIssueCreate>(json!({ "repoId": REPO_ID, "title": "t", "body": body }))
    };
    assert!(p("a\r\nb\tc\n"));
    assert!(p(""));
    assert!(!p("a\u{0}b"));
    assert!(!p("a\u{1b}b"));
    assert!(!p("a\u{7f}b"));
}

#[test]
fn review_comments_bounds() {
    let p = |comments: Vec<Value>| {
        accepts::<HostingPullReview>(json!({
            "repoId": REPO_ID, "number": 1, "event": "comment", "body": "", "comments": comments,
        }))
    };
    let c = json!({ "path": "a", "line": 1, "side": "left", "body": "" });
    assert!(p(Vec::new()));
    assert!(p(vec![c.clone(); 500]));
    assert!(!p(vec![c; 501]));
}

#[test]
fn review_requires_the_comments_array_no_accidental_default() {
    assert!(!accepts::<HostingPullReview>(json!({
        "repoId": REPO_ID, "number": 1, "event": "approve", "body": "",
    })));
}

#[test]
fn branch_name_options_are_bounded() {
    let p = |o: Value| {
        let mut params = json!({ "repoId": REPO_ID, "number": 1 });
        for (k, v) in o.as_object().unwrap() {
            params[k] = v.clone();
        }
        accepts::<HostingIssueBranchName>(params)
    };
    assert!(p(json!({ "maxLength": 8 })));
    assert!(!p(json!({ "maxLength": 7 })));
    assert!(!p(json!({ "maxLength": 256 })));
    assert!(!p(json!({ "separator": "/" })));
    assert!(!p(json!({ "template": "a\nb" })));
}

#[test]
fn tracker_config_is_a_closed_union() {
    let p = |config: Value| accepts::<HostingTrackerSet>(json!({ "config": config }));
    assert!(p(json!({ "kind": "none" })));
    assert!(p(json!({ "kind": "remote" })));
    assert!(p(json!({ "kind": "remote", "remote": "origin" })));
    assert!(p(json!({
        "kind": "repository", "providerId": "github", "host": "github.com", "owner": "a", "name": "b",
    })));
    assert!(!p(json!({
        "kind": "repository", "providerId": "github", "host": "github.com", "owner": "a", "name": "a/b",
    })));
    assert!(!p(json!({ "kind": "github" })));
}

#[test]
fn has_control_detects_c0_and_del() {
    assert!(!has_control("abc"));
    assert!(!has_control(""));
    assert!(has_control("a\u{0}"));
    assert!(has_control("a\n"));
    assert!(has_control("\u{7f}"));
    assert!(!has_control("ünï🚀"));
}

// --- events -----------------------------------------------------------------------------------

fn parses<E: Event>(payload: Value) -> bool {
    decode_payload::<E::Payload>(Payload::Json(payload)).is_ok()
}

#[test]
fn events_parse_their_payloads_and_refuse_extra_types() {
    assert!(parses::<OauthCompleted>(
        json!({ "flowId": "f", "accountId": "a" })
    ));
    assert!(parses::<OauthFailed>(
        json!({ "flowId": "f", "code": "Cancelled" })
    ));
    assert!(!parses::<OauthFailed>(json!({ "flowId": "f" })));
    assert!(parses::<OauthStarted>(json!({ "info": {
        "kind": "device", "flowId": "f", "providerId": "p", "host": "h", "userCode": "U",
        "verificationUri": "v", "expiresAt": 1,
    } })));
    assert!(!parses::<OauthStarted>(
        json!({ "info": { "kind": "telepathy" } })
    ));
    assert!(parses::<CircuitClosed>(json!({ "name": "x" })));
    assert!(!parses::<CircuitOpened>(
        json!({ "name": "x", "retryAt": "soon", "reason": "r" })
    ));
}

// --- api-hosting.type.test.ts: the run-time case -----------------------------------------------

struct NoSessions;

impl HostingSessions for NoSessions {
    fn get(
        &self,
        _id: &gitaverse_domain::RepoId,
    ) -> Option<std::sync::Arc<gitaverse_application::RepositorySession>> {
        None
    }
}

#[test]
fn every_schema_has_a_handler_and_every_handler_a_schema_events_are_declared() {
    support::run(|spawn| async move {
        let rig =
            support::unit_rig::boot_unit(&spawn, support::unit_rig::UnitOptions::default()).await;
        let mut group = hosting_methods(HostingDeps {
            services: HostingApiServices::from_integration(&rig.services),
            sessions: std::sync::Arc::new(NoSessions),
        });
        assert_eq!(group.name(), "hosting");
        assert_eq!(group.method_names(), HOSTING_METHOD_NAMES);
        assert_eq!(group.event_names(), HOSTING_EVENT_NAMES);
        assert!(group.take_start().is_some());
        assert_eq!(group.take_tasks().len(), 1);
        // The server serves exactly the declared names (with the read group's).
        let served = rig.server.method_names();
        for n in HOSTING_METHOD_NAMES {
            assert!(served.iter().any(|s| s == n), "{n}");
        }
        rig.dispose().await;
    });
}
