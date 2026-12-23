//! Port of `src/dto.test.ts` and `src/dto.prop.test.ts`: DTO mappers (shape, optional members,
//! redaction, JSON conversion) and the properties of the conversions (always JSON, never a
//! secret, stable under a round trip).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use gitaverse_api::JsonValue;
use gitaverse_api_local::{UndoEntriesResult, dto};
use gitaverse_application::{
    AllowedSigner, CommandResult, EntryStatus, GpgAvailability, HooksView, JournalEntry,
    RecordedHead, RecordedMessage, RecordedState, SetAside, SigningProblem, SigningProblemCode,
    SigningStatus, SigningStatusFormat, SshKeyFileCheck, SshKeyFileKind, SshKeyFiles, SshPublicKey,
    Warning, WorktreeFacts,
};
use gitaverse_domain::{
    ChangeArea, HeadKind, Oid, RefName, RepoPath, SignatureState, SignatureStatus, Worktree,
    WorktreeFlag,
};
use gitaverse_kernel::Secret;
use gitaverse_ports::{GpgKey, GpgValidity, HookInfo};
use proptest::prelude::*;
use serde_json::{Value, json};

/// A token in GitHub's format, built at run time so that the source holds no token (GitHub
/// reports tokens found in public repositories to their issuer).
fn github_token() -> String {
    format!("ghp_{}", "abcdefghijklmnopqrstuvwxyz0123456789")
}

fn entry() -> JournalEntry {
    let mut params = serde_json::Map::new();
    params.insert("n".to_owned(), json!(1));
    JournalEntry {
        id: "op-1".to_owned(),
        at: 1,
        entry_type: "submodule.add".to_owned(),
        params: json!({ "url": "https://me:pa55word@example.com/r.git", "path": "lib" }),
        description: RecordedMessage {
            key: "k".to_owned(),
            fallback: "f".to_owned(),
            params: Some(params),
        },
        touches: vec![ChangeArea::Refs],
        snapshot: Some("s".to_owned()),
        snapshot_commit: None,
        result: json!({ "token": github_token(), "name": "lib" }),
        after: Some(RecordedState {
            head: RecordedHead {
                kind: HeadKind::Branch,
                ref_name: Some("refs/heads/main".to_owned()),
                oid: Some("a".repeat(40)),
            },
            refs: BTreeMap::new(),
            index_tree: None,
        }),
        status: EntryStatus::Done,
    }
}

fn text(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap()
}

// toJson

#[test]
fn converts_undefined_to_null_at_the_top_drops_it_in_objects_nulls_it_in_arrays() {
    // Adapted: Rust values have no `undefined`; `null` is kept at the top, in objects and in
    // arrays (what `undefined` becomes in arrays in TS).
    assert_eq!(dto::to_json(&JsonValue::Null), JsonValue::Null);
    let v = JsonValue::object([
        ("b", JsonValue::from(1.0)),
        (
            "c",
            JsonValue::Array(vec![JsonValue::Null, JsonValue::from(2.0)]),
        ),
    ]);
    assert_eq!(dto::to_json(&v), v);
}

#[test]
fn turns_non_finite_numbers_and_bigints_into_strings_drops_functions_and_symbols() {
    // Functions and symbols do not occur in Rust values.
    let v = JsonValue::object([
        ("a", JsonValue::from(f64::INFINITY)),
        ("b", JsonValue::from(f64::NAN)),
        ("c", JsonValue::BigInt("10".to_owned())),
        ("d", JsonValue::from(f64::NEG_INFINITY)),
        ("z", JsonValue::from(-0.0)),
    ]);
    assert_eq!(
        dto::to_json(&v),
        JsonValue::object([
            ("a", JsonValue::from("Infinity")),
            ("b", JsonValue::from("NaN")),
            ("c", JsonValue::from("10")),
            ("d", JsonValue::from("-Infinity")),
            ("z", JsonValue::from(0.0)),
        ])
    );
}

#[test]
fn cuts_off_absurd_depth_instead_of_overflowing_the_stack() {
    let mut deep = JsonValue::from("leaf");
    for _ in 0..100 {
        deep = JsonValue::object([("next", deep)]);
    }
    let out = text(&dto::to_json(&deep));
    assert!(out.contains("[Truncated]"));
    assert!(out.len() < 2000);
}

