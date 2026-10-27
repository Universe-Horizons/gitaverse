//! Port of `signing/service.test.ts`: `SigningService` on an in-memory config, file system and
//! environment with a scripted gpg; the executor cases run the real command pipeline over a
//! fake repository (`gitaverse_application_testing::commands::make_harness`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_app_signing::{
    SigningConfig, SigningFormat, SigningProblemCode, SigningScope, SigningService,
    SigningServiceDeps, SigningStatusFormat, parse_signing_config,
};
use gitaverse_domain::{ConfigScope as Stored, Identity, Oid, SignatureState, SignatureStatus};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Priority, Result};
use gitaverse_ports::{
    CommitPort, FileSystemPort, GpgAlgorithm, GpgKey, GpgKeySpec, GpgValidity, Platform,
};
use gitaverse_testing::scripted::ArgMatcher;
use gitaverse_testing::{FakeEnv, FakeEnvOptions, FileSystemOp, InMemoryFileSystem};
use serde_json::json;
use support::{
    ExecutorRig, FakeConfig, ScriptedCommit, ScriptedGpg, StubSession, cancelled, code, info, o,
    run, session_of,
};

const BLOB: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOnePieceOfTestKeyMaterial1111111111111111";
const BLOB2: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOtwoPieceOfTestKeyMaterial2222222222222222";

fn oid() -> Oid {
    Oid::parse(&"a".repeat(40)).unwrap()
}

fn gpg_key() -> GpgKey {
    GpgKey {
        key_id: "0123456789ABCDEF".into(),
        fingerprint: "FEDCBA9876543210FEDCBA980123456789ABCDEF".into(),
        user_ids: vec!["Ada <ada@example.com>".into()],
        algorithm: "ed25519".into(),
        created: 1_700_000_000,
        expires: None,
        can_sign: true,
        validity: GpgValidity::Valid,
    }
}

fn err(c: ErrorCode) -> AppError {
    AppError::new(c, Message::new("k", "x"))
}

struct Setup {
    config: FakeConfig,
    gpg: Arc<ScriptedGpg>,
    fs: Arc<InMemoryFileSystem>,
    service: SigningService,
    session: StubSession,
}

fn setup_with(env: FakeEnv, fs: InMemoryFileSystem) -> Setup {
    let config = FakeConfig::new();
    let gpg = Arc::new(ScriptedGpg::new("gpg"));
    let fs = Arc::new(fs);
    let service = SigningService::new(SigningServiceDeps {
        gpg: Arc::clone(&gpg) as _,
        fs: Arc::clone(&fs) as _,
        env: Arc::new(env),
        executor: None,
    });
    let session = session_of(&config, None);
    Setup {
        config,
        gpg,
        fs,
        service,
        session,
    }
}

fn setup() -> Setup {
    setup_with(FakeEnv::new(), InMemoryFileSystem::new())
}

fn windows() -> Setup {
    setup_with(
        FakeEnv::for_platform(Platform::Win32),
        InMemoryFileSystem::windows(),
    )
}

fn base() -> SigningConfig {
    SigningConfig {
        format: SigningFormat::Openpgp,
        key: "0123456789ABCDEF".into(),
        program: None,
        sign_commits: true,
        sign_tags: false,
        scope: SigningScope::Local,
        allowed_signers_file: None,
    }
}

fn ssh(key: &str) -> SigningConfig {
    SigningConfig {
        format: SigningFormat::Ssh,
        key: key.into(),
        ..base()
    }
}

fn exists(fs: &InMemoryFileSystem, path: &str) -> bool {
    run(fs.exists(Path::new(path), &o()))
}

fn write(fs: &InMemoryFileSystem, path: &str, text: &str) {
    run(fs.write_file_atomic(Path::new(path), text.as_bytes(), &o())).unwrap();
}

fn codes(problems: &[gitaverse_app_signing::SigningProblem]) -> Vec<SigningProblemCode> {
    problems.iter().map(|p| p.code).collect()
}

// --- SigningService.configure ---

#[test]
fn writes_exactly_the_openpgp_preset_at_local_scope() {
    let s = setup();
    let r = run(s.service.configure(&s.session, &base(), &o())).unwrap();
    assert_eq!(r.value, ());
    assert_eq!(
        s.config.log(),
        [
            "set gpg.format=openpgp@local",
            "set user.signingkey=0123456789ABCDEF@local",
            "set commit.gpgsign=true@local",
            "set tag.gpgsign=false@local",
        ]
    );
    assert_eq!(s.config.value(Stored::Global, "gpg.format"), None);
    assert_eq!(r.op_id, "signing-1");
    assert_eq!(r.journal_entry_id, None);
}

#[test]
fn writes_at_global_scope_only_when_asked_with_gpg_program() {
    let s = setup();
    let cfg = SigningConfig {
        scope: SigningScope::Global,
        program: Some("/opt/gnupg/bin/gpg2".into()),
        ..base()
    };
    run(s.service.configure(&s.session, &cfg, &o())).unwrap();
    let log = s.config.log();
    assert!(log.contains(&"set gpg.program=/opt/gnupg/bin/gpg2@global".to_owned()));
    assert!(log.iter().all(|l| l.ends_with("@global")));
    assert_eq!(s.config.value(Stored::Local, "user.signingkey"), None);
}

