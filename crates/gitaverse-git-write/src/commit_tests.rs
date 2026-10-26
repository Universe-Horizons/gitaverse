//! Port of `write/commit.test.ts`.

use gitaverse_domain::{Identity, SignatureState, SignatureStatus};
use gitaverse_kernel::DetailValue;
use gitaverse_ports::{CommitOptions, SignMode};

use crate::commit::parse_verify_output;
use crate::fixtures::{FakeStack, code, o, oid_a, oid_b, run};

const HOOKS_DIR: &str = "/work/my repo/.git/hooks";

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn script_head(s: &FakeStack) {
    s.spawner
        .on(["rev-parse", "-q", "--verify"])
        .stdout(format!("{}\n", oid_b()));
}

fn msg(message: &str) -> CommitOptions {
    CommitOptions {
        message: message.to_owned(),
        ..CommitOptions::default()
    }
}

fn status(state: SignatureState, key: Option<&str>, signer: Option<&str>) -> SignatureStatus {
    SignatureStatus {
        state,
        key: key.map(str::to_owned),
        signer: signer.map(str::to_owned),
    }
}

// CommitCli.commit argv

#[test]
fn passes_the_message_on_stdin_with_f_dash_never_in_argv() {
    let s = FakeStack::new();
    s.spawner.on(["commit"]).exit(0);
    script_head(&s);
    let message = "Subject --amend $(rm -rf /)\n\nBody \"quoted\"\n";
    let r = run(s.engine.commit.commit(&s.repo, &msg(message), &o()));
    assert_eq!(r.unwrap(), oid_b());
    assert_eq!(
        s.argvs()[0],
        argv(&["--literal-pathspecs", "commit", "-F", "-"])
    );
    assert_eq!(s.stdin_of(0), message);
    assert!(
        !s.calls()
            .iter()
            .flat_map(|c| c.args().to_vec())
            .any(|a| a.contains("Subject"))
    );
}

#[test]
fn maps_every_option_to_its_flag() {
    let s = FakeStack::new();
    s.spawner.on(["commit"]).exit(0);
    script_head(&s);
    let _ = run(s.engine.commit.commit(
        &s.repo,
        &CommitOptions {
            message: "m".to_owned(),
            amend: true,
            no_verify: true,
            sign: SignMode::Sign,
            allow_empty: true,
            author: Some(Identity::new("Zoë <x>", "z@example.com")),
            reset_author: true,
            date: Some("2020-01-02T03:04:05Z".to_owned()),
        },
        &o(),
    ));
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "commit",
            "-F",
            "-",
            "--amend",
            "--no-verify",
            "-S",
            "--allow-empty",
            "--author=Zoë x <z@example.com>",
            "--reset-author",
            "--date=2020-01-02T03:04:05Z",
        ])
    );
}

#[test]
fn signs_per_the_sign_option_true_s_false_no_gpg_sign_default_nothing() {
    let s = FakeStack::new();
    s.spawner.on(["commit"]).exit(0).times(3);
    s.spawner
        .on(["rev-parse"])
        .stdout(format!("{}\n", oid_a()))
        .times(3);
    for sign in [SignMode::Sign, SignMode::NoSign, SignMode::Default] {
        let opts = CommitOptions { sign, ..msg("m") };
        let _ = run(s.engine.commit.commit(&s.repo, &opts, &o()));
    }
    let commits: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|a| a.iter().any(|x| x == "commit"))
        .map(|a| a[4..].to_vec())
        .collect();
    assert_eq!(
        commits,
        vec![
            argv(&["-S"]),
            argv(&["--no-gpg-sign"]),
            Vec::<String>::new()
        ]
    );
}

#[test]
fn refuses_empty_messages_nul_and_reset_author_without_amend_before_spawning() {
    let s = FakeStack::new();
    let cases = [
        msg(""),
        msg(" \n\t"),
        msg("a\0b"),
        CommitOptions {
            reset_author: true,
            ..msg("m")
        },
    ];
    for opts in &cases {
        let r = run(s.engine.commit.commit(&s.repo, opts, &o()));
        assert_eq!(code(&r), "InvalidArgument");
    }
    assert!(s.calls().is_empty());
}

#[test]
fn classifies_nothing_to_commit_unmerged_files_amend_empty_and_empty_message() {
    let s = FakeStack::new();
    s.spawner
        .on(["commit"])
        .stdout("nothing to commit, working tree clean\n")
        .exit(1);
    s.spawner
        .on(["commit"])
        .stderr("error: Committing is not possible because you have unmerged files.\n")
        .exit(128);
    s.spawner
        .on(["commit"])
        .stderr("You asked to amend the most recent commit, but doing so would make\nit empty.\n")
        .exit(1);
    s.spawner
        .on(["commit"])
        .stderr("Aborting commit due to empty commit message.\n")
        .exit(1);
    s.spawner
        .on(["rev-parse", "-q", "--verify"])
        .exit(1)
        .persist();
    s.spawner.on(["config"]).exit(1).persist();
    let codes: Vec<String> = (0..4)
        .map(|_| code(&run(s.engine.commit.commit(&s.repo, &msg("m"), &o()))))
        .collect();
    assert_eq!(
        codes,
        [
            "NothingToCommit",
            "Conflict",
            "NothingToCommit",
            "InvalidArgument"
        ]
    );
}