#[test]
fn keeps_unicode_empty_containers_and_nulls() {
    let v = JsonValue::object([
        ("s", JsonValue::from("ñ 日本語 😀")),
        ("e", JsonValue::Object(BTreeMap::new())),
        ("a", JsonValue::Array(vec![])),
        ("n", JsonValue::Null),
    ]);
    assert_eq!(dto::to_json(&v), v);
}

// redactedJson

#[test]
fn removes_registered_secrets_url_credentials_and_credential_like_keys() {
    let s = Secret::new("registered-secret-value-42");
    let json = text(&dto::redacted_json(&JsonValue::object([
        ("note", JsonValue::from(format!("use {} here", s.expose()))),
        ("url", JsonValue::from("https://u:p4ssw0rd@h.example/x")),
        ("password", JsonValue::from("abc")),
    ])));
    assert!(!json.contains("registered-secret-value-42"));
    assert!(!json.contains("p4ssw0rd"));
    assert!(!json.contains("\"abc\""));
}

// journalEntry

#[test]
fn maps_and_redacts_parameters_and_results() {
    let d = dto::journal_entry(&entry());
    let t = text(&d);
    assert!(!t.contains("pa55word"));
    assert!(!t.contains(&github_token()));
    assert_eq!(d.id, "op-1");
    assert_eq!(d.entry_type, "submodule.add");
    assert_eq!(d.status, EntryStatus::Done);
    assert!(d.undoable);
    assert_eq!(d.snapshot.as_deref(), Some("s"));
    assert_eq!(
        serde_json::to_value(&d.description).unwrap(),
        json!({ "key": "k", "fallback": "f", "params": { "n": 1 } })
    );
    // The result type of `undo.entries` reads it back (TS `safeParse`).
    let result = UndoEntriesResult { entries: vec![d] };
    let back: UndoEntriesResult = serde_json::from_str(&text(&result)).unwrap();
    assert_eq!(back, result);
}

#[test]
fn an_entry_without_cas_data_or_snapshot_is_not_undoable() {
    let no_cas = JournalEntry {
        after: None,
        ..entry()
    };
    let no_snapshot = JournalEntry {
        snapshot: None,
        ..entry()
    };
    assert!(!dto::journal_entry(&no_cas).undoable);
    assert!(!dto::journal_entry(&no_snapshot).undoable);
}

// commandResult

#[test]
fn maps_value_warnings_and_the_journal_entry_id() {
    let mut params = serde_json::Map::new();
    params.insert("n".to_owned(), json!(2));
    let warning = Warning {
        code: "commit.amendPublished".to_owned(),
        message: RecordedMessage {
            key: "w".to_owned(),
            fallback: "careful".to_owned(),
            params: Some(params),
        },
        details: None,
    }
    .with_detail("count", 2_u64)
    .with_detail("ok", true)
    .with_detail("text", "t");
    let d = dto::command_result(&CommandResult {
        op_id: "op-9".to_owned(),
        value: Oid::parse(&"b".repeat(40)).unwrap(),
        warnings: vec![warning],
        journal_entry_id: Some("op-9".to_owned()),
    });
    assert_eq!(
        serde_json::to_value(&d).unwrap(),
        json!({
            "opId": "op-9",
            "value": "b".repeat(40),
            "warnings": [{
                "code": "commit.amendPublished",
                "message": { "key": "w", "fallback": "careful", "params": { "n": 2 } },
                "details": { "count": 2, "ok": true, "text": "t" },
            }],
            "journalEntryId": "op-9",
        })
    );
}

#[test]
fn omits_the_journal_entry_id_for_commands_that_were_not_journaled_and_nulls_undefined_values() {
    let d = dto::command_result(&CommandResult {
        op_id: "x".to_owned(),
        value: (),
        warnings: vec![],
        journal_entry_id: None,
    });
    let v = serde_json::to_value(&d).unwrap();
    assert_eq!(v, json!({ "opId": "x", "value": null, "warnings": [] }));
    assert!(v.get("journalEntryId").is_none());
}