#[test]
fn leaves_gpg_program_untouched_when_no_program_is_given() {
    let s = setup();
    s.config.seed(Stored::Local, "gpg.program", &["gpg"]);
    run(s.service.configure(&s.session, &base(), &o())).unwrap();
    assert_eq!(
        s.config.value(Stored::Local, "gpg.program").as_deref(),
        Some("gpg")
    );
    assert!(!s.config.log().iter().any(|l| l.contains("gpg.program")));
}

#[test]
fn ssh_sets_format_key_ssh_program_default_allowed_signers_file_and_creates_it_local() {
    let s = setup();
    let cfg = SigningConfig {
        format: SigningFormat::Ssh,
        key: "/home/test/.ssh/id_ed25519.pub".into(),
        program: Some("/usr/bin/ssh-keygen".into()),
        sign_commits: true,
        sign_tags: true,
        scope: SigningScope::Local,
        allowed_signers_file: None,
    };
    let r = run(s.service.configure(&s.session, &cfg, &o())).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(
        s.config.log(),
        [
            "set gpg.format=ssh@local",
            "set user.signingkey=/home/test/.ssh/id_ed25519.pub@local",
            "set gpg.ssh.program=/usr/bin/ssh-keygen@local",
            "set gpg.ssh.allowedSignersFile=/work/my repo/.git/allowed_signers@local",
            "set commit.gpgsign=true@local",
            "set tag.gpgsign=true@local",
        ]
    );
    assert!(exists(&s.fs, "/work/my repo/.git/allowed_signers"));
}

#[test]
fn ssh_at_global_scope_defaults_the_allowed_signers_file_under_config_git() {
    let s = setup();
    let cfg = SigningConfig {
        scope: SigningScope::Global,
        ..ssh("k.pub")
    };
    run(s.service.configure(&s.session, &cfg, &o())).unwrap();
    assert_eq!(
        s.config
            .value(Stored::Global, "gpg.ssh.allowedSignersFile")
            .as_deref(),
        Some("/home/test/.config/git/allowed_signers")
    );
    assert!(exists(&s.fs, "/home/test/.config/git/allowed_signers"));
}

#[test]
fn ssh_on_windows_uses_backslashes_for_the_default_file() {
    let s = windows();
    let cfg = SigningConfig {
        scope: SigningScope::Global,
        ..ssh("k.pub")
    };
    run(s.service.configure(&s.session, &cfg, &o())).unwrap();
    assert_eq!(
        s.config
            .value(Stored::Global, "gpg.ssh.allowedSignersFile")
            .as_deref(),
        Some("C:\\Users\\test\\.config\\git\\allowed_signers")
    );
}

#[test]
fn ssh_treats_an_empty_configured_allowed_signers_file_as_unset() {
    let s = setup();
    s.config
        .seed(Stored::Local, "gpg.ssh.allowedSignersFile", &[""]);
    run(s.service.configure(&s.session, &ssh("k.pub"), &o())).unwrap();
    assert_eq!(
        s.config
            .value(Stored::Local, "gpg.ssh.allowedSignersFile")
            .as_deref(),
        Some("/work/my repo/.git/allowed_signers")
    );
    assert!(exists(&s.fs, "/work/my repo/.git/allowed_signers"));
}

#[test]
fn ssh_keeps_an_already_configured_file_any_scope_and_does_not_create_files() {
    let s = setup();
    s.config
        .seed(Stored::Global, "gpg.ssh.allowedSignersFile", &["~/signers"]);
    run(s.service.configure(&s.session, &ssh("k.pub"), &o())).unwrap();
    assert!(
        !s.config
            .log()
            .iter()
            .any(|l| l.contains("allowedSignersFile"))
    );
    assert!(!exists(&s.fs, "/home/test/signers"));
}

#[test]
fn ssh_writes_an_explicit_allowed_signers_file_as_given() {
    let s = setup();
    let cfg = SigningConfig {
        allowed_signers_file: Some("/etc/signers".into()),
        ..ssh("k.pub")
    };
    run(s.service.configure(&s.session, &cfg, &o())).unwrap();
    assert_eq!(
        s.config
            .value(Stored::Local, "gpg.ssh.allowedSignersFile")
            .as_deref(),
        Some("/etc/signers")
    );
}

#[test]
fn ssh_writes_a_literal_public_key_with_the_key_prefix() {
    let s = setup();
    let cfg = ssh(&format!("ssh-ed25519 {BLOB} me@host"));
    run(s.service.configure(&s.session, &cfg, &o())).unwrap();
    assert_eq!(
        s.config.value(Stored::Local, "user.signingkey"),
        Some(format!("key::ssh-ed25519 {BLOB} me@host"))
    );
}

