//! Port of `signing/configure.test.ts`: the `signing.configure` handler on an in-memory config.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CancellationClass, CommandCategory, CommandHandler,
    RefsTouched, RepoSnapshot,
};
use gitaverse_app_signing::{
    SigningConfig, SigningConfigureHandler, SigningConfigureOutcome, SigningFormat, SigningScope,
    preset_entries, signing_handlers, signing_keys,
};
use gitaverse_domain::{ChangeArea, ConfigScope as Stored};
use gitaverse_kernel::{CancellationToken, ErrorCode, MessageParam};
use serde_json::json;
use support::{FakeConfig, HandlerRig, code, run};

const H: SigningConfigureHandler = SigningConfigureHandler;

fn cfg() -> SigningConfig {
    SigningConfig {
        format: SigningFormat::Openpgp,
        key: "ABCDEF0123456789".into(),
        program: None,
        sign_commits: true,
        sign_tags: true,
        scope: SigningScope::Local,
        allowed_signers_file: None,
    }
}

fn snap() -> RepoSnapshot {
    serde_json::from_value(json!({
        "id": "s", "worktree": "/repo", "head": { "kind": "unborn" },
        "refs": "a".repeat(40), "refsMode": "list", "indexCaptured": false,
        "backupPaths": [], "at": 0, "commit": "b".repeat(40), "warnings": []
    }))
    .unwrap()
}

fn entries(config: &FakeConfig) -> String {
    let rig = HandlerRig::new(config);
    let ctx = rig.ctx();
    let listed = run(ctx.engine.config.list(None, &support::o())).unwrap();
    serde_json::to_string(&listed).unwrap()
}

fn execute(rig: &HandlerRig, p: &SigningConfig) -> SigningConfigureOutcome {
    run(H.execute(&rig.ctx(), p)).unwrap()
}

fn pairs(v: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
    v.iter()
        .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
        .collect()
}

// --- signing.configure handler metadata ---

#[test]
fn is_registered_as_the_only_signing_handler() {
    let handlers = signing_handlers();
    assert_eq!(handlers.len(), 1);
    let h = &handlers[0];
    assert_eq!(h.command_type(), "signing.configure");
    assert_eq!(h.category(), CommandCategory::Local);
    assert!(h.undoable());
    assert_eq!(h.cancellable(), CancellationClass::QueuedOnly);
    assert_eq!(h.allow_during_operation(), AllowDuringOperation::Any);
    assert!(h.has_undo() && h.has_redo());
}

#[test]
fn describes_touches_config_snapshots_no_refs_and_discards_nothing() {
    let m = H.describe(&cfg());
    assert_eq!(m.key, "signing.configure.describe");
    assert_eq!(
        m.params,
        vec![
            ("format", MessageParam::from("openpgp")),
            ("scope", MessageParam::from("local")),
        ]
    );
    assert_eq!(m.fallback, "Configure GPG signing (local)");
    let ssh = SigningConfig {
        format: SigningFormat::Ssh,
        scope: SigningScope::Global,
        ..cfg()
    };
    assert_eq!(H.describe(&ssh).fallback, "Configure SSH signing (global)");
    assert_eq!(H.touches(&cfg()), [ChangeArea::Config]);
    assert_eq!(H.refs_touched(&cfg()), RefsTouched::Names(Vec::new()));
    assert_eq!(H.discards_worktree(&cfg()), None);
    assert!(!H.discards_ignored(&cfg()));
}

#[test]
fn has_no_preconditions_beyond_the_schema() {
    let rig = HandlerRig::new(&FakeConfig::new());
    assert_eq!(
        run(H.preconditions(&rig.ctx(), &cfg())).unwrap(),
        Vec::new()
    );
}

#[test]
fn validates_params_and_strips_unknown_fields() {
    let h: Arc<dyn AnyCommandHandler> = Arc::new(H);
    let mut raw = serde_json::to_value(cfg()).unwrap();
    raw["extra"] = json!(1);
    let prepared = Arc::clone(&h).prepare(&raw).ok().unwrap();
    assert_eq!(prepared.params(), &serde_json::to_value(cfg()).unwrap());
    let mut empty_key = serde_json::to_value(cfg()).unwrap();
    empty_key["key"] = json!("");
    assert!(Arc::clone(&h).prepare(&empty_key).is_err());
    assert!(h.prepare(&json!({})).is_err());
}

// --- presetEntries ---

