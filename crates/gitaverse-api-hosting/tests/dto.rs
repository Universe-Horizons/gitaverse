//! Port of `dto.test.ts`: unit tests of the DTO mappers. Every record maps field by field,
//! URLs are redacted, optional fields stay absent, provider-supplied keys stay plain keys, and
//! nothing that looks like a token survives.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_api::wire::{envelope_from_json, envelope_to_json};
use gitaverse_api::{Envelope, Payload, decode_payload};
use gitaverse_api_hosting::{
    HostedIssueDto, HostedRepoDto, HostingPullGetResult, IssueResult, MAX_DIFF_CHARS,
    PullRequestResult, RepoResult, dto,
};
use gitaverse_application::{
    AccountAuth, BranchFromIssueCreated, BranchFromIssueResult, CommandResult, HostedRemote,
    HostingAccount, IssueLink, IssueTrackerConfig, OAuthFlowInfo, PrBranchEntry,
    PrDecorationSnapshot, PullRequestCheckoutResult,
};
use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use gitaverse_ports::{
    HostedCiCheck, HostedCiState, HostedCiStatus, HostedIssue, HostedIssueState, HostedPrSide,
    HostedPrState, HostedPullRequest, HostedRepo, HostedRepoId, HostedReviewState, HostedUser,
    ProviderContext, TokenSource,
};
use gitaverse_testing::{FakeClock, FakeHttpClient};
use serde_json::{Value, json};
use support::{FakeHostingWorld, assert_matches, fake_connection};

const HOST: &str = "fake.example";