#[test]
fn warns_but_succeeds_when_the_default_allowed_signers_file_cannot_be_created() {
    let s = setup();
    s.fs.fail_next(FileSystemOp::Mkdirp, ErrorCode::Io);
    let r = run(s.service.configure(&s.session, &ssh("k.pub"), &o())).unwrap();
    let codes: Vec<&str> = r.warnings.iter().map(|w| w.code.as_str()).collect();
    assert_eq!(codes, ["signing.allowedSignersNotCreated"]);
    assert_eq!(
        s.config.value(Stored::Local, "gpg.format").as_deref(),
        Some("ssh")
    );
    // Not in TS: the warning names the file, and a failed write warns as well.
    assert_eq!(
        serde_json::to_value(&r.warnings[0]).unwrap()["details"],
        json!({ "path": "/work/my repo/.git/allowed_signers" })
    );
    let w = setup();
    w.fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
    let r = run(w.service.configure(&w.session, &ssh("k.pub"), &o())).unwrap();
    assert_eq!(r.warnings.len(), 1);
}

#[test]
fn turning_signing_off_writes_false_and_a_re_run_replaces_values_instead_of_duplicating() {
    let s = setup();
    run(s.service.configure(&s.session, &base(), &o())).unwrap();
    let off = SigningConfig {
        sign_commits: false,
        key: "ABCDEF01".into(),
        ..base()
    };
    let r = run(s.service.configure(&s.session, &off, &o())).unwrap();
    assert_eq!(
        s.config.value(Stored::Local, "commit.gpgsign").as_deref(),
        Some("false")
    );
    assert_eq!(
        s.config.value(Stored::Local, "user.signingkey").as_deref(),
        Some("ABCDEF01")
    );
    assert_eq!(r.op_id, "signing-2");
}

// it.each: 8 rows. The rows whose value does not fit `SigningConfig` (a format, scope or flag of
// the wrong kind) are checked where JSON enters, `parse_signing_config`.
#[test]
fn rejects_invalid_configs_with_invalid_argument_and_writes_nothing() {
    let typed: [(&str, SigningConfig); 5] = [
        (
            "empty key",
            SigningConfig {
                key: String::new(),
                ..base()
            },
        ),
        (
            "newline in key",
            SigningConfig {
                key: "abc\ndef".into(),
                ..base()
            },
        ),
        (
            "padded key",
            SigningConfig {
                key: " abc".into(),
                ..base()
            },
        ),
        (
            "huge key",
            SigningConfig {
                key: "a".repeat(5000),
                ..base()
            },
        ),
        (
            "control char in program",
            SigningConfig {
                program: Some("gpg\u{0}".into()),
                ..base()
            },
        ),
    ];
    for (name, cfg) in typed {
        let s = setup();
        let r = run(s.service.configure(&s.session, &cfg, &o()));
        let e = r.expect_err(name);
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{name}");
        assert_eq!(e.message().key, "signing.invalidConfig", "{name}");
        assert!(e.details().get("issues").is_some(), "{name}");
        assert!(s.config.log().is_empty(), "{name}");
    }
    let raw = serde_json::to_value(base()).unwrap();
    for (name, field, value) in [
        ("bad format", "format", json!("x509")),
        ("bad scope", "scope", json!("system")),
        ("non-boolean flag", "signCommits", json!("yes")),
    ] {
        let mut v = raw.clone();
        v[field] = value;
        assert_eq!(
            code(parse_signing_config(&v)),
            ErrorCode::InvalidArgument,
            "{name}"
        );
    }
    // Not in TS: the JSON entry point accepts a valid config and checks the text rules too.
    assert_eq!(parse_signing_config(&raw).unwrap(), base());
    let mut padded = raw;
    padded["key"] = json!(" abc");
    assert_eq!(
        code(parse_signing_config(&padded)),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn rolls_back_keys_already_written_when_a_later_write_fails_and_returns_the_error() {
    let s = setup();
    s.config.seed(Stored::Local, "gpg.format", &["ssh"]).seed(
        Stored::Local,
        "user.signingkey",
        &["OLD"],
    );
    s.config.fail_mutation(3);
    let r = run(s.service.configure(&s.session, &base(), &o()));
    assert_eq!(code(r), ErrorCode::Io);
    assert_eq!(
        s.config.value(Stored::Local, "gpg.format").as_deref(),
        Some("ssh")
    );
    assert_eq!(
        s.config.value(Stored::Local, "user.signingkey").as_deref(),
        Some("OLD")
    );
    assert_eq!(s.config.value(Stored::Local, "commit.gpgsign"), None);
}

#[test]
fn answers_cancelled_and_writes_nothing_when_the_signal_is_already_aborted() {
    let s = setup();
    let r = run(s.service.configure(&s.session, &base(), &cancelled()));
    assert_eq!(code(r), ErrorCode::Cancelled);
    assert_eq!(s.config.log(), Vec::<String>::new());
}

#[test]
fn propagates_a_failing_config_read() {
    let s = setup();
    s.config.fail_list();
    assert_eq!(
        code(run(s.service.configure(&s.session, &base(), &o()))),
        ErrorCode::Io
    );
}

fn service_with_executor(rig: &ExecutorRig) -> SigningService {
    SigningService::new(SigningServiceDeps {
        gpg: Arc::new(ScriptedGpg::new("gpg")),
        fs: Arc::clone(&rig.fs) as Arc<dyn FileSystemPort>,
        env: Arc::new(FakeEnv::new()),
        executor: Some(Arc::clone(&rig.executor)),
    })
}

#[test]
fn runs_through_the_executor_when_one_is_wired_mapping_the_result_to_void() {
    // TS mocks `executor.run`; here the real pipeline runs over a fake repository, and the
    // journal entry shows what the executor was given.
    let rig = ExecutorRig::new();
    let service = service_with_executor(&rig);
    let r = run(service.configure(&rig.session, &base(), &o())).unwrap();
    assert_eq!(r.value, ());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(r.journal_entry_id.as_deref(), Some(r.op_id.as_str()));
    let entries = rig.journal.entries(&rig.session);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].entry_type, "signing.configure");
    assert_eq!(entries[0].params, serde_json::to_value(base()).unwrap());
    assert_eq!(
        rig.config
            .value(Stored::Local, "user.signingkey")
            .as_deref(),
        Some("0123456789ABCDEF")
    );
}

