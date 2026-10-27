//! Port of `src/dto.test.ts`: DTO mappers: shapes, optional fields, redaction, JSON safety.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test assertions"
)]

use std::collections::BTreeMap;

use gitaverse_api::JsonValue;
use gitaverse_api_remote::dto::{self, ProgressBase, redacted_json, redacted_text, to_json};
use gitaverse_api_remote::{
    CommitAndPushStatus, CredentialRequestDto, NetworkProgressPayload, StepOutcomeDto,
};
use gitaverse_application::{
    CommandResult, CompositeResult, CompositeStatus, CompositeStepOutcome, CredentialRequestEvent,
    GitProxyConfig, PreviousUrl, PullResult, PullStatus, PullStrategyKind, PushForce, PushParams,
    RecordedMessage, RemoteRemoveResult, RemoteSetUrlResult, RemovedRef, Warning, WarningDetail,
};
use gitaverse_domain::Oid;
use gitaverse_kernel::{AppError, ErrorCode, Message};
use gitaverse_ports::{
    AskpassKind, AutostashOutcome, LeaseExpect, ProgressEvent, ProgressMessage, ProgressPhase,
    ProgressSource, ProgressUpdate, ProxySettings, PushRefStatus, PushRefUpdate, PushRejection,
    RefChange, RefChangeKind, Remote,
};
use serde_json::{Value, json};

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap()
}

fn remote() -> Remote {
    Remote {
        name: "o".into(),
        fetch_url: Some("https://h/r".into()),
        push_urls: vec!["https://h/p".into()],
        fetch_refspecs: vec!["+refs/heads/*:refs/remotes/o/*".into()],
        credentials_in_url: false,
    }
}

fn remote_json() -> Value {
    json!({
        "name": "o",
        "fetchUrl": "https://h/r",
        "pushUrls": ["https://h/p"],
        "fetchRefspecs": ["+refs/heads/*:refs/remotes/o/*"],
        "credentialsInUrl": false,
    })
}

// --- toJson ----------------------------------------------------------------------------------

#[test]
fn maps_the_non_json_values() {
    // The representable half (TS `undefined`, functions and symbols cannot occur in Rust).
    assert_eq!(
        to_json(&JsonValue::Number(f64::NAN)),
        JsonValue::String("NaN".into())
    );
    assert_eq!(
        to_json(&JsonValue::Number(f64::INFINITY)),
        JsonValue::String("Infinity".into())
    );
    let zero = to_json(&JsonValue::Number(-0.0));
    assert_eq!(zero, JsonValue::Number(0.0));
    assert!(matches!(zero, JsonValue::Number(n) if n.is_sign_positive()));
    assert_eq!(
        to_json(&JsonValue::BigInt("10".into())),
        JsonValue::String("10".into())
    );
    assert_eq!(
        to_json(&JsonValue::Array(vec![
            JsonValue::Number(1.0),
            JsonValue::Null,
            JsonValue::Number(3.0)
        ])),
        JsonValue::Array(vec![
            JsonValue::Number(1.0),
            JsonValue::Null,
            JsonValue::Number(3.0)
        ])
    );
}

#[test]
fn cuts_off_very_deep_structures_instead_of_overflowing_the_stack() {
    let mut v = JsonValue::String("leaf".into());
    for _ in 0..100 {
        v = JsonValue::object([("v", v)]);
    }
    let text = serde_json::to_string(&to_json(&v)).unwrap();
    assert!(text.contains("[Truncated]"));
}

// --- redaction -------------------------------------------------------------------------------

#[test]
fn masks_url_credentials_authorization_headers_and_query_tokens() {
    let t = redacted_text(
        "GET https://me:pw12345678@h.test/x?access_token=abcdef123 Authorization: Bearer tok123456789",
    );
    assert!(!t.contains("pw12345678"));
    assert!(!t.contains("abcdef123"));
    assert!(!t.contains("tok123456789"));
}

#[test]
fn redacted_json_masks_secret_looking_keys() {
    let v = JsonValue::object([
        ("password", JsonValue::String("hunter2hunter2".into())),
        ("ok", JsonValue::Number(1.0)),
    ]);
    let text = serde_json::to_string(&redacted_json(&v)).unwrap();
    assert!(!text.contains("hunter2hunter2"));
    assert!(text.contains("\"ok\":1"));
}