#[test]
fn redacts_the_value() {
    let d = dto::command_result(&CommandResult {
        op_id: "x".to_owned(),
        value: json!({ "url": "https://u:topsecretpass@host/x.git" }),
        warnings: vec![],
        journal_entry_id: None,
    });
    assert!(!text(&d).contains("topsecretpass"));
}

// records

#[test]
fn hook_info_and_hooks_view() {
    let h = HookInfo {
        name: "pre-commit".to_owned(),
        path: PathBuf::from("/r/.git/hooks/pre-commit"),
        enabled: true,
    };
    let expected =
        json!({ "name": "pre-commit", "path": "/r/.git/hooks/pre-commit", "enabled": true });
    assert_eq!(serde_json::to_value(dto::hook_info(&h)).unwrap(), expected);
    let v = dto::hooks_view(&HooksView {
        path: "/r/.git/hooks".to_owned(),
        configured: Some(".githooks".to_owned()),
        hooks: vec![h],
    });
    assert_eq!(
        serde_json::to_value(v).unwrap(),
        json!({ "path": "/r/.git/hooks", "configured": ".githooks", "hooks": [expected] })
    );
}

#[test]
fn signing_status_copies_every_field() {
    let d = dto::signing_status(&SigningStatus {
        format: SigningStatusFormat::Ssh,
        signing_key: Some("k".to_owned()),
        sign_commits: true,
        sign_tags: false,
        program: None,
        allowed_signers_file: Some("/a".to_owned()),
        gpg: GpgAvailability {
            available: false,
            version: None,
        },
        problems: vec![SigningProblem {
            code: SigningProblemCode::GpgMissing,
            message: "no gpg".to_owned(),
        }],
    });
    let v = serde_json::to_value(&d).unwrap();
    assert_eq!(
        v,
        json!({
            "format": "ssh", "signingKey": "k", "signCommits": true, "signTags": false,
            "program": null, "allowedSignersFile": "/a",
            "gpg": { "available": false, "version": null },
            "problems": [{ "code": "gpgMissing", "message": "no gpg" }],
        })
    );
    let back: gitaverse_api_local::SigningStatusDto = serde_json::from_value(v).unwrap();
    assert_eq!(back, d);
}

#[test]
fn gpg_key_keeps_optional_expiry_only_when_present() {
    let base = GpgKey {
        key_id: "K".to_owned(),
        fingerprint: "F".to_owned(),
        user_ids: vec!["u".to_owned()],
        algorithm: "ed25519".to_owned(),
        created: 1,
        expires: None,
        can_sign: true,
        validity: GpgValidity::Valid,
    };
    let v = serde_json::to_value(dto::gpg_key(&base)).unwrap();
    assert!(v.get("expires").is_none());
    let with = GpgKey {
        expires: Some(5),
        ..base
    };
    assert_eq!(dto::gpg_key(&with).expires, Some(5));
}

#[test]
fn allowed_signer_and_ssh_key() {
    let plain = AllowedSigner {
        principals: vec!["a@b".to_owned()],
        options: None,
        key_type: "ssh-ed25519".to_owned(),
        key: "K".to_owned(),
        comment: None,
        line: 3,
    };
    assert_eq!(
        serde_json::to_value(dto::allowed_signer(&plain)).unwrap(),
        json!({ "principals": ["a@b"], "keyType": "ssh-ed25519", "key": "K", "line": 3 })
    );
    let full = dto::allowed_signer(&AllowedSigner {
        options: Some("namespaces=\"git\"".to_owned()),
        comment: Some("c".to_owned()),
        key_type: "t".to_owned(),
        line: 1,
        ..plain
    });
    assert_eq!(full.options.as_deref(), Some("namespaces=\"git\""));
    assert_eq!(full.comment.as_deref(), Some("c"));
    let key = dto::ssh_key(&SshPublicKey {
        path: "/p.pub".to_owned(),
        name: "p".to_owned(),
        key_type: "t".to_owned(),
        key: "K".to_owned(),
        comment: "c".to_owned(),
        public_key: "t K c".to_owned(),
        private_key: None,
    });
    assert_eq!(
        serde_json::to_value(key).unwrap(),
        json!({ "path": "/p.pub", "name": "p", "type": "t", "key": "K", "comment": "c", "publicKey": "t K c" })
    );
}