#[test]
fn passes_the_default_allowed_signers_file_to_the_executor_and_surfaces_its_errors() {
    let rig = ExecutorRig::new();
    let service = service_with_executor(&rig);
    let opts = CallOptions {
        priority: Some(Priority::Interactive),
        ..o()
    };
    run(service.configure(&rig.session, &ssh("k.pub"), &opts)).unwrap();
    let entries = rig.journal.entries(&rig.session);
    assert_eq!(
        entries[0].params["allowedSignersFile"],
        json!("/repo/.git/allowed_signers")
    );
    let r = run(service.configure(&rig.session, &ssh("k.pub"), &cancelled()));
    assert_eq!(code(r), ErrorCode::Cancelled);
    // Not in TS: the executor needs a full repository session.
    let stub = session_of(&FakeConfig::new(), None);
    let r = run(service.configure(&stub, &base(), &o()));
    assert_eq!(code(r), ErrorCode::Unsupported);
}

// --- SigningService.status ---

#[test]
fn reports_defaults_for_an_unconfigured_repository() {
    let s = setup();
    s.gpg
        .expect_call("version")
        .returns::<Result<Option<String>>>(Ok(Some("2.4.4".into())));
    let r = run(s.service.status(&s.session, &o())).unwrap();
    assert_eq!(
        serde_json::to_value(&r).unwrap(),
        json!({
            "format": "openpgp", "signingKey": null, "signCommits": false, "signTags": false,
            "program": null, "allowedSignersFile": null,
            "gpg": { "available": true, "version": "2.4.4" }, "problems": []
        })
    );
}

fn version(s: &Setup, v: Result<Option<String>>) {
    s.gpg.expect_call("version").returns(v);
}

fn version_ok(s: &Setup) {
    version(s, Ok(Some("2.4.4".into())));
}

fn secret_keys(s: &Setup, v: Result<Vec<GpgKey>>) {
    s.gpg.expect_call("list_secret_keys").returns(v);
}

#[test]
fn reads_the_effective_values_local_wins_over_global_and_boolean_spellings() {
    let s = setup();
    version_ok(&s);
    secret_keys(&s, Ok(vec![gpg_key()]));
    s.config
        .seed(Stored::Global, "user.signingkey", &["AAAA1111"])
        .seed(Stored::Local, "user.signingkey", &["0xABCDEF"])
        .seed(Stored::Global, "commit.gpgsign", &["TRUE"])
        .seed(Stored::Local, "tag.gpgsign", &["yes"])
        .seed(Stored::Local, "gpg.program", &["gpg2"]);
    let r = run(s.service.status(&s.session, &o())).unwrap();
    assert_eq!(r.signing_key.as_deref(), Some("0xABCDEF"));
    assert!(r.sign_commits && r.sign_tags);
    assert_eq!(r.program.as_deref(), Some("gpg2"));
}

#[test]
fn reports_a_missing_gpg_program_when_signing_is_wanted_not_found_or_null_version() {
    for answer in [Err(err(ErrorCode::NotFound)), Ok(None)] {
        let s = setup();
        s.config
            .seed(Stored::Local, "commit.gpgsign", &["true"])
            .seed(Stored::Local, "user.signingkey", &["ABCDEF01"]);
        version(&s, answer);
        let r = run(s.service.status(&s.session, &o())).unwrap();
        assert!(!r.gpg.available);
        assert_eq!(r.gpg.version, None);
        assert_eq!(codes(&r.problems), [SigningProblemCode::GpgMissing]);
    }
}

#[test]
fn does_not_nag_about_gpg_when_signing_is_not_wanted() {
    let s = setup();
    version(&s, Ok(None));
    let r = run(s.service.status(&s.session, &o())).unwrap();
    assert!(r.problems.is_empty(), "{:?}", r.problems);
}

#[test]
fn propagates_unexpected_gpg_and_config_failures() {
    let a = setup();
    version(&a, Err(err(ErrorCode::Io)));
    assert_eq!(code(run(a.service.status(&a.session, &o()))), ErrorCode::Io);
    let b = setup();
    b.config.fail_list();
    assert_eq!(code(run(b.service.status(&b.session, &o()))), ErrorCode::Io);
}