#[test]
fn maps_a_signing_failure_to_auth_failed() {
    let s = FakeStack::new();
    s.spawner
        .on(["commit"])
        .stderr("error: gpg failed to sign the data\nfatal: failed to write commit object\n")
        .exit(128);
    let opts = CommitOptions {
        sign: SignMode::Sign,
        ..msg("m")
    };
    let r = run(s.engine.commit.commit(&s.repo, &opts, &o()));
    assert_eq!(code(&r), "AuthFailed");
}

#[test]
fn reports_hook_rejected_with_the_hook_output_when_an_enabled_commit_hook_exists() {
    let s = FakeStack::new();
    s.fs.seed([
        (format!("{HOOKS_DIR}/pre-commit"), "#!/bin/sh\nexit 1\n"),
        (format!("{HOOKS_DIR}/pre-push.sample"), ""),
    ]);
    s.fs.chmod(&format!("{HOOKS_DIR}/pre-commit"), 0o755);
    s.spawner
        .on(["commit"])
        .stderr("lint failed: 3 problems\n")
        .exit(1);
    s.spawner.on(["config", "--type=path"]).exit(1);
    let r = run(s.engine.commit.commit(&s.repo, &msg("m"), &o()));
    let e = r.expect_err("rejected");
    assert_eq!(e.code().as_str(), "HookRejected");
    assert_eq!(
        e.details().get("hookOutput").and_then(DetailValue::as_str),
        Some("lint failed: 3 problems\n")
    );
    assert_eq!(
        e.details().get("hooks"),
        Some(&DetailValue::from(vec!["pre-commit"]))
    );
    assert_eq!(e.details().exit_code(), Some(1));
}

#[test]
fn does_not_blame_skipped_hooks_with_no_verify_nor_disabled_hooks() {
    let s = FakeStack::new();
    s.fs.seed([
        (format!("{HOOKS_DIR}/pre-commit"), "x"),
        (format!("{HOOKS_DIR}/commit-msg"), "x"),
    ]);
    s.fs.chmod(&format!("{HOOKS_DIR}/pre-commit"), 0o755);
    s.fs.chmod(&format!("{HOOKS_DIR}/commit-msg"), 0o644);
    s.spawner.on(["commit"]).stderr("weird failure\n").exit(1);
    s.spawner.on(["config", "--type=path"]).exit(1);
    let opts = CommitOptions {
        no_verify: true,
        ..msg("m")
    };
    let r = run(s.engine.commit.commit(&s.repo, &opts, &o()));
    assert_eq!(code(&r), "GitFailed");
}

#[test]
fn keeps_git_failed_when_the_hooks_cannot_be_listed_or_none_exist() {
    let s = FakeStack::new();
    s.spawner.on(["commit"]).stderr("odd\n").exit(1).times(2);
    s.spawner
        .on(["config", "--type=path"])
        .stderr("fatal: bad config line 1\n")
        .exit(128);
    s.spawner.on(["config", "--type=path"]).exit(1);
    let a = run(s.engine.commit.commit(&s.repo, &msg("m"), &o()));
    let b = run(s.engine.commit.commit(&s.repo, &msg("m"), &o()));
    assert_eq!([code(&a), code(&b)], ["GitFailed", "GitFailed"]);
}

#[test]
fn fails_with_internal_when_head_is_unborn_after_a_successful_commit() {
    let s = FakeStack::new();
    s.spawner.on(["commit"]).exit(0);
    s.spawner.on(["rev-parse"]).exit(1);
    let r = run(s.engine.commit.commit(&s.repo, &msg("m"), &o()));
    assert_eq!(code(&r), "Internal");
}

// CommitCli.verify

#[test]
fn runs_verify_commit_raw_and_parses_its_stderr() {
    let s = FakeStack::new();
    s.spawner
        .on(["verify-commit"])
        .stderr(
            "[GNUPG:] NEWSIG\n[GNUPG:] GOODSIG ABCDEF0123456789 Ada <ada@example.com>\n[GNUPG:] VALIDSIG FPR123 2020-01-01\n[GNUPG:] TRUST_ULTIMATE 0 pgp\n",
        )
        .exit(0);
    let r = run(s.engine.commit.verify(&s.repo, &oid_a(), &o()));
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "verify-commit",
            "--raw",
            "--end-of-options",
            oid_a().as_str(),
        ])
    );
    assert_eq!(
        r.unwrap(),
        status(
            SignatureState::Good,
            Some("FPR123"),
            Some("Ada <ada@example.com>")
        )
    );
}