#[test]
fn uses_the_program_key_of_the_format_and_only_writes_allowed_signers_file_for_ssh() {
    let with = SigningConfig {
        program: Some("p".into()),
        allowed_signers_file: Some("f".into()),
        ..cfg()
    };
    let keys = |c: &SigningConfig| -> Vec<&str> { preset_entries(c).iter().map(|e| e.0).collect() };
    assert_eq!(
        keys(&with),
        [
            signing_keys::FORMAT,
            signing_keys::SIGNING_KEY,
            signing_keys::GPG_PROGRAM,
            signing_keys::COMMIT_SIGN,
            signing_keys::TAG_SIGN,
        ]
    );
    let ssh = SigningConfig {
        format: SigningFormat::Ssh,
        ..with
    };
    assert_eq!(
        keys(&ssh),
        [
            signing_keys::FORMAT,
            signing_keys::SIGNING_KEY,
            signing_keys::SSH_PROGRAM,
            signing_keys::ALLOWED_SIGNERS,
            signing_keys::COMMIT_SIGN,
            signing_keys::TAG_SIGN,
        ]
    );
}

#[test]
fn prefixes_literal_ssh_keys_of_every_type_but_not_paths_or_openpgp_ids() {
    let key = |format: SigningFormat, k: &str| {
        preset_entries(&SigningConfig {
            format,
            key: k.into(),
            ..cfg()
        })[1]
            .1
            .clone()
    };
    let ssh = SigningFormat::Ssh;
    let pgp = SigningFormat::Openpgp;
    assert_eq!(key(ssh, "ssh-ed25519 AAAA"), "key::ssh-ed25519 AAAA");
    assert_eq!(
        key(ssh, "ecdsa-sha2-nistp256 AAAA"),
        "key::ecdsa-sha2-nistp256 AAAA"
    );
    assert_eq!(
        key(ssh, "sk-ssh-ed25519@openssh.com AAAA"),
        "key::sk-ssh-ed25519@openssh.com AAAA"
    );
    assert_eq!(key(ssh, "~/.ssh/id.pub"), "~/.ssh/id.pub");
    assert_eq!(
        key(ssh, "ssh-keys/id_ed25519.pub"),
        "ssh-keys/id_ed25519.pub"
    );
    assert_eq!(key(ssh, "key::ssh-ed25519 AAAA"), "key::ssh-ed25519 AAAA");
    assert_eq!(key(pgp, "ssh-like-id"), "ssh-like-id");
    assert_eq!(key(pgp, "ssh-ed25519 AAAA"), "ssh-ed25519 AAAA");
}

// --- signing.configure undo and redo ---

#[test]
fn records_previous_values_null_when_unset_only_for_the_target_scope() {
    let config = FakeConfig::new();
    config
        .seed(Stored::Global, "user.signingkey", &["GLOBALKEY"])
        .seed(Stored::Local, "commit.gpgsign", &["false"]);
    let rig = HandlerRig::new(&config);
    let out = execute(&rig, &cfg());
    assert_eq!(out.scope, SigningScope::Local);
    assert_eq!(
        out.previous,
        pairs(&[
            ("gpg.format", None),
            ("user.signingkey", None),
            ("commit.gpgsign", Some("false")),
            ("tag.gpgsign", None),
        ])
    );
    let written: BTreeMap<&str, &str> = out
        .written
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        written,
        BTreeMap::from([
            ("gpg.format", "openpgp"),
            ("user.signingkey", "ABCDEF0123456789"),
            ("commit.gpgsign", "true"),
            ("tag.gpgsign", "true"),
        ])
    );
    // The result survives the journal's JSON round trip (rust-coding-standards.md §13.4).
    let back: SigningConfigureOutcome =
        serde_json::from_value(serde_json::to_value(&out).unwrap()).unwrap();
    assert_eq!(back, out);
}

#[test]
fn undo_restores_previous_values_unsetting_keys_that_did_not_exist() {
    let config = FakeConfig::new();
    config
        .seed(Stored::Local, "user.signingkey", &["OLDKEY"])
        .seed(Stored::Local, "commit.gpgsign", &["false"])
        .seed(Stored::Global, "gpg.format", &["ssh"]);
    let before = entries(&config);
    let rig = HandlerRig::new(&config);
    let out = execute(&rig, &cfg());
    run(H.undo(&rig.ctx(), &cfg(), &snap(), &out)).unwrap();
    assert_eq!(entries(&config), before);
    assert_eq!(
        config.value(Stored::Local, "user.signingkey").as_deref(),
        Some("OLDKEY")
    );
    assert_eq!(config.value(Stored::Local, "gpg.format"), None);
    assert_eq!(
        config.value(Stored::Global, "gpg.format").as_deref(),
        Some("ssh")
    );
}

