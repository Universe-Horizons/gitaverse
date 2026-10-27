//! Port of `src/schemas.test.ts`: wire schema validation: shapes, limits, injection-prone
//! syntax, strictness, unicode. A TS `schema.safeParse(v).success` is `decode_params` of the
//! JSON value (serde structure, then `Validate`), as the server does.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::unnecessary_wraps,
    reason = "test assertions"
)]

use gitaverse_api::{Method, Payload, decode_params};
use gitaverse_api_remote::{REMOTE_EVENT_NAMES, REMOTE_METHOD_NAMES, has_control, methods as m};
use serde_json::{Value, json};

const REPO_ID: &str = "r-1";

fn valid<M: Method>(v: &Value) -> bool {
    decode_params::<M::Params>(Payload::Json(v.clone())).is_ok()
}

/// `{ repoId, ...extra }`.
fn with_repo(extra: &Value) -> Value {
    let mut v = json!({ "repoId": REPO_ID });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
    v
}

/// One decoder per method of the group, in TS order.
type Decoder = fn(&Value) -> bool;

fn decoders() -> Vec<(&'static str, Decoder)> {
    vec![
        (m::RemoteList::NAME, valid::<m::RemoteList>),
        (m::RemoteAdd::NAME, valid::<m::RemoteAdd>),
        (m::RemoteRemove::NAME, valid::<m::RemoteRemove>),
        (m::RemoteRename::NAME, valid::<m::RemoteRename>),
        (m::RemoteSetUrl::NAME, valid::<m::RemoteSetUrl>),
        (m::RemoteRefs::NAME, valid::<m::RemoteRefs>),
        (m::FetchRun::NAME, valid::<m::FetchRun>),
        (m::AutoFetchConfigure::NAME, valid::<m::AutoFetchConfigure>),
        (m::AutoFetchStatus::NAME, valid::<m::AutoFetchStatus>),
        (m::AutoFetchPause::NAME, valid::<m::AutoFetchPause>),
        (m::AutoFetchResume::NAME, valid::<m::AutoFetchResume>),
        (m::PullRun::NAME, valid::<m::PullRun>),
        (m::PushRun::NAME, valid::<m::PushRun>),
        (m::PushPreview::NAME, valid::<m::PushPreview>),
        (m::PushTags::NAME, valid::<m::PushTags>),
        (m::PushDeleteRefs::NAME, valid::<m::PushDeleteRefs>),
        (m::PushCommitAndPush::NAME, valid::<m::PushCommitAndPush>),
        (m::CloneRun::NAME, valid::<m::CloneRun>),
        (m::CredentialRespond::NAME, valid::<m::CredentialRespond>),
        (m::CredentialPending::NAME, valid::<m::CredentialPending>),
        (
            m::CredentialRemembered::NAME,
            valid::<m::CredentialRemembered>,
        ),
        (
            m::CredentialForgetSession::NAME,
            valid::<m::CredentialForgetSession>,
        ),
        (
            m::CredentialForgetAll::NAME,
            valid::<m::CredentialForgetAll>,
        ),
        (m::ProxyGet::NAME, valid::<m::ProxyGet>),
        (m::ProxySet::NAME, valid::<m::ProxySet>),
        (m::ProxyReadConfig::NAME, valid::<m::ProxyReadConfig>),
        (m::ProxyWriteConfig::NAME, valid::<m::ProxyWriteConfig>),
        (m::LfsStatus::NAME, valid::<m::LfsStatus>),
        (m::LfsTrack::NAME, valid::<m::LfsTrack>),
        (m::LfsUntrack::NAME, valid::<m::LfsUntrack>),
    ]
}

// --- hasControl ------------------------------------------------------------------------------

#[test]
fn has_control_each() {
    for (s, expected) in [
        ("", false),
        ("plain", false),
        ("ünïcödé 日本語 🎉", false),
        ("a\tb", true),
        ("a\nb", true),
        ("a\rb", true),
        ("a\0b", true),
        ("a\x7fb", true),
        ("a\x1fb", true),
        ("a b", false),
    ] {
        assert_eq!(has_control(s), expected, "{s:?}");
    }
}

// --- repository id ---------------------------------------------------------------------------