#[test]
fn flags_signing_enabled_without_a_key_and_a_key_missing_from_the_keyring() {
    let a = setup();
    version_ok(&a);
    a.config.seed(Stored::Local, "commit.gpgsign", &["true"]);
    let r = run(a.service.status(&a.session, &o())).unwrap();
    assert_eq!(codes(&r.problems), [SigningProblemCode::NoSigningKey]);

    let b = setup();
    version_ok(&b);
    secret_keys(&b, Ok(vec![gpg_key()]));
    b.config
        .seed(Stored::Local, "commit.gpgsign", &["true"])
        .seed(Stored::Local, "user.signingkey", &["DEADBEEFDEADBEEF"]);
    let r2 = run(b.service.status(&b.session, &o())).unwrap();
    assert_eq!(codes(&r2.problems), [SigningProblemCode::KeyNotInKeyring]);
}

#[test]
fn matches_the_key_by_key_id_fingerprint_tail_or_0x_prefix_case_insensitively() {
    for key in [
        "0123456789abcdef",
        "fedcba9876543210fedcba980123456789abcdef",
        "0x0123456789ABCDEF",
    ] {
        let a = setup();
        version_ok(&a);
        secret_keys(&a, Ok(vec![gpg_key()]));
        a.config
            .seed(Stored::Local, "commit.gpgsign", &["true"])
            .seed(Stored::Local, "user.signingkey", &[key]);
        let r = run(a.service.status(&a.session, &o())).unwrap();
        assert!(r.problems.is_empty(), "{key}");
    }
}

#[test]
fn does_not_look_up_e_mail_style_keys_in_the_keyring_and_propagates_a_keyring_failure() {
    let a = setup();
    version_ok(&a);
    a.config
        .seed(Stored::Local, "commit.gpgsign", &["true"])
        .seed(Stored::Local, "user.signingkey", &["ada@example.com"]);
    let r = run(a.service.status(&a.session, &o())).unwrap();
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    a.gpg.verify_no_unexpected_calls();

    let b = setup();
    version_ok(&b);
    secret_keys(&b, Err(err(ErrorCode::Io)));
    b.config
        .seed(Stored::Local, "commit.gpgsign", &["true"])
        .seed(Stored::Local, "user.signingkey", &["DEADBEEF"]);
    assert_eq!(code(run(b.service.status(&b.session, &o()))), ErrorCode::Io);
}

#[test]
fn ssh_needs_an_allowed_signers_file_that_exists_and_uses_gpg_ssh_program() {
    let a = setup();
    version_ok(&a);
    a.config
        .seed(Stored::Local, "gpg.format", &["ssh"])
        .seed(Stored::Local, "commit.gpgsign", &["true"])
        .seed(Stored::Local, "user.signingkey", &["k.pub"])
        .seed(Stored::Local, "gpg.ssh.program", &["ssh-keygen"])
        .seed(Stored::Local, "gpg.program", &["ignored"]);
    let r = run(a.service.status(&a.session, &o())).unwrap();
    assert_eq!(r.program.as_deref(), Some("ssh-keygen"));
    assert_eq!(
        codes(&r.problems),
        [SigningProblemCode::AllowedSignersNotConfigured]
    );

    let b = setup();
    version(&b, Ok(None));
    b.config
        .seed(Stored::Local, "gpg.format", &["ssh"])
        .seed(Stored::Local, "tag.gpgsign", &["true"])
        .seed(Stored::Local, "user.signingkey", &["k.pub"])
        .seed(Stored::Local, "gpg.ssh.allowedSignersFile", &["~/signers"]);
    let r2 = run(b.service.status(&b.session, &o())).unwrap();
    assert_eq!(
        codes(&r2.problems),
        [SigningProblemCode::AllowedSignersFileMissing]
    );
    b.fs.seed_dir("/home/test");
    write(&b.fs, "/home/test/signers", "");
    version(&b, Ok(None));
    let r3 = run(b.service.status(&b.session, &o())).unwrap();
    assert!(r3.problems.is_empty(), "{:?}", r3.problems);
    assert!(!r3.gpg.available);
}

#[test]
fn ssh_resolves_a_relative_allowed_signers_file_against_the_worktree() {
    let a = setup();
    version(&a, Ok(None));
    a.config
        .seed(Stored::Local, "gpg.format", &["SSH"])
        .seed(Stored::Local, "commit.gpgsign", &["true"])
        .seed(Stored::Local, "user.signingkey", &["k.pub"])
        .seed(Stored::Local, "gpg.ssh.allowedSignersFile", &["signers"]);
    a.fs.seed_dir("/work/my repo");
    write(&a.fs, "/work/my repo/signers", "");
    let r = run(a.service.status(&a.session, &o())).unwrap();
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    assert_eq!(r.format, SigningStatusFormat::Ssh);
}

#[test]
fn reports_x509_without_problems_and_unknown_formats_as_unsupported() {
    let a = setup();
    version_ok(&a);
    a.config.seed(Stored::Local, "gpg.format", &["x509"]).seed(
        Stored::Local,
        "commit.gpgsign",
        &["true"],
    );
    let r = run(a.service.status(&a.session, &o())).unwrap();
    assert_eq!(r.format, SigningStatusFormat::X509);
    assert!(r.problems.is_empty(), "{:?}", r.problems);

    let b = setup();
    version_ok(&b);
    b.config.seed(Stored::Local, "gpg.format", &["weird"]);
    let r2 = run(b.service.status(&b.session, &o())).unwrap();
    assert_eq!(r2.format, SigningStatusFormat::Unknown);
    assert_eq!(codes(&r2.problems), [SigningProblemCode::UnsupportedFormat]);
    assert_eq!(r2.problems[0].message, "Unsupported gpg.format \"weird\".");
}