#[test]
fn reports_none_for_an_unsigned_commit_not_found_for_a_missing_one_git_failed_for_unreadable_output()
 {
    let s = FakeStack::new();
    s.spawner.on(["verify-commit"]).exit(1);
    s.spawner
        .on(["verify-commit"])
        .stderr(format!("error: {}: unable to read file.\n", oid_a()))
        .exit(1);
    s.spawner
        .on(["verify-commit"])
        .stderr("error: cannot run gpg: No such file or directory\n")
        .exit(1);
    assert_eq!(
        run(s.engine.commit.verify(&s.repo, &oid_a(), &o())).unwrap(),
        status(SignatureState::None, None, None)
    );
    let missing = run(s.engine.commit.verify(&s.repo, &oid_a(), &o()));
    assert_eq!(code(&missing), "NotFound");
    let r = run(s.engine.commit.verify(&s.repo, &oid_a(), &o()));
    assert_eq!(code(&r), "GitFailed");
}

// parseVerifyOutput

fn g(lines: &[&str]) -> String {
    lines
        .iter()
        .map(|l| format!("[GNUPG:] {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn parse_verify_output_table() {
    use SignatureState as S;
    let cases: Vec<(String, i32, SignatureStatus)> = vec![
        (
            g(&["GOODSIG K1 Ann", "TRUST_UNDEFINED 0 pgp"]),
            1,
            status(S::Untrusted, Some("K1"), Some("Ann")),
        ),
        (
            g(&["GOODSIG K1 Ann", "TRUST_NEVER 0"]),
            1,
            status(S::Untrusted, Some("K1"), Some("Ann")),
        ),
        (g(&["BADSIG K2 Bob"]), 1, status(S::Bad, Some("K2"), Some("Bob"))),
        (
            g(&["ERRSIG K3 1 8 00 1600000000 9 FPR", "NO_PUBKEY K3"]),
            1,
            status(S::MissingKey, Some("K3"), None),
        ),
        (
            g(&["ERRSIG K4 1 8 00 1600000000 4"]),
            1,
            status(S::MissingKey, Some("K4"), None),
        ),
        (
            g(&["EXPSIG K5 Cy", "VALIDSIG F5 x"]),
            1,
            status(S::Expired, Some("F5"), Some("Cy")),
        ),
        (
            g(&["EXPKEYSIG K6 Di"]),
            1,
            status(S::ExpiredKey, Some("K6"), Some("Di")),
        ),
        (
            g(&["REVKEYSIG K7 Ed"]),
            1,
            status(S::Revoked, Some("K7"), Some("Ed")),
        ),
        (g(&["GOODSIG K8"]), 0, status(S::Good, Some("K8"), None)),
        (g(&["NEWSIG"]), 1, status(S::Bad, None, None)),
        (
            "Good \"git\" signature for ada@example.com with ED25519 key SHA256:abc\n".to_owned(),
            0,
            status(S::Good, Some("SHA256:abc"), Some("ada@example.com")),
        ),
        (
            "Good \"git\" signature with ED25519 key SHA256:abc\nNo principal matched.\n"
                .to_owned(),
            1,
            status(S::Untrusted, Some("SHA256:abc"), None),
        ),
        (
            "No principal matched.\n".to_owned(),
            1,
            status(S::Untrusted, None, None),
        ),
        (
            "error: gpg.ssh.allowedSignersFile needs to be configured and exist for ssh signature verification\n".to_owned(),
            1,
            status(S::MissingKey, None, None),
        ),
        (
            "Signature verification failed: incorrect signature\n".to_owned(),
            1,
            status(S::Bad, None, None),
        ),
        (
            "Could not verify signature.\n".to_owned(),
            1,
            status(S::Bad, None, None),
        ),
        (String::new(), 0, status(S::Good, None, None)),
        (String::new(), 1, status(S::None, None, None)),
        ("\r\n".to_owned(), 1, status(S::None, None, None)),
    ];
    assert_eq!(cases.len(), 19);
    for (stderr, exit, expected) in cases {
        assert_eq!(
            parse_verify_output(exit, &stderr),
            Some(expected),
            "{stderr:?} (exit {exit})"
        );
    }
}

#[test]
fn returns_undefined_for_unrecognised_failure_output() {
    assert_eq!(parse_verify_output(1, "gpg: some new failure\n"), None);
}

#[test]
fn handles_crlf_status_lines() {
    assert_eq!(
        parse_verify_output(0, "[GNUPG:] GOODSIG K Ann\r\n[GNUPG:] TRUST_FULLY 0\r\n"),
        Some(status(SignatureState::Good, Some("K"), Some("Ann")))
    );
}