#[test]
fn repository_id_refuses_each() {
    for s in [String::new(), "x".repeat(4097)] {
        assert!(
            !valid::<m::RemoteList>(&json!({ "repoId": s })),
            "{}",
            s.len()
        );
    }
}

// --- names, URLs and paths -------------------------------------------------------------------

fn add(extra: &Value) -> bool {
    let mut v = with_repo(&json!({ "name": "origin", "url": "https://h.test/r.git" }));
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
    valid::<m::RemoteAdd>(&v)
}

#[test]
fn accepts_ordinary_and_unicode_remote_names_long_but_bounded() {
    assert!(add(&json!({ "name": "origin" })));
    assert!(add(&json!({ "name": "upstream-2" })));
    assert!(add(&json!({ "name": "dépôt-日本" })));
    assert!(add(&json!({ "name": "a".repeat(255) })));
    assert!(!add(&json!({ "name": "a".repeat(256) })));
    assert!(!add(&json!({ "name": "" })));
}

#[test]
fn refuses_the_remote_name_each() {
    for name in [
        "-o",
        "--upload-pack=x",
        "-",
        "a\nb",
        "a\0b",
        "tab\tname",
        "\x7f",
    ] {
        assert!(!add(&json!({ "name": name })), "{name:?}");
    }
}

#[test]
fn refuses_the_url_each() {
    for url in [
        "-u",
        "--config=core.sshCommand=evil",
        "https://h/\nx",
        "https://h/\0",
        "",
    ] {
        assert!(!add(&json!({ "url": url })), "{url:?}");
    }
}

#[test]
fn accepts_urls_of_every_transport_and_local_paths() {
    for url in [
        "https://h.test/o/r.git",
        "ssh://git@h.test/o/r.git",
        "git@h.test:o/r.git",
        "/srv/r.git",
        "C:\\r.git",
        "file:///r.git",
        "http://127.0.0.1:8080/r",
        "https://h.test/ü/日本.git",
    ] {
        assert!(add(&json!({ "url": url })), "{url}");
    }
    assert!(!add(
        &json!({ "url": format!("https://h.test/{}", "a".repeat(8192)) })
    ));
}

#[test]
fn refuses_branch_and_tag_names_that_are_options_or_hold_control_characters() {
    let push = |branch: &str| valid::<m::PushRun>(&with_repo(&json!({ "branch": branch })));
    assert!(push("feature/ü"));
    assert!(!push("-f"));
    assert!(!push("a\nb"));
    assert!(!push(""));
    assert!(!push(&"x".repeat(1025)));
}

#[test]
fn clone_destination_must_be_absolute_posix_or_windows_without_control_characters() {
    let clone =
        |dest: &str| valid::<m::CloneRun>(&json!({ "url": "https://h.test/r.git", "dest": dest }));
    assert!(clone("/work/r"));
    assert!(clone("C:\\work\\r"));
    assert!(clone("\\\\server\\share\\r"));
    assert!(!clone("work/r"));
    assert!(!clone("./r"));
    assert!(!clone("/work/\nr"));
    assert!(!clone("/work/\0r"));
    assert!(!clone(""));
}

// --- limits and strictness -------------------------------------------------------------------

#[test]
fn rejects_unknown_keys_in_every_parameter_schema() {
    for (name, decode) in decoders() {
        assert!(
            !decode(&json!({ "repoId": REPO_ID, "__proto__x": 1, "zzz": 1 })),
            "{name}"
        );
    }
}

#[test]
fn fetch_depth_is_a_positive_31_bit_integer() {
    let f = |depth: Value| valid::<m::FetchRun>(&with_repo(&json!({ "depth": depth })));
    assert!(f(json!(1)));
    assert!(f(json!(2_147_483_647)));
    for bad in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!(2_147_483_648_u64),
        json!({ "$num": "NaN" }),
        json!({ "$num": "Infinity" }),
        json!("3"),
    ] {
        assert!(!f(bad.clone()), "{bad}");
    }
}

#[test]
fn auto_fetch_interval_is_0_60_fractions_allowed() {
    let f = |v: Value| valid::<m::AutoFetchConfigure>(&with_repo(&json!({ "intervalMin": v })));
    for ok in [json!(0), json!(0.5), json!(5), json!(60)] {
        assert!(f(ok.clone()), "{ok}");
    }
    for bad in [
        json!(-0.1),
        json!(60.1),
        json!({ "$num": "NaN" }),
        json!("5"),
        Value::Null,
    ] {
        assert!(!f(bad.clone()), "{bad}");
    }
}