// --- mappers produce schema-valid payloads ---------------------------------------------------

#[test]
fn remote_and_removal_results() {
    let mut no_url = remote();
    no_url.fetch_url = None;
    let mut expected = remote_json();
    expected["fetchUrl"] = Value::Null;
    assert_eq!(to_value(&dto::remote(&no_url)), expected);
    let removed = dto::remote_remove_result(&RemoteRemoveResult {
        remote: remote(),
        url: None,
        push_url: None,
        no_tags: true,
        refs: vec![RemovedRef {
            ref_name: "refs/remotes/o/m".into(),
            oid: "a".repeat(40),
        }],
        upstreams: Vec::new(),
    });
    assert_eq!(
        to_value(&removed),
        json!({
            "remote": remote_json(),
            "url": null,
            "noTags": true,
            "refs": [{ "ref": "refs/remotes/o/m", "oid": "a".repeat(40) }],
            "upstreams": [],
        })
    );
    assert!(to_value(&removed).get("pushUrl").is_none());
    let with_push = dto::remote_remove_result(&RemoteRemoveResult {
        remote: remote(),
        url: Some("u".into()),
        push_url: Some("pu".into()),
        no_tags: false,
        refs: Vec::new(),
        upstreams: Vec::new(),
    });
    assert_eq!(with_push.push_url.as_deref(), Some("pu"));
}

#[test]
fn set_url_distinguishes_no_previous_url_null_from_not_recorded_absent() {
    let unset = dto::set_url_result(&RemoteSetUrlResult {
        remote: remote(),
        previous: PreviousUrl::Unset,
    });
    assert_eq!(to_value(&unset)["previous"], Value::Null);
    let unrecorded = dto::set_url_result(&RemoteSetUrlResult {
        remote: remote(),
        previous: PreviousUrl::Unrecorded,
    });
    assert!(to_value(&unrecorded).get("previous").is_none());
    let url = dto::set_url_result(&RemoteSetUrlResult {
        remote: remote(),
        previous: PreviousUrl::Url("https://h/old".into()),
    });
    assert_eq!(to_value(&url)["previous"], json!("https://h/old"));
}

#[test]
fn push_updates_keep_rejection_and_reason_only_when_present() {
    let base = PushRefUpdate {
        src: Some("refs/heads/m".into()),
        dst: "refs/heads/m".into(),
        status: PushRefStatus::FastForward,
        summary: "a..b".into(),
        rejection: None,
        reason: None,
    };
    assert_eq!(
        to_value(&dto::push_update(&base)),
        json!({ "src": "refs/heads/m", "dst": "refs/heads/m", "status": "fastForward", "summary": "a..b" })
    );
    let rejected = dto::push_update(&PushRefUpdate {
        status: PushRefStatus::Rejected,
        rejection: Some(PushRejection::StaleInfo),
        reason: Some("stale info".into()),
        ..base.clone()
    });
    assert_eq!(to_value(&rejected)["rejection"], json!("staleInfo"));
    assert_eq!(to_value(&rejected)["reason"], json!("stale info"));
    let hook = dto::push_update(&PushRefUpdate {
        reason: Some("hook said https://u:pw00000000@h/x".into()),
        ..base
    });
    assert!(!hook.reason.unwrap().contains("pw00000000"));
}

#[test]
fn pull_values_keep_the_autostash_outcome_only_when_present() {
    let base = PullResult {
        branch: "b".into(),
        upstream: "u".into(),
        strategy: PullStrategyKind::Merge,
        status: PullStatus::Merged,
        before: oid('a'),
        after: oid('b'),
        fetched: vec![RefChange {
            ref_name: "r".into(),
            kind: RefChangeKind::Created,
            from: None,
            to: Some(oid('b')),
        }],
        conflicts: 0,
        autostash: None,
    };
    assert!(to_value(&dto::pull_value(&base)).get("autostash").is_none());
    let applied = dto::pull_value(&PullResult {
        autostash: Some(AutostashOutcome::Applied),
        ..base
    });
    assert_eq!(to_value(&applied)["autostash"], json!("applied"));
    assert_eq!(
        to_value(&applied)["fetched"],
        json!([{ "ref": "r", "kind": "created", "from": null, "to": "b".repeat(40) }])
    );
}