#[test]
fn status_answers_cancelled_for_an_aborted_signal() {
    let s = setup();
    assert_eq!(
        code(run(s.service.status(&s.session, &cancelled()))),
        ErrorCode::Cancelled
    );
}

#[test]
fn status_propagates_a_failing_stat_of_the_allowed_signers_file() {
    // Not in TS: the `stat` failure branch.
    let s = setup();
    version(&s, Ok(None));
    s.config
        .seed(Stored::Local, "gpg.format", &["ssh"])
        .seed(Stored::Local, "commit.gpgsign", &["true"])
        .seed(Stored::Local, "user.signingkey", &["k.pub"])
        .seed(Stored::Local, "gpg.ssh.allowedSignersFile", &["/s"]);
    s.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert_eq!(code(run(s.service.status(&s.session, &o()))), ErrorCode::Io);
}

// --- SigningService GPG keys ---

fn spec(name: &str, email: &str) -> GpgKeySpec {
    GpgKeySpec {
        name: name.into(),
        email: email.into(),
        comment: None,
        algorithm: GpgAlgorithm::default(),
        expires_in_days: None,
        passphrase: None,
    }
}

#[test]
fn lists_secret_keys_from_the_port_and_passes_not_found_through() {
    let s = setup();
    secret_keys(&s, Ok(vec![gpg_key()]));
    assert_eq!(run(s.service.list_gpg_keys(&o())).unwrap(), [gpg_key()]);
    secret_keys(&s, Err(err(ErrorCode::NotFound)));
    assert_eq!(
        code(run(s.service.list_gpg_keys(&o()))),
        ErrorCode::NotFound
    );
}

#[test]
fn generates_a_key_through_the_port_with_the_spec_unchanged() {
    let s = setup();
    let spec = GpgKeySpec {
        comment: Some("work".into()),
        expires_in_days: Some(365),
        ..spec("Ada Lovelace", "ada@example.com")
    };
    s.gpg
        .expect_call("generate_key")
        .with_args(vec![ArgMatcher::eq(spec.clone())])
        .returns::<Result<GpgKey>>(Ok(gpg_key()));
    assert_eq!(
        run(s.service.generate_gpg_key(&spec, &o())).unwrap(),
        gpg_key()
    );
    s.gpg.verify_all_expectations_met();
}

// it.each: 9 rows; "fractional expiry" (1.5 days) cannot be expressed: `expires_in_days` is a
// `u32` in the port.
#[test]
fn rejects_bad_key_specs_before_calling_gpg() {
    let with = |f: fn(&mut GpgKeySpec)| {
        let mut s = spec("A", "a@b.c");
        f(&mut s);
        s
    };
    for (name, spec) in [
        ("empty name", spec(" ", "a@b.c")),
        ("control char in name", spec("a\nb", "a@b.c")),
        ("angle bracket in name", spec("a<b", "a@b.c")),
        ("no at sign", spec("A", "nobody")),
        ("space in email", spec("A", "a b@c.d")),
        ("bad comment", with(|s| s.comment = Some("x\ny".into()))),
        ("zero expiry", with(|s| s.expires_in_days = Some(0))),
        ("huge expiry", with(|s| s.expires_in_days = Some(99_999))),
    ] {
        let s = setup();
        let r = run(s.service.generate_gpg_key(&spec, &o()));
        assert_eq!(code(r), ErrorCode::InvalidArgument, "{name}");
        assert!(s.gpg.calls().is_empty(), "{name}");
    }
}

#[test]
fn accepts_a_non_expiring_key_and_unicode_names() {
    let s = setup();
    s.gpg
        .expect_call("generate_key")
        .returns::<Result<GpgKey>>(Ok(gpg_key()));
    assert!(
        run(s
            .service
            .generate_gpg_key(&spec("Zoë 例", "z@例え.jp"), &o()))
        .is_ok()
    );
}

#[test]
fn gpg_keys_answer_cancelled_for_aborted_signals_without_touching_gpg() {
    let s = setup();
    let a = run(s.service.list_gpg_keys(&cancelled()));
    let b = run(s
        .service
        .generate_gpg_key(&spec("A", "a@b.c"), &cancelled()));
    assert_eq!(
        [code(a), code(b)],
        [ErrorCode::Cancelled, ErrorCode::Cancelled]
    );
    assert!(s.gpg.calls().is_empty());
}

// --- SigningService.listSshKeys ---

#[test]
fn delegates_to_ssh() {
    let s = setup();
    s.fs.seed_dir("/home/test/.ssh");
    write(
        &s.fs,
        "/home/test/.ssh/id.pub",
        &format!("ssh-ed25519 {BLOB} c\n"),
    );
    write(&s.fs, "/home/test/.ssh/id", "private");
    let r = run(s.service.list_ssh_keys(&o())).unwrap();
    let names: Vec<&str> = r.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["id"]);
}

// --- SigningService.verify ---