#[test]
fn fetch_remotes_all_or_a_non_empty_bounded_list() {
    let f = |remotes: Value| valid::<m::FetchRun>(&with_repo(&json!({ "remotes": remotes })));
    assert!(f(json!("all")));
    assert!(f(json!(["origin", "up"])));
    assert!(!f(json!([])));
    assert!(!f(json!("origin")));
    let many: Vec<String> = (0..1001).map(|i| format!("r{i}")).collect();
    assert!(!f(json!(many)));
}

#[test]
fn bounds_the_size_of_big_lists_huge_inputs_are_refused_not_processed() {
    let tags = |n: usize| -> Vec<String> { (0..n).map(|i| format!("v{i}")).collect() };
    assert!(valid::<m::PushTags>(&with_repo(
        &json!({ "tags": tags(100_000) })
    )));
    assert!(!valid::<m::PushTags>(&with_repo(
        &json!({ "tags": tags(100_001) })
    )));
    assert!(!valid::<m::LfsTrack>(&with_repo(
        &json!({ "patterns": tags(1001) })
    )));
    assert!(!valid::<m::CloneRun>(&json!({
        "url": "https://h/r",
        "dest": "/r",
        "sparsePaths": tags(10_001),
    })));
}

#[test]
fn push_options_force_is_lease_or_false_set_upstream_is_a_flag_or_a_target() {
    let p = |extra: Value| valid::<m::PushRun>(&with_repo(&extra));
    assert!(p(json!({ "force": "lease" })));
    assert!(p(json!({ "force": false })));
    assert!(!p(json!({ "force": true })));
    assert!(!p(json!({ "force": "yes" })));
    assert!(p(json!({ "setUpstream": true })));
    assert!(p(
        json!({ "setUpstream": { "remote": "origin", "branch": "f" } })
    ));
    assert!(!p(
        json!({ "setUpstream": { "remote": "-x", "branch": "f" } })
    ));
    assert!(!p(json!({ "setUpstream": { "remote": "origin" } })));
    // A zod object is never an array of positional members.
    assert!(!p(json!({ "setUpstream": ["origin", "f"] })));
    assert!(p(json!({ "expect": null })));
    assert!(p(json!({ "expect": "a".repeat(40) })));
    assert!(!p(json!({ "expect": "a\nb" })));
}

#[test]
fn clone_filter_the_two_named_filters_or_a_byte_limit() {
    let c = |filter: Value| {
        valid::<m::CloneRun>(&json!({ "url": "https://h/r", "dest": "/r", "filter": filter }))
    };
    assert!(c(json!("blob:none")));
    assert!(c(json!("tree:0")));
    assert!(c(json!({ "blobLimitBytes": 0 })));
    assert!(!c(json!({ "blobLimitBytes": -1 })));
    assert!(!c(json!({ "blobLimitBytes": 1.5 })));
    assert!(!c(json!("blob:limit=1m")));
    assert!(!c(json!([0])));
}

#[test]
fn commit_and_push_requires_a_message_and_bounds_co_authors() {
    let c = |commit: Value| valid::<m::PushCommitAndPush>(&with_repo(&json!({ "commit": commit })));
    assert!(c(json!({ "message": "m" })));
    assert!(c(json!({ "message": "ünï\r\n\r\nbody with CRLF" })));
    assert!(!c(json!({ "message": "" })));
    assert!(!c(json!({ "message": "a\0b" })));
    let many: Vec<Value> = (0..101)
        .map(|_| json!({ "name": "n", "email": "e@x" }))
        .collect();
    assert!(!c(json!({ "message": "m", "coAuthors": many })));
    assert!(!c(
        json!({ "message": "m", "coAuthors": [{ "name": "n", "email": "" }] })
    ));
}