#[test]
fn ssh_key_files_carry_kinds_as_camel_case_and_the_private_key_next_to_a_pub() {
    // Rust addition: `privateKey` on the key list and `signing.inspectSshKeyFiles`.
    let key = dto::ssh_key(&SshPublicKey {
        path: "/h/.ssh/id.pub".to_owned(),
        name: "id".to_owned(),
        key_type: "ssh-ed25519".to_owned(),
        key: "K".to_owned(),
        comment: String::new(),
        public_key: "ssh-ed25519 K".to_owned(),
        private_key: Some("/h/.ssh/id".to_owned()),
    });
    assert_eq!(
        serde_json::to_value(key).unwrap()["privateKey"],
        json!("/h/.ssh/id")
    );
    let files = dto::ssh_key_files(&SshKeyFiles {
        private_key: Some(SshKeyFileCheck {
            path: "/h/.ssh/id".to_owned(),
            kind: SshKeyFileKind::PrivateKey,
            key_type: None,
            comment: None,
        }),
        public_key: Some(SshKeyFileCheck {
            path: "/h/.ssh/id.pub".to_owned(),
            kind: SshKeyFileKind::PublicKey,
            key_type: Some("ssh-ed25519".to_owned()),
            comment: Some("fixture@example.com".to_owned()),
        }),
        sibling_private: Some("/h/.ssh/id".to_owned()),
        sibling_public: None,
        same_key: Some(true),
    });
    assert_eq!(
        serde_json::to_value(files).unwrap(),
        json!({
            "privateKey": { "path": "/h/.ssh/id", "kind": "privateKey" },
            "publicKey": {
                "path": "/h/.ssh/id.pub", "kind": "publicKey",
                "keyType": "ssh-ed25519", "comment": "fixture@example.com"
            },
            "siblingPrivate": "/h/.ssh/id",
            "sameKey": true
        })
    );
    for (kind, text) in [
        (SshKeyFileKind::Missing, "missing"),
        (SshKeyFileKind::NotAbsolute, "notAbsolute"),
        (SshKeyFileKind::NotAFile, "notAFile"),
        (SshKeyFileKind::PublicKeyLine, "publicKeyLine"),
        (SshKeyFileKind::NotAKey, "notAKey"),
        (SshKeyFileKind::Unreadable, "unreadable"),
    ] {
        let c = dto::ssh_key_file_check(&SshKeyFileCheck {
            path: "p".to_owned(),
            kind,
            key_type: None,
            comment: None,
        });
        assert_eq!(serde_json::to_value(c).unwrap()["kind"], json!(text));
    }
}

#[test]
fn worktree_facts_that_git_does_not_list_are_added() {
    let w = Worktree {
        path: RepoPath::parse("/r").unwrap(),
        head: None,
        branch: None,
        is_bare: false,
        is_detached: true,
        locked: None,
        prunable: None,
        is_main: false,
    };
    let facts = WorktreeFacts {
        held_branch: Some(RefName::parse("refs/heads/topic").unwrap()),
        loose_commits: Some(2),
        set_aside: Some(vec![SetAside {
            commit: "c1".to_owned(),
            files: vec!["cart.txt".to_owned()],
        }]),
        foreign: true,
    };
    let v = serde_json::to_value(dto::worktree(&w, &facts)).unwrap();
    assert_eq!(v["heldBranch"], json!("refs/heads/topic"));
    assert_eq!(v["looseCommits"], json!(2));
    assert_eq!(
        v["setAside"],
        json!([{ "commit": "c1", "files": ["cart.txt"] }])
    );
    assert_eq!(v["foreign"], json!(true));
}

#[test]
fn worktree_without_optional_members_with_a_lock_without_reason() {
    let w = Worktree {
        path: RepoPath::parse("/r").unwrap(),
        head: None,
        branch: None,
        is_bare: true,
        is_detached: false,
        locked: Some(WorktreeFlag::default()),
        prunable: None,
        is_main: true,
    };
    let d = dto::worktree(&w, &WorktreeFacts::default());
    assert_eq!(
        serde_json::to_value(d).unwrap(),
        json!({ "path": "/r", "isBare": true, "isDetached": false, "isMain": true, "locked": {} })
    );
}