fn with_commit(commit: &Arc<ScriptedCommit>) -> (SigningService, StubSession) {
    let config = FakeConfig::new();
    let service = SigningService::new(SigningServiceDeps {
        gpg: Arc::new(ScriptedGpg::new("gpg")),
        fs: Arc::new(InMemoryFileSystem::new()),
        env: Arc::new(FakeEnv::new()),
        executor: None,
    });
    let session = session_of(&config, Some(Arc::clone(commit) as Arc<dyn CommitPort>));
    (service, session)
}

fn status(state: SignatureState, signer: Option<&str>, key: Option<&str>) -> SignatureStatus {
    SignatureStatus {
        state,
        signer: signer.map(str::to_owned),
        key: key.map(str::to_owned),
    }
}

// it.each: 8 rows
#[test]
fn returns_the_engine_status_unchanged() {
    for st in [
        status(SignatureState::Good, Some("Ada"), Some("ABCDEF01")),
        status(SignatureState::Bad, None, None),
        status(SignatureState::Untrusted, Some("Eve"), None),
        status(SignatureState::Expired, None, None),
        status(SignatureState::ExpiredKey, None, None),
        status(SignatureState::Revoked, None, None),
        status(SignatureState::MissingKey, None, Some("FFFF0000")),
        status(SignatureState::None, None, None),
    ] {
        let commit = Arc::new(ScriptedCommit::new("commit"));
        commit
            .expect_call("verify")
            .returns::<Result<SignatureStatus>>(Ok(st.clone()));
        let (service, session) = with_commit(&commit);
        assert_eq!(run(service.verify(&session, &oid(), &o())).unwrap(), st);
        let calls = commit.calls_to("verify");
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].get::<gitaverse_domain::RepositoryInfo>(0),
            Some(&info())
        );
        assert_eq!(calls[0].get::<Oid>(1), Some(&oid()));
    }
}

#[test]
fn passes_engine_errors_through() {
    let e = err(ErrorCode::UnknownRevision);
    let commit = Arc::new(ScriptedCommit::new("commit"));
    commit
        .expect_call("verify")
        .returns::<Result<SignatureStatus>>(Err(e.clone()));
    let (service, session) = with_commit(&commit);
    assert_eq!(run(service.verify(&session, &oid(), &o())).unwrap_err(), e);
}

#[test]
fn answers_unsupported_when_the_engine_has_no_commit_port_cancelled_when_aborted() {
    let a = setup();
    assert_eq!(
        code(run(a.service.verify(&a.session, &oid(), &o()))),
        ErrorCode::Unsupported
    );
    assert_eq!(
        code(run(a.service.verify(&a.session, &oid(), &cancelled()))),
        ErrorCode::Cancelled
    );
}

// --- SigningService.allowedSigners ---

fn ada() -> Identity {
    Identity {
        name: "Ada".into(),
        email: "ada@example.com".into(),
    }
}

fn who(name: &str, email: &str) -> Identity {
    Identity {
        name: name.into(),
        email: email.into(),
    }
}

fn line(b: &str, c: &str) -> String {
    format!("ssh-ed25519 {b} {c}")
}

const DEFAULT_FILE: &str = "/home/test/.config/git/allowed_signers";

fn configured(file: &str) -> Setup {
    let s = setup();
    s.config
        .seed(Stored::Global, "gpg.ssh.allowedSignersFile", &[file]);
    s
}

fn peek(fs: &InMemoryFileSystem, path: &str) -> String {
    fs.peek_text(path).unwrap()
}

#[test]
fn requires_the_file_to_be_configured() {
    let s = setup();
    let api = s.service.allowed_signers();
    let results = [
        code(run(api.read(&s.session, &o()))),
        code(run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o()))),
        code(run(api.remove(&s.session, &ada(), &o()))),
    ];
    assert_eq!(results, [ErrorCode::PreconditionFailed; 3]);
    let empty = setup();
    empty
        .config
        .seed(Stored::Local, "gpg.ssh.allowedSignersFile", &[""]);
    assert_eq!(
        code(run(empty
            .service
            .allowed_signers()
            .read(&empty.session, &o()))),
        ErrorCode::PreconditionFailed
    );
}

#[test]
fn reads_an_absent_file_as_empty_and_parses_an_existing_one() {
    let s = configured(DEFAULT_FILE);
    let api = s.service.allowed_signers();
    let signers = run(api.read(&s.session, &o())).unwrap();
    assert!(signers.is_empty(), "{signers:?}");
    s.fs.seed_dir("/home/test/.config/git");
    write(
        &s.fs,
        DEFAULT_FILE,
        &format!("# c\nada@example.com {}\n", line(BLOB, "ada")),
    );
    let r = run(api.read(&s.session, &o())).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].principals, ["ada@example.com"]);
}