#[test]
fn push_plan_keeps_a_null_lease_expectation() {
    let plan = PushParams {
        remote: "o".into(),
        branch: "b".into(),
        remote_branch: "b".into(),
        force: PushForce::Lease,
        expect: LeaseExpect::Absent,
        set_upstream: false,
        follow_tags: false,
        no_verify: false,
    };
    assert_eq!(to_value(&dto::push_plan(&plan))["expect"], Value::Null);
    let tracking = dto::push_plan(&PushParams {
        expect: LeaseExpect::TrackingRef,
        ..plan
    });
    assert!(to_value(&tracking).get("expect").is_none());
    assert_eq!(to_value(&tracking)["force"], json!("lease"));
}

#[test]
fn credential_requests_keep_only_the_declared_fields_and_redact_text() {
    let e = dto::credential_request(&CredentialRequestEvent {
        request_id: "c1".into(),
        kind: AskpassKind::Password,
        prompt: "Password for https://me:abcdefghij@h/".into(),
        url: None,
        host: None,
        username: None,
        key_path: None,
        operation: "push".into(),
        repo_id: None,
        expires_at: 5,
    });
    let text = serde_json::to_string(&e).unwrap();
    let parsed: CredentialRequestDto = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed, e);
    assert!(!text.contains("abcdefghij"));
    assert!(to_value(&e).get("repoId").is_none());
    assert_eq!(
        to_value(&e).as_object().unwrap().keys().len(),
        5,
        "requestId, kind, prompt, operation, expiresAt"
    );
}

#[test]
fn progress_events_meters_and_messages() {
    let meter = ProgressEvent::Progress(ProgressUpdate {
        source: ProgressSource::Remote,
        phase: ProgressPhase::Receiving,
        title: "Receiving".into(),
        current: 1,
        total: None,
        percent: None,
        bytes: Some(10),
        bytes_per_second: None,
        done: false,
    });
    let p = dto::progress_event(
        &ProgressBase {
            op_id: "o".into(),
            operation: "fetch".into(),
            repo_id: Some("R".into()),
        },
        &meter,
    );
    let text = serde_json::to_string(&p).unwrap();
    assert_eq!(
        text,
        r#"{"kind":"progress","opId":"o","operation":"fetch","repoId":"R","source":"remote","phase":"receiving","title":"Receiving","current":1,"total":null,"percent":null,"bytes":10,"bytesPerSecond":null,"done":false}"#
    );
    assert_eq!(
        serde_json::from_str::<NetworkProgressPayload>(&text).unwrap(),
        p
    );
    let q = dto::progress_event(
        &ProgressBase {
            op_id: "o".into(),
            operation: "clone".into(),
            repo_id: None,
        },
        &ProgressEvent::Message(ProgressMessage {
            source: ProgressSource::Remote,
            text: "x".repeat(200_000),
        }),
    );
    let NetworkProgressPayload::Message(m) = &q else {
        panic!("expected a message");
    };
    assert_eq!(m.text.len(), 100_000);
    assert!(to_value(&q).get("repoId").is_none());
    assert_eq!(to_value(&q)["kind"], json!("message"));
}