#[test]
fn credential_answers_have_exactly_three_shapes() {
    let a = |answer: Option<Value>| {
        let mut v = json!({ "requestId": "cred-1" });
        if let Some(answer) = answer {
            v["answer"] = answer;
        }
        valid::<m::CredentialRespond>(&v)
    };
    assert!(a(Some(Value::Null)));
    assert!(a(Some(json!({ "accept": true }))));
    assert!(a(Some(
        json!({ "username": "u", "password": "p", "remember": "session" })
    )));
    assert!(!a(Some(json!({ "remember": "forever" }))));
    assert!(!a(Some(json!({ "accept": "yes" }))));
    assert!(!a(Some(json!({ "accept": true, "password": "x" }))));
    // Neither an object nor `null`: serde would read `[]` as credentials without members, or
    // as `()`, and `[true]` as `{ accept: true }`.
    assert!(!a(Some(json!([]))));
    assert!(!a(Some(json!([true]))));
    assert!(!a(Some(json!(["u", "p"]))));
    // TS `undefined`: the key is absent.
    assert!(!a(None));
}

#[test]
fn a_validation_failure_never_echoes_the_password_it_rejected() {
    let issues = decode_params::<<m::CredentialRespond as Method>::Params>(Payload::Json(json!({
        "requestId": "cred-1",
        "answer": { "password": "secret-value-".repeat(1000) },
    })))
    .unwrap_err();
    assert!(!issues.is_empty());
    assert!(
        !serde_json::to_string(&issues)
            .unwrap()
            .contains("secret-value-")
    );
}

#[test]
fn proxy_settings_are_strict_and_bounded() {
    let p = |settings: Value| valid::<m::ProxySet>(&json!({ "settings": settings }));
    assert!(p(Value::Null));
    assert!(p(json!({})));
    assert!(p(
        json!({ "url": "http://p:3128", "noProxy": "a,b", "caInfo": "/ca.pem" })
    ));
    assert!(!p(json!({ "url": "" })));
    assert!(!p(json!({ "verify": false })));
    assert!(!p(json!({ "url": "x".repeat(2049) })));
}

#[test]
fn remote_refs_repo_id_is_optional_patterns_are_bounded() {
    assert!(valid::<m::RemoteRefs>(&json!({ "remote": "https://h/r" })));
    let many: Vec<&str> = (0..1001).map(|_| "p").collect();
    assert!(!valid::<m::RemoteRefs>(
        &json!({ "remote": "https://h/r", "patterns": many })
    ));
}

// --- schema tables ---------------------------------------------------------------------------

#[test]
fn every_method_has_params_and_result_schemas_and_every_event_a_payload_schema() {
    // The marker types carry both types (checked by the compiler); every name is served.
    let names: Vec<&str> = decoders().iter().map(|(n, _)| *n).collect();
    assert_eq!(names, REMOTE_METHOD_NAMES);
    let mut events = REMOTE_EVENT_NAMES.to_vec();
    events.sort_unstable();
    assert_eq!(
        events,
        [
            "autoFetch.failed",
            "autoFetch.finished",
            "autoFetch.started",
            "credential.requested",
            "credential.resolved",
            "network.progress",
        ]
    );
}

#[test]
fn method_names_follow_area_verb_and_do_not_collide_with_the_local_or_read_groups() {
    let taken = [
        "commands",
        "undo",
        "staging",
        "commit",
        "branch",
        "tag",
        "stash",
        "history",
        "worktree",
        "submodule",
        "ignore",
        "init",
        "hooks",
        "signing",
        "repos",
        "graph",
        "appstate",
    ];
    for name in REMOTE_METHOD_NAMES {
        let (area, verb) = name.split_once('.').expect("area.verb");
        let lower_start = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_lowercase());
        assert!(
            lower_start(area)
                && lower_start(verb)
                && area.chars().all(|c| c.is_ascii_alphabetic())
                && verb.chars().all(|c| c.is_ascii_alphabetic()),
            "{name}"
        );
        assert!(!taken.contains(&area), "{name}");
    }
}

#[test]
fn every_parameter_schema_refuses_non_objects() {
    // zod `z.object` refuses every non-object; serde alone would read `["r-1", "origin"]` as
    // `{ repoId, name }`.
    for (name, decode) in decoders() {
        for bad in [
            json!(null),
            json!("x"),
            json!(3),
            json!(true),
            json!([]),
            json!([REPO_ID]),
            json!([REPO_ID, "origin"]),
            json!([REPO_ID, "origin", "https://h/r"]),
        ] {
            assert!(!decode(&bad), "{name} accepted {bad}");
        }
    }
}