#[test]
fn signature_copies_state_signer_and_key_only_when_present() {
    let none = dto::signature(&SignatureStatus {
        state: SignatureState::None,
        signer: None,
        key: None,
    });
    assert_eq!(
        serde_json::to_value(none).unwrap(),
        json!({ "state": "none" })
    );
    let good = dto::signature(&SignatureStatus {
        state: SignatureState::Good,
        signer: Some("a".to_owned()),
        key: Some("k".to_owned()),
    });
    assert_eq!(
        serde_json::to_value(good).unwrap(),
        json!({ "state": "good", "signer": "a", "key": "k" })
    );
}

// properties (dto.prop.test.ts)

fn jsonish() -> impl Strategy<Value = JsonValue> {
    let leaf = prop_oneof![
        any::<String>().prop_map(JsonValue::String),
        any::<f64>().prop_map(JsonValue::Number),
        prop_oneof![Just(f64::NAN), Just(f64::INFINITY), Just(-0.0)].prop_map(JsonValue::Number),
        any::<bool>().prop_map(JsonValue::Bool),
        Just(JsonValue::Null),
        any::<i64>().prop_map(|n| JsonValue::BigInt(n.to_string())),
    ];
    leaf.prop_recursive(4, 32, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(JsonValue::Array),
            prop::collection::btree_map(".{0,8}", inner, 0..4).prop_map(JsonValue::Object),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// toJson › always yields a value that survives JSON.stringify/parse unchanged.
    #[test]
    fn to_json_always_yields_a_value_that_survives_json_stringify_parse_unchanged(v in jsonish()) {
        let j = dto::to_json(&v);
        let text = serde_json::to_string(&j).unwrap();
        prop_assert!(!text.contains("$num") && !text.contains("$big"));
        let back: JsonValue = serde_json::from_str(&text).unwrap();
        prop_assert_eq!(back, j);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// toJson › is idempotent.
    #[test]
    fn to_json_is_idempotent(v in jsonish()) {
        let once = dto::to_json(&v);
        prop_assert_eq!(dto::to_json(&once), once);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// redactedJson › never contains a registered secret embedded anywhere in strings.
    #[test]
    fn redacted_json_never_contains_a_registered_secret_embedded_anywhere_in_strings(
        s in "[a-z0-9]{14,30}",
        before in ".{0,30}",
        after in ".{0,30}",
    ) {
        let registered = Secret::new(s.clone());
        let v = JsonValue::object([
            (
                "params",
                JsonValue::object([(
                    "text",
                    JsonValue::from(format!("{before}{}{after}", registered.expose())),
                )]),
            ),
            (
                "list",
                JsonValue::Array(vec![JsonValue::from(format!("x {}", registered.expose()))]),
            ),
        ]);
        let out = serde_json::to_string(&dto::redacted_json(&v)).unwrap();
        prop_assert!(!out.contains(&s));
    }
}

#[test]
fn redacted_value_reads_plain_json() {
    let v: Value = json!({ "token": "t", "n": 1 });
    assert_eq!(
        dto::redacted_value(&v),
        JsonValue::object([
            ("n", JsonValue::from(1.0)),
            ("token", JsonValue::from("[REDACTED]")),
        ])
    );
}

#[test]
fn warning_details_escape_dollar_keys_at_every_depth() {
    // TS escapes `$` keys in every object of an envelope, the details' nested values too.
    let warning = gitaverse_api_local::WarningDto {
        code: "c".into(),
        message: gitaverse_api::MessageDto {
            key: "k".into(),
            fallback: "f".into(),
            params: None,
        },
        details: Some(
            [("$a".to_owned(), json!({ "$b": [{ "$c": 1 }] }))]
                .into_iter()
                .collect::<BTreeMap<_, _>>(),
        ),
    };
    let wire_form = gitaverse_api::wire::to_wire(&warning).unwrap();
    assert_eq!(
        wire_form["details"],
        json!({ "$$a": { "$$b": [{ "$$c": 1 }] } })
    );
    assert_eq!(
        gitaverse_api::wire::from_wire::<gitaverse_api_local::WarningDto>(wire_form).unwrap(),
        warning
    );
}