// Rust-only: the result map is sorted, but undo writes in the preset's order, as TS (whose
// `previous` object keeps `applyPreset`'s insertion order).
#[test]
fn undo_writes_the_previous_values_in_preset_order() {
    let config = FakeConfig::new();
    config.seed(Stored::Local, "user.signingkey", &["OLDKEY"]);
    let rig = HandlerRig::new(&config);
    let p = SigningConfig {
        program: Some("/usr/bin/gpg2".into()),
        ..cfg()
    };
    let out = execute(&rig, &p);
    config.clear_log();
    run(H.undo(&rig.ctx(), &p, &snap(), &out)).unwrap();
    let expected: Vec<String> = preset_entries(&p)
        .iter()
        .map(|(k, _)| {
            if *k == "user.signingkey" {
                format!("set {k}=OLDKEY@local")
            } else {
                format!("unset {k}@local")
            }
        })
        .collect();
    assert_eq!(config.log(), expected);
    assert_ne!(
        expected,
        {
            let mut sorted = expected.clone();
            sorted.sort_by(|a, b| a.split(' ').nth(1).cmp(&b.split(' ').nth(1)));
            sorted
        },
        "the preset order differs from the sorted order"
    );
}

#[test]
fn undo_of_a_global_preset_leaves_the_local_scope_alone() {
    let config = FakeConfig::new();
    config.seed(Stored::Local, "user.signingkey", &["LOCALKEY"]);
    let rig = HandlerRig::new(&config);
    let p = SigningConfig {
        scope: SigningScope::Global,
        ..cfg()
    };
    let out = execute(&rig, &p);
    run(H.undo(&rig.ctx(), &p, &snap(), &out)).unwrap();
    assert_eq!(config.value(Stored::Global, "user.signingkey"), None);
    assert_eq!(
        config.value(Stored::Local, "user.signingkey").as_deref(),
        Some("LOCALKEY")
    );
}

#[test]
fn undo_refuses_with_undo_conflict_when_a_key_changed_since_restoring_nothing() {
    let config = FakeConfig::new();
    let rig = HandlerRig::new(&config);
    let out = execute(&rig, &cfg());
    config.seed(Stored::Local, "user.signingkey", &["CHANGED-BY-USER"]);
    config.clear_log();
    let u = run(H.undo(&rig.ctx(), &cfg(), &snap(), &out));
    assert_eq!(code(u), ErrorCode::UndoConflict);
    assert_eq!(config.log(), Vec::<String>::new());
    assert_eq!(
        config.value(Stored::Local, "user.signingkey").as_deref(),
        Some("CHANGED-BY-USER")
    );
}

#[test]
fn redo_re_applies_after_an_undo_and_refuses_when_the_previous_state_moved() {
    let config = FakeConfig::new();
    let rig = HandlerRig::new(&config);
    let out = execute(&rig, &cfg());
    run(H.undo(&rig.ctx(), &cfg(), &snap(), &out)).unwrap();
    let redo = run(H.redo(&rig.ctx(), &cfg(), &snap(), &out)).unwrap();
    assert_eq!(redo.written, out.written);
    assert_eq!(
        config.value(Stored::Local, "user.signingkey").as_deref(),
        Some("ABCDEF0123456789")
    );

    run(H.undo(&rig.ctx(), &cfg(), &snap(), &out)).unwrap();
    config.seed(Stored::Local, "tag.gpgsign", &["surprise"]);
    let refused = run(H.redo(&rig.ctx(), &cfg(), &snap(), &out));
    assert_eq!(code(refused), ErrorCode::UndoConflict);
}

#[test]
fn undo_propagates_a_write_failure() {
    let config = FakeConfig::new();
    let rig = HandlerRig::new(&config);
    let out = execute(&rig, &cfg());
    config.fail_mutation(5); // 4 writes happened; the next mutation index is 5
    let u = run(H.undo(&rig.ctx(), &cfg(), &snap(), &out));
    assert_eq!(code(u), ErrorCode::Io);
}

#[test]
fn execute_answers_cancelled_for_an_aborted_signal_and_writes_nothing() {
    let config = FakeConfig::new();
    let rig = HandlerRig::new(&config);
    let token = CancellationToken::new();
    token.cancel();
    let r = run(H.execute(&rig.ctx_with(token), &cfg()));
    assert_eq!(code(r), ErrorCode::Cancelled);
    assert_eq!(config.log(), Vec::<String>::new());
}

#[test]
fn matches_config_keys_case_insensitively_when_reading_previous_values() {
    let config = FakeConfig::new();
    config.seed(Stored::Local, "USER.SigningKey", &["MIXED"]);
    let rig = HandlerRig::new(&config);
    let out = execute(&rig, &cfg());
    assert_eq!(out.previous["user.signingkey"].as_deref(), Some("MIXED"));
}

// Rust-only: the commands fixture's `FakeGit` answers reads through its read model for its own
// repository (its scenario used to have another repository id, so every config call through a
// fake session was `NotARepository`).
#[test]
fn the_fake_session_answers_config_reads_for_its_own_repository() {
    let rig = HandlerRig::new(&FakeConfig::new());
    let session = &rig.opened.session;
    let listed = run(session
        .engine
        .config
        .list(Some(&session.info), &support::o()));
    assert!(listed.is_ok(), "{:?}", listed.err().map(|e| e.code()));
}