#[test]
fn commit_and_push_values_map_ok_failed_and_skipped_steps() {
    let commit = CommandResult {
        op_id: "c".to_owned(),
        value: json!({ "oid": "x" }),
        warnings: vec![Warning::new("w", RecordedMessage::new("k", "f"))],
        journal_entry_id: Some("j".to_owned()),
    };
    let v = dto::commit_and_push_value(&CompositeResult {
        status: CompositeStatus::Partial,
        steps: vec![
            CompositeStepOutcome::Ok {
                name: "commit".into(),
                value: serde_json::to_value(&commit).unwrap(),
            },
            CompositeStepOutcome::Failed {
                name: "push".into(),
                error: AppError::new(ErrorCode::AuthFailed, Message::new("k", "no")),
            },
            CompositeStepOutcome::Skipped {
                name: "after".into(),
            },
        ],
    });
    assert_eq!(v.status, CommitAndPushStatus::Partial);
    assert!(matches!(
        &v.steps[0],
        StepOutcomeDto::Ok { value, .. } if value.journal_entry_id.as_deref() == Some("j")
    ));
    assert!(matches!(
        &v.steps[1],
        StepOutcomeDto::Failed { error, .. } if error.code == ErrorCode::AuthFailed
    ));
    assert!(matches!(&v.steps[2], StepOutcomeDto::Skipped { .. }));
    let json = to_value(&v);
    assert_eq!(json["status"], json!("partial"));
    assert_eq!(json["steps"][0]["value"]["value"], json!({ "oid": "x" }));
    assert_eq!(
        json["steps"][2],
        json!({ "name": "after", "status": "skipped" })
    );
    // The TS key order: name, status, then value or error.
    let text = serde_json::to_string(&v).unwrap();
    assert!(text.contains(r#"{"name":"commit","status":"ok","value":{"opId":"c""#));
    assert_eq!(
        serde_json::from_str::<gitaverse_api_remote::CommitAndPushDto>(&text).unwrap(),
        v
    );
}

#[test]
fn proxy_settings_and_git_proxy_config_redact_credentials() {
    assert!(dto::proxy_settings(None).is_none());
    assert_eq!(
        to_value(&dto::proxy_settings(Some(&ProxySettings::default()))),
        json!({})
    );
    let s = dto::proxy_settings(Some(&ProxySettings {
        url: Some("http://u:proxypw1234@p:3128".into()),
        ..ProxySettings::default()
    }));
    assert!(!serde_json::to_string(&s).unwrap().contains("proxypw1234"));
    let c = dto::git_proxy_config(&GitProxyConfig {
        proxy: Some("http://u:proxypw1234@p:3128".into()),
        ca_info: None,
    });
    assert!(!serde_json::to_string(&c).unwrap().contains("proxypw1234"));
}

#[test]
fn warnings_keep_details_and_params() {
    let mut message = RecordedMessage::new("k", "f");
    message.params = Some(serde_json::Map::from_iter([("a".to_owned(), json!(1))]));
    let w = Warning {
        code: "w".into(),
        message,
        details: Some(BTreeMap::from([(
            "b".to_owned(),
            WarningDetail::Bool(true),
        )])),
    };
    assert_eq!(
        to_value(&dto::warning(&w)),
        json!({
            "code": "w",
            "message": { "key": "k", "fallback": "f", "params": { "a": 1 } },
            "details": { "b": true },
        })
    );
}

#[test]
fn warnings_redact_url_credentials_in_params_and_details() {
    let mut message = RecordedMessage::new("k", "f");
    message.params = Some(serde_json::Map::from_iter([
        ("url".to_owned(), json!("https://me:pwwarn1234@h.test/r")),
        ("n".to_owned(), json!(2)),
    ]));
    let w = dto::warning(&Warning {
        code: "w".into(),
        message,
        details: Some(BTreeMap::from([
            (
                "remote".to_owned(),
                WarningDetail::Text("https://me:pwwarn1234@h.test/r".into()),
            ),
            ("ok".to_owned(), WarningDetail::Bool(true)),
        ])),
    });
    assert!(!serde_json::to_string(&w).unwrap().contains("pwwarn1234"));
    assert_eq!(w.message.params.as_ref().unwrap()["n"], json!(2));
    assert_eq!(w.details.as_ref().unwrap()["ok"], json!(true));
}

#[test]
fn warning_params_and_details_escape_dollar_keys_at_every_depth() {
    // TS escapes `$` keys in every object of an envelope, nested values included.
    let nested = || -> BTreeMap<String, Value> {
        [("$a".to_owned(), json!({ "$b": [{ "$c": 1 }] }))]
            .into_iter()
            .collect()
    };
    let warning = gitaverse_api_remote::WarningDto {
        code: "c".into(),
        message: gitaverse_api_remote::WarningMessageDto {
            key: "k".into(),
            fallback: "f".into(),
            params: Some(nested()),
        },
        details: Some(nested()),
    };
    let wire_form = gitaverse_api::wire::to_wire(&warning).unwrap();
    let escaped = json!({ "$$a": { "$$b": [{ "$$c": 1 }] } });
    assert_eq!(wire_form["message"]["params"], escaped);
    assert_eq!(wire_form["details"], escaped);
    assert_eq!(
        gitaverse_api::wire::from_wire::<gitaverse_api_remote::WarningDto>(wire_form).unwrap(),
        warning
    );
}