fn id() -> HostedRepoId {
    HostedRepoId {
        host: HOST.into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

fn repo() -> HostedRepo {
    HostedRepo {
        id: id(),
        description: "d".into(),
        private: true,
        fork: true,
        parent: Some(HostedRepoId {
            host: HOST.into(),
            owner: "up".into(),
            name: "app".into(),
        }),
        default_branch: None,
        web_url: format!("https://{HOST}/acme/app"),
        https_clone_url: format!("https://me:hunter2pass@{HOST}/acme/app.git"),
        ssh_clone_url: None,
        updated_at: 1_700_000_000,
    }
}

fn user(login: &str) -> HostedUser {
    HostedUser {
        login: login.into(),
        name: None,
        avatar_url: None,
    }
}

fn pr() -> HostedPullRequest {
    HostedPullRequest {
        number: 3,
        title: "T".into(),
        body: "b ?key=visible-in-body".into(),
        state: HostedPrState::Merged,
        draft: false,
        author: HostedUser {
            login: "ann".into(),
            name: Some("Ann".into()),
            avatar_url: Some(format!("https://u:pw-secret-1@{HOST}/a.png")),
        },
        web_url: format!("https://{HOST}/acme/app/pull/3"),
        head: HostedPrSide {
            ref_name: "h".into(),
            sha: "a".repeat(40),
            repo: None,
            clone_url: None,
        },
        base: HostedPrSide {
            ref_name: "main".into(),
            sha: "b".repeat(40),
            repo: Some(id()),
            clone_url: Some(format!("https://{HOST}/acme/app.git")),
        },
        checkout_ref: None,
        labels: vec!["x".into()],
        assignees: vec![user("bob")],
        reviewers: Vec::new(),
        review_state: HostedReviewState::Approved,
        mergeable: Some(false),
        created_at: 1,
        updated_at: 2,
        merged_at: Some(3),
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap()
}

fn keys(v: &Value) -> Vec<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

// --- redactedText -----------------------------------------------------------------------------

#[test]
fn redacted_text_removes_url_credentials_and_registered_secrets() {
    assert!(!dto::redacted_text("https://me:hunter2pass@h/x").contains("hunter2pass"));
    let t = Secret::new("fake-registered-token-77");
    assert_eq!(
        dto::redacted_text(&format!("see {} here", t.expose())),
        "see [REDACTED] here"
    );
    assert_eq!(dto::redacted_text("plain text"), "plain text");
}

// --- records ----------------------------------------------------------------------------------

#[test]
fn user_omits_absent_optional_fields() {
    let bare = to_json(&dto::user(&user("a")));
    assert_eq!(bare, json!({ "login": "a" }));
    assert_eq!(keys(&bare), ["login"]);
    let full = HostedUser {
        login: "a".into(),
        name: Some("N".into()),
        avatar_url: Some("https://h/a".into()),
    };
    assert_eq!(
        to_json(&dto::user(&full)),
        json!({ "login": "a", "name": "N", "avatarUrl": "https://h/a" })
    );
}

#[test]
fn repo_maps_parents_and_redacts_clone_urls() {
    let d = to_json(&dto::repo(&repo()));
    assert_eq!(
        d["parent"],
        json!({ "host": HOST, "owner": "up", "name": "app" })
    );
    assert_eq!(d["defaultBranch"], Value::Null);
    assert_eq!(d["sshCloneUrl"], Value::Null);
    assert!(!d.to_string().contains("hunter2pass"));
    assert_eq!(
        d["httpsCloneUrl"],
        json!(format!("https://[REDACTED]@{HOST}/acme/app.git"))
    );
    let other = HostedRepo {
        parent: None,
        ssh_clone_url: Some("git@h:a/b.git".into()),
        ..repo()
    };
    assert_matches(
        &to_json(&dto::repo(&other)),
        &json!({ "parent": null, "sshCloneUrl": "git@h:a/b.git" }),
    );
}

#[test]
fn pull_request_maps_every_field_and_keeps_the_body_verbatim() {
    let d = to_json(&dto::pull_request(&pr()));
    assert_matches(
        &d,
        &json!({
            "number": 3,
            "state": "merged",
            "mergeable": false,
            "mergedAt": 3,
            "head": { "repo": null, "cloneUrl": null },
            "base": { "repo": { "host": HOST, "owner": "acme", "name": "app" } },
            "labels": ["x"],
            "assignees": [{ "login": "bob" }],
        }),
    );
    assert_eq!(d["body"], json!("b ?key=visible-in-body"));
    assert!(d.get("checkoutRef").is_none());
    assert!(!d.to_string().contains("pw-secret-1"));
    let with_ref = HostedPullRequest {
        checkout_ref: Some("refs/pull/3/head".into()),
        ..pr()
    };
    assert_eq!(
        dto::pull_request(&with_ref).checkout_ref.as_deref(),
        Some("refs/pull/3/head")
    );
    // TS also checks that arrays are copies, never aliases: Rust ownership makes every DTO an
    // owned copy by construction.
}

#[test]
fn every_pull_request_issue_repo_and_ci_status_dto_satisfies_its_result_schema() {
    let pull = PullRequestResult {
        pull_request: dto::pull_request(&pr()),
    };
    let back: HostingPullGetResult = serde_json::from_value(to_json(&pull)).unwrap();
    assert_eq!(back, pull);
    let issue = HostedIssue {
        number: 1,
        key: "#1".into(),
        title: "t".into(),
        body: String::new(),
        state: HostedIssueState::Open,
        author: user("a"),
        web_url: "https://h/1".into(),
        labels: Vec::new(),
        assignees: Vec::new(),
        created_at: 1,
        updated_at: 2,
    };
    let issue = IssueResult {
        issue: dto::issue(&issue),
    };
    let back: IssueResult = serde_json::from_value(to_json(&issue)).unwrap();
    assert_eq!(back, issue);
    let r = RepoResult {
        repo: dto::repo(&repo()),
    };
    let back: RepoResult = serde_json::from_value(to_json(&r)).unwrap();
    assert_eq!(back, r);
    let _: HostedIssueDto = back_of(&dto::issue(&HostedIssue {
        number: 2,
        key: "#2".into(),
        title: "t".into(),
        body: String::new(),
        state: HostedIssueState::Closed,
        author: user("a"),
        web_url: "https://h/2".into(),
        labels: Vec::new(),
        assignees: Vec::new(),
        created_at: 1,
        updated_at: 2,
    }));
    let _: HostedRepoDto = back_of(&dto::repo(&repo()));
}

/// Through the wire JSON codec of an envelope and back (the typed result decodes again).
fn back_of<T>(v: &T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned + Clone + Send + Sync + PartialEq + 'static,
    T: std::fmt::Debug,
{
    let frame = Envelope::Response {
        id: "1".into(),
        result: Payload::value(v.clone()),
    };
    let text = envelope_to_json(&frame).unwrap();
    let Envelope::Response { result, .. } = envelope_from_json(&text).unwrap() else {
        panic!("a response");
    };
    let back: T = decode_payload(result).unwrap();
    assert_eq!(&back, v);
    back
}

#[test]
fn ci_status_maps_checks_and_omits_an_absent_description() {
    let s = HostedCiStatus {
        sha: "a".into(),
        state: HostedCiState::Pending,
        checks: vec![
            HostedCiCheck {
                name: "x".into(),
                state: HostedCiState::Pending,
                url: None,
                description: None,
            },
            HostedCiCheck {
                name: "y".into(),
                state: HostedCiState::Error,
                url: Some("https://ci/y".into()),
                description: Some("boom".into()),
            },
        ],
        url: None,
    };
    let d = to_json(&dto::ci_status(&s));
    assert_eq!(
        d["checks"][0],
        json!({ "name": "x", "state": "pending", "url": null })
    );
    assert_eq!(
        d["checks"][1],
        json!({ "name": "y", "state": "error", "url": "https://ci/y", "description": "boom" })
    );
    assert_eq!(d["url"], Value::Null);
}

fn account() -> HostingAccount {
    HostingAccount {
        id: "x".into(),
        provider_id: "p".into(),
        host: HOST.into(),
        base_url: Some("https://ghe.example/api/v3".into()),
        login: "ann".into(),
        display_name: Some("Ann".into()),
        avatar_url: Some("https://h/a".into()),
        auth: AccountAuth::Oauth,
        scopes: vec!["repo".into()],
        owners: vec!["o".into()],
        is_default: false,
        added_at: 5,
    }
}

#[test]
fn account_maps_and_drops_nothing_but_adds_no_token_field() {
    let a = account();
    assert_eq!(to_json(&dto::account(&a)), to_json(&a));
    let bare = HostingAccount {
        base_url: None,
        display_name: None,
        avatar_url: None,
        ..account()
    };
    let k = keys(&to_json(&dto::account(&bare)));
    for absent in ["baseUrl", "displayName", "avatarUrl"] {
        assert!(!k.contains(&absent.to_owned()), "{absent}");
    }
}

#[test]
fn flow_info_maps_both_kinds_and_redacts_urls() {
    let pkce = OAuthFlowInfo::Pkce {
        flow_id: "f".into(),
        provider_id: "p".into(),
        host: HOST.into(),
        authorize_url: format!(
            "https://{HOST}/authorize?client_id=c&access_token=leakme-token-1&state=s"
        ),
        expires_at: 9,
    };
    let d = to_json(&dto::flow_info(&pkce));
    assert_eq!(d["kind"], json!("pkce"));
    assert!(!d.to_string().contains("leakme-token-1"));
    let device = OAuthFlowInfo::Device {
        flow_id: "f".into(),
        provider_id: "p".into(),
        host: HOST.into(),
        user_code: "WDJB-MJHT".into(),
        verification_uri: "https://h/device".into(),
        verification_uri_complete: None,
        expires_at: 9,
    };
    let d = to_json(&dto::flow_info(&device));
    assert_eq!(d, to_json(&device));
    assert!(!keys(&d).contains(&"verificationUriComplete".to_owned()));
    let OAuthFlowInfo::Device {
        flow_id,
        provider_id,
        host,
        user_code,
        verification_uri,
        expires_at,
        ..
    } = device
    else {
        unreachable!()
    };
    let complete = OAuthFlowInfo::Device {
        flow_id,
        provider_id,
        host,
        user_code,
        verification_uri,
        verification_uri_complete: Some("https://h/device?c=1".into()),
        expires_at,
    };
    assert_matches(
        &to_json(&dto::flow_info(&complete)),
        &json!({ "verificationUriComplete": "https://h/device?c=1" }),
    );
}

struct NoToken;

impl TokenSource for NoToken {
    fn token<'a>(&'a self, _o: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(None)))
    }
}

#[test]
fn hosted_remote_maps_the_account_to_its_id() {
    let world = FakeHostingWorld::new(HOST);
    let provider = fake_connection(
        &world,
        "p",
        ProviderContext {
            http: Arc::new(FakeHttpClient::new()),
            clock: Arc::new(FakeClock::new()),
            host: HOST.into(),
            base_url: None,
            token: Arc::new(NoToken),
        },
    );
    let base = HostedRemote {
        remote: "origin".into(),
        url: format!("https://me:hunter2pass@{HOST}/acme/app.git"),
        provider_id: "p".into(),
        repo: id(),
        account: None,
        provider,
    };
    assert_matches(
        &to_json(&dto::hosted_remote(&base)),
        &json!({ "accountId": null }),
    );
    let with = HostedRemote {
        account: Some(HostingAccount {
            id: "acct".into(),
            ..account()
        }),
        ..base
    };
    let d = dto::hosted_remote(&with);
    assert_eq!(d.account_id.as_deref(), Some("acct"));
    assert!(!d.url.contains("hunter2pass"));
}

#[test]
fn tracker_config_maps_all_three_kinds() {
    assert_eq!(
        to_json(&dto::tracker_config(&IssueTrackerConfig::None)),
        json!({ "kind": "none" })
    );
    assert_eq!(
        to_json(&dto::tracker_config(&IssueTrackerConfig::Remote {
            remote: None
        })),
        json!({ "kind": "remote" })
    );
    assert_eq!(
        to_json(&dto::tracker_config(&IssueTrackerConfig::Remote {
            remote: Some("up".into())
        })),
        json!({ "kind": "remote", "remote": "up" })
    );
    let repo_cfg = IssueTrackerConfig::Repository {
        provider_id: "p".into(),
        host: HOST.into(),
        owner: "o".into(),
        name: "n".into(),
    };
    assert_eq!(
        to_json(&dto::tracker_config(&repo_cfg)),
        json!({ "kind": "repository", "providerId": "p", "host": HOST, "owner": "o", "name": "n" })
    );
}

#[test]
fn provider_copies_the_host_list() {
    let hosts = vec!["a".to_owned()];
    let d = dto::provider("x", "X", &hosts, false);
    assert_eq!(
        to_json(&d),
        json!({ "id": "x", "displayName": "X", "defaultHosts": ["a"], "oauth": false })
    );
}

// --- decorations ------------------------------------------------------------------------------

fn snapshot() -> PrDecorationSnapshot {
    PrDecorationSnapshot {
        provider_id: "p".into(),
        partial: true,
        entries: vec![PrBranchEntry {
            remote: "origin".into(),
            branch: "h".into(),
            pull_request: pr(),
        }],
        ci: BTreeMap::new(),
        issue_links: BTreeMap::new(),
    }
}

fn no_ci(sha: &str) -> HostedCiStatus {
    HostedCiStatus {
        sha: sha.into(),
        state: HostedCiState::None,
        checks: Vec::new(),
        url: None,
    }
}

#[test]
fn decorations_map_entries_ci_and_issue_links() {
    let mut s = snapshot();
    s.ci.insert(
        "abc".into(),
        HostedCiStatus {
            sha: "abc".into(),
            state: HostedCiState::Success,
            checks: Vec::new(),
            url: None,
        },
    );
    s.issue_links.insert(
        "fix/1".into(),
        IssueLink {
            provider_id: "p".into(),
            host: HOST.into(),
            owner: "o".into(),
            name: "n".into(),
            number: 1,
            key: "#1".into(),
            title: "t".into(),
            web_url: "https://h/1".into(),
        },
    );
    let d = dto::decorations(&s);
    assert!(d.partial);
    assert_matches(
        &to_json(&d.entries[0]),
        &json!({ "remote": "origin", "branch": "h", "pullRequest": { "number": 3 } }),
    );
    assert_eq!(d.ci["abc"].state, HostedCiState::Success);
    assert_eq!(d.issue_links["fix/1"].key, "#1");
}

#[test]
fn keeps_provider_supplied_keys_such_as_proto_as_plain_keys() {
    let mut s = snapshot();
    s.ci.insert("__proto__".into(), no_ci("x"));
    s.ci.insert("constructor".into(), no_ci("y"));
    // A key that starts with `$` is escaped on the wire and comes back unchanged (Rust
    // addition: the TS JSON codec escapes such keys in every object).
    s.ci.insert("$bin".into(), no_ci("z"));
    let d = dto::decorations(&s);
    let names: Vec<&String> = d.ci.keys().collect();
    assert_eq!(names, ["$bin", "__proto__", "constructor"]);
    let wire = to_json(&d);
    assert!(wire["ci"].get("$$bin").is_some());
    assert_eq!(back_of(&d), d);
}

// --- checkout and branch results --------------------------------------------------------------

fn checkout_result() -> PullRequestCheckoutResult {
    PullRequestCheckoutResult {
        pull_request: pr(),
        branch: "b".into(),
        remote: "origin".into(),
        added_remote: false,
        reused_branch: true,
        tracking: true,
        start_point: "origin/b".into(),
        worktree_path: None,
        journal_entry_ids: vec!["j".into()],
    }
}

#[test]
fn checkout_omits_the_worktree_path_when_there_is_none() {
    let d = to_json(&dto::checkout(&checkout_result()));
    assert!(d.get("worktreePath").is_none());
    assert_eq!(d["journalEntryIds"], json!(["j"]));
    let with = PullRequestCheckoutResult {
        worktree_path: Some("/w".into()),
        ..checkout_result()
    };
    assert_eq!(dto::checkout(&with).worktree_path.as_deref(), Some("/w"));
}

#[test]
fn branch_created_reports_the_op_id_and_when_journaled_the_entry_id() {
    let created = |journal: Option<&str>| CommandResult {
        op_id: "o1".to_owned(),
        value: gitaverse_application::BranchCreateResult {
            ref_name: "refs/heads/b".into(),
            oid: "1".repeat(40),
            previous: None,
            upstream: None,
        },
        warnings: Vec::new(),
        journal_entry_id: journal.map(str::to_owned),
    };
    let plain = BranchFromIssueResult {
        branch: "b".into(),
        created: BranchFromIssueCreated::Created(created(None)),
        linked: true,
    };
    assert_eq!(
        to_json(&dto::branch_created(&plain)),
        json!({ "opId": "o1" })
    );
    let journaled = BranchFromIssueResult {
        branch: "b".into(),
        created: BranchFromIssueCreated::Created(created(Some("je"))),
        linked: false,
    };
    assert_eq!(
        to_json(&dto::branch_created(&journaled)),
        json!({ "opId": "o1", "journalEntryId": "je" })
    );
}

// --- diff -------------------------------------------------------------------------------------

#[test]
fn diff_passes_short_diffs_through_unchanged() {
    for t in ["", "a\r\nb", "ünï 🚀\n"] {
        let d = dto::diff(t);
        assert_eq!(d.diff, t);
        assert!(!d.truncated);
    }
}

#[test]
fn diff_cuts_at_the_limit_flags_it_and_never_splits_a_surrogate_pair() {
    let cut = |t: &str, max: usize| {
        let d = dto::diff_with_limit(t, max);
        (d.diff, d.truncated)
    };
    assert_eq!(cut("abcdef", 3), ("abc".to_owned(), true));
    assert_eq!(cut("abc", 3), ("abc".to_owned(), false));
    // 'a' + a pair: a cut after the high surrogate drops it.
    assert_eq!(cut("a🚀b", 2), ("a".to_owned(), true));
    assert_eq!(cut("a🚀b", 3), ("a🚀".to_owned(), true));
    assert_eq!(
        dto::diff(&"x".repeat(MAX_DIFF_CHARS + 1)).diff.len(),
        MAX_DIFF_CHARS
    );
}