#[test]
fn adds_creating_the_directory_and_file_idempotently_preserving_unknown_lines() {
    let s = configured(DEFAULT_FILE);
    let api = s.service.allowed_signers();
    run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o())).unwrap();
    let first = peek(&s.fs, DEFAULT_FILE);
    assert_eq!(
        first,
        format!("ada@example.com namespaces=\"git\" {}\n", line(BLOB, "ada"))
    );
    run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o())).unwrap();
    assert_eq!(peek(&s.fs, DEFAULT_FILE), first);

    write(
        &s.fs,
        DEFAULT_FILE,
        &format!("# keep me\nweird line\n{first}"),
    );
    run(api.add(
        &s.session,
        &who("B", "b@example.com"),
        &line(BLOB2, ""),
        &o(),
    ))
    .unwrap();
    let text = peek(&s.fs, DEFAULT_FILE);
    assert!(text.starts_with("# keep me\nweird line\n"));
    assert!(text.contains(&format!(
        "b@example.com namespaces=\"git\" ssh-ed25519 {BLOB2}\n"
    )));
}

#[test]
fn writes_only_when_something_changed() {
    let s = configured(DEFAULT_FILE);
    let api = s.service.allowed_signers();
    run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o())).unwrap();
    let before = s.fs.writes().len();
    run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o())).unwrap();
    run(api.remove(&s.session, &who("x", "absent@example.com"), &o())).unwrap();
    assert_eq!(s.fs.writes().len(), before);
}

#[test]
fn removes_by_e_mail_and_keeps_the_rest_of_the_file() {
    let s = configured(DEFAULT_FILE);
    let api = s.service.allowed_signers();
    run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o())).unwrap();
    run(api.add(
        &s.session,
        &who("B", "b@example.com"),
        &line(BLOB2, "ada"),
        &o(),
    ))
    .unwrap();
    run(api.remove(&s.session, &ada(), &o())).unwrap();
    let text = peek(&s.fs, DEFAULT_FILE);
    assert!(!text.contains("ada@example.com"));
    assert!(text.contains("b@example.com"));
    run(api.remove(&s.session, &who("B", "b@example.com"), &o())).unwrap();
    assert_eq!(peek(&s.fs, DEFAULT_FILE), "");
}

#[test]
fn removing_from_a_missing_file_is_a_no_op() {
    let s = configured(DEFAULT_FILE);
    assert!(run(s.service.allowed_signers().remove(&s.session, &ada(), &o())).is_ok());
    assert!(!exists(&s.fs, DEFAULT_FILE));
}

#[test]
fn rejects_bad_keys_and_principals_and_propagates_io_errors() {
    let s = configured(DEFAULT_FILE);
    let api = s.service.allowed_signers();
    let bad_key = run(api.add(&s.session, &ada(), "nope", &o()));
    let bad_principal = run(api.add(&s.session, &who("x", "a b"), &line(BLOB, "ada"), &o()));
    let bad_remove = run(api.remove(&s.session, &who("x", ""), &o()));
    assert_eq!(
        [code(bad_key), code(bad_principal), code(bad_remove)],
        [ErrorCode::InvalidArgument; 3]
    );
    s.fs.fail_next(FileSystemOp::ReadText, ErrorCode::Io);
    assert_eq!(code(run(api.read(&s.session, &o()))), ErrorCode::Io);
    s.fs.fail_next(FileSystemOp::Mkdirp, ErrorCode::Io);
    assert!(run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o())).is_err());
    s.fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
    assert!(run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &o())).is_err());
}

#[test]
fn resolves_tilde_relative_and_windows_paths() {
    let a = configured("~/signers");
    run(a
        .service
        .allowed_signers()
        .add(&a.session, &ada(), &line(BLOB, "ada"), &o()))
    .unwrap();
    assert!(exists(&a.fs, "/home/test/signers"));

    let b = configured("rel/signers");
    b.fs.seed_dir("/work/my repo");
    run(b
        .service
        .allowed_signers()
        .add(&b.session, &ada(), &line(BLOB, "ada"), &o()))
    .unwrap();
    assert!(exists(&b.fs, "/work/my repo/rel/signers"));

    let w = windows();
    w.config.seed(
        Stored::Global,
        "gpg.ssh.allowedSignersFile",
        &["~\\my signers"],
    );
    run(w
        .service
        .allowed_signers()
        .add(&w.session, &ada(), &line(BLOB, "ada"), &o()))
    .unwrap();
    assert!(exists(&w.fs, "C:\\Users\\test\\my signers"));
}

#[test]
fn allowed_signers_answer_cancelled_for_aborted_signals() {
    let s = configured(DEFAULT_FILE);
    let api = s.service.allowed_signers();
    let c = cancelled();
    let rs = [
        code(run(api.read(&s.session, &c))),
        code(run(api.add(&s.session, &ada(), &line(BLOB, "ada"), &c))),
        code(run(api.remove(&s.session, &ada(), &c))),
    ];
    assert_eq!(rs, [ErrorCode::Cancelled; 3]);
}

#[test]
fn a_bare_repository_resolves_relative_files_against_the_git_dir() {
    // Not in TS: `worktree ?? gitDir`.
    let s = configured("rel/signers");
    let mut session = session_of(&s.config, None);
    session.info.worktree = None;
    s.fs.seed_dir("/work/my repo/.git");
    run(s
        .service
        .allowed_signers()
        .add(&session, &ada(), &line(BLOB, "ada"), &o()))
    .unwrap();
    assert!(exists(&s.fs, "/work/my repo/.git/rel/signers"));
    let _ = PathBuf::new();
    let _ = FakeEnvOptions::default();
}
