//! Port of `ssh-keys.test.ts`.

use std::sync::Arc;

use gitaverse_kernel::CancellationToken;
use gitaverse_testing::{FakeEnv, FileSystemOp, InMemoryFileSystem};
use proptest::prelude::*;

use super::*;
use crate::js::base64_encode;

// Public keys generated with ssh-keygen; fingerprints as printed by `ssh-keygen -l -E sha256`.
pub(crate) const ED: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGv7sa9zHp6ERWjNzQutNUKYCsqr8eJRePRccirihRot";
pub(crate) const ED_FPR: &str = "SHA256:erzVgcSEG42x5lyXezxGIfDE6iOTAxWFN0Y+d8kGx6c";
const ECDSA: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBNyv3znHEww+hchpjJGQ2BPLElu9q8Shg9x5Dx+eAf3DBoKo42xogqXZSiXxisGxkT92mt6nDfXu7U5Tc3pr+F8=";
const ECDSA_FPR: &str = "SHA256:dlq/uh2QU6VUx99/aywKIwAjRcgb+8W2csj+NgVgQ60";
const DIR: &str = "/home/test/.ssh";

fn key_of(line: &str) -> &str {
    line.split(' ').nth(1).unwrap_or("")
}

/// An OpenSSH private key file with only the header the detector looks at.
fn openssh_private(cipher: &str) -> String {
    let field = |s: &str| {
        let mut b = u32::try_from(s.len()).unwrap().to_be_bytes().to_vec();
        b.extend_from_slice(s.as_bytes());
        b
    };
    let mut body = b"openssh-key-v1\0".to_vec();
    body.extend(field(cipher));
    body.extend(field("none"));
    body.extend(field(""));
    let b64 = base64_encode(&body);
    let wrapped: Vec<String> = b64
        .as_bytes()
        .chunks(70)
        .map(|c| String::from_utf8(c.to_vec()).unwrap())
        .collect();
    format!(
        "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----\n",
        wrapped.join("\n")
    )
}

fn none() -> CallOptions {
    CallOptions::default()
}

// --- fingerprintOf -----------------------------------------------------------------------

#[test]
fn matches_ssh_keygen_for_ed25519_and_ecdsa() {
    assert_eq!(fingerprint_of(key_of(ED)).as_deref(), Some(ED_FPR));
    assert_eq!(fingerprint_of(key_of(ECDSA)).as_deref(), Some(ECDSA_FPR));
}

#[test]
fn refuses_non_base64() {
    assert_eq!(fingerprint_of(""), None);
    assert_eq!(fingerprint_of("not base64!"), None);
    assert_eq!(fingerprint_of("abc$"), None);
    assert_eq!(fingerprint_of("abc==="), None);
}

// --- parsePubFile ------------------------------------------------------------------------

#[test]
fn parses_type_key_and_comment_spaces_in_the_comment_kept() {
    assert_eq!(
        parse_pub_file(&format!("{ED} golden key @ laptop\n")),
        Some(ParsedPublicKey {
            key_type: "ssh-ed25519".to_owned(),
            key: key_of(ED).to_owned(),
            comment: "golden key @ laptop".to_owned(),
        })
    );
}

#[test]
fn accepts_a_key_without_comment_crlf_bom_blank_and_hash_lines() {
    let p = parse_pub_file(&format!("\u{feff}\r\n# note\r\n\r\n{ED}\r\n")).unwrap();
    assert_eq!(p.key_type, "ssh-ed25519");
    assert_eq!(p.comment, "");
}

#[test]
fn uses_only_the_first_key_line() {
    let p = parse_pub_file(&format!("{ED} one\n{ECDSA} two\n")).unwrap();
    assert_eq!(p.comment, "one");
}

#[test]
fn rejects() {
    let options = format!("command=\"x\" {ED}");
    for (label, text) in [
        ("empty", ""),
        ("only comments", "# a\n# b\n"),
        ("one token", "ssh-ed25519"),
        ("unknown type", "foo AAAA"),
        ("options prefix (authorized_keys line)", options.as_str()),
        ("bad base64", "ssh-ed25519 !!!!"),
        ("private key", "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n"),
    ] {
        assert_eq!(parse_pub_file(text), None, "{label}");
    }
}

#[test]
fn a_comment_holding_a_line_separator_fails_like_the_regular_expression() {
    // Rust-only: `.` does not match U+2028, so TS rejected such a line.
    assert_eq!(parse_pub_file(&format!("{ED} a\u{2028}b")), None);
    assert_eq!(
        parse_pub_file(&format!("{ED}\u{2028}b")).map(|p| p.comment),
        Some("b".to_owned())
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn parse_pub_file_never_panics_on_arbitrary_text(text in "(?s).{0,300}") {
        let _ = parse_pub_file(&text);
    }

    #[test]
    fn is_private_key_encrypted_never_panics_on_arbitrary_text(text in "(?s).{0,300}") {
        let _ = is_private_key_encrypted(&text);
        let _ = is_private_key_encrypted(&format!("{OPENSSH_BEGIN}\n{text}\n{OPENSSH_END}"));
    }
}

// --- isPrivateKeyEncrypted ---------------------------------------------------------------

#[test]
fn reads_the_cipher_of_an_openssh_key() {
    assert_eq!(
        is_private_key_encrypted(&openssh_private("none")),
        Some(false)
    );
    assert_eq!(
        is_private_key_encrypted(&openssh_private("aes256-ctr")),
        Some(true)
    );
    assert_eq!(
        is_private_key_encrypted(&openssh_private("chacha20-poly1305@openssh.com")),
        Some(true)
    );
}

#[test]
fn knows_pem_and_pkcs8() {
    assert_eq!(
        is_private_key_encrypted(
            "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\nabc\n-----END RSA PRIVATE KEY-----"
        ),
        Some(true)
    );
    assert_eq!(
        is_private_key_encrypted(
            "-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----"
        ),
        Some(false)
    );
    assert_eq!(
        is_private_key_encrypted(
            "-----BEGIN EC PRIVATE KEY-----\nMHc\n-----END EC PRIVATE KEY-----"
        ),
        Some(false)
    );
    assert_eq!(
        is_private_key_encrypted(
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIF\n-----END ENCRYPTED PRIVATE KEY-----"
        ),
        Some(true)
    );
    assert_eq!(
        is_private_key_encrypted("-----BEGIN PRIVATE KEY-----\nMIIF\n-----END PRIVATE KEY-----"),
        Some(false)
    );
}

#[test]
fn is_none_for_what_it_does_not_understand() {
    assert_eq!(
        is_private_key_encrypted("PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: none\n"),
        None
    );
    assert_eq!(is_private_key_encrypted(""), None);
    assert_eq!(
        is_private_key_encrypted(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n!!!!\n-----END OPENSSH PRIVATE KEY-----"
        ),
        None
    );
    let mut huge = b"openssh-key-v1\0".to_vec();
    huge.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    assert_eq!(
        is_private_key_encrypted(&format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----",
            base64_encode(&huge)
        )),
        None
    );
}

// --- joinNative --------------------------------------------------------------------------

#[test]
fn joins_with_the_platform_separator_without_doubling() {
    assert_eq!(
        join_native(Platform::Linux, &["/home/a/", ".ssh", "id"]),
        "/home/a/.ssh/id"
    );
    assert_eq!(
        join_native(Platform::Win32, &["C:\\Users\\a\\", ".ssh", "id"]),
        "C:\\Users\\a\\.ssh\\id"
    );
    assert_eq!(join_native(Platform::Linux, &["/", "x"]), "/x");
}

// --- listSshKeys -------------------------------------------------------------------------

fn list(fs: &InMemoryFileSystem, env: &FakeEnv, opts: &CallOptions) -> Result<Vec<SshKeyInfo>> {
    smol::block_on(list_ssh_keys(fs, env, opts))
}

#[test]
fn is_empty_when_ssh_does_not_exist() {
    let r = list(&InMemoryFileSystem::new(), &FakeEnv::new(), &none());
    assert_eq!(r.unwrap(), []);
}

#[test]
fn lists_key_pairs_sorted_by_name_with_fingerprint_private_key_presence_and_protection() {
    let fs = InMemoryFileSystem::new();
    fs.seed([
        (
            format!("{DIR}/id_ed25519.pub"),
            format!("{ED} golden@example\n"),
        ),
        (format!("{DIR}/id_ed25519"), openssh_private("aes256-ctr")),
        (format!("{DIR}/a_ecdsa.pub"), format!("{ECDSA}\n")),
        (format!("{DIR}/a_ecdsa"), openssh_private("none")),
        (format!("{DIR}/lonely.pub"), format!("{ED} lonely\n")),
    ]);
    let keys = list(&fs, &FakeEnv::new(), &none()).unwrap();
    let summary: Vec<(&str, &str, bool, Option<bool>)> = keys
        .iter()
        .map(|k| {
            (
                k.name.as_str(),
                k.fingerprint.as_str(),
                k.has_private_key,
                k.encrypted,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("a_ecdsa", ECDSA_FPR, true, Some(false)),
            ("id_ed25519", ED_FPR, true, Some(true)),
            ("lonely", ED_FPR, false, None),
        ]
    );
    let first = &keys[1];
    assert_eq!(first.path, PathBuf::from(format!("{DIR}/id_ed25519")));
    assert_eq!(
        first.public_path,
        PathBuf::from(format!("{DIR}/id_ed25519.pub"))
    );
    assert_eq!(first.key_type, "ssh-ed25519");
    assert_eq!(first.comment, "golden@example");
    assert_eq!(first.public_key, format!("{ED} golden@example"));
}

#[test]
fn skips_malformed_oversized_and_non_pub_files_directories_named_pub() {
    let fs = InMemoryFileSystem::new();
    fs.seed([
        (format!("{DIR}/bad.pub"), "garbage\n".to_owned()),
        (
            format!("{DIR}/huge.pub"),
            format!("{ED} {}\n", "x".repeat(20000)),
        ),
        (format!("{DIR}/ok.pub"), format!("{ED}\n")),
        (format!("{DIR}/known_hosts"), "x".to_owned()),
        (format!("{DIR}/config"), "Host *\n".to_owned()),
        (format!("{DIR}/.pub"), format!("{ED}\n")),
    ]);
    fs.seed_dir(&format!("{DIR}/dir.pub"));
    let names: Vec<String> = list(&fs, &FakeEnv::new(), &none())
        .unwrap()
        .into_iter()
        .map(|k| k.name)
        .collect();
    assert_eq!(names, ["ok"]);
}

#[test]
fn handles_crlf_pub_files_and_unicode_names_and_comments() {
    let fs = InMemoryFileSystem::new();
    fs.seed([(
        format!("{DIR}/clé 日本.pub"),
        format!("{ED} Álvaro@ünï\r\n"),
    )]);
    let keys = list(&fs, &FakeEnv::new(), &none()).unwrap();
    assert_eq!(keys[0].name, "clé 日本");
    assert_eq!(keys[0].comment, "Álvaro@ünï");
}

#[test]
fn does_not_inspect_an_oversized_private_key() {
    let fs = InMemoryFileSystem::new();
    fs.seed([
        (format!("{DIR}/k.pub"), format!("{ED}\n")),
        (format!("{DIR}/k"), "x".repeat(300 * 1024)),
    ]);
    let keys = list(&fs, &FakeEnv::new(), &none()).unwrap();
    assert!(keys[0].has_private_key);
    assert_eq!(keys[0].encrypted, None);
}

#[test]
fn follows_a_symlinked_pub() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/elsewhere/real.pub", format!("{ED}\n"))]);
    fs.seed_dir(DIR);
    fs.symlink(&format!("{DIR}/link.pub"), "/elsewhere/real.pub");
    let names: Vec<String> = list(&fs, &FakeEnv::new(), &none())
        .unwrap()
        .into_iter()
        .map(|k| k.name)
        .collect();
    assert_eq!(names, ["link"]);
}

#[test]
fn works_with_windows_paths() {
    let env = FakeEnv::for_platform(Platform::Win32);
    let fs = InMemoryFileSystem::windows();
    fs.seed([("C:\\Users\\test\\.ssh\\id_ed25519.pub", format!("{ED} w\n"))]);
    let keys = list(&fs, &env, &none()).unwrap();
    assert_eq!(
        keys[0].public_path,
        PathBuf::from("C:\\Users\\test\\.ssh\\id_ed25519.pub")
    );
}

#[test]
fn propagates_a_listing_failure_other_than_not_found_and_cancellation() {
    let fs = InMemoryFileSystem::new();
    fs.fail_next(FileSystemOp::ReadDir, ErrorCode::Io);
    let e = list(&fs, &FakeEnv::new(), &none()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    let token = CancellationToken::new();
    token.cancel();
    let fs2 = InMemoryFileSystem::new();
    fs2.seed([(format!("{DIR}/a.pub"), format!("{ED}\n"))]);
    let c = list(&fs2, &FakeEnv::new(), &CallOptions::with_cancel(token)).unwrap_err();
    assert_eq!(c.code(), ErrorCode::Cancelled);
}

#[test]
fn skips_a_key_whose_file_cannot_be_read_but_lists_the_others() {
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed([
        (format!("{DIR}/a.pub"), format!("{ED}\n")),
        (format!("{DIR}/b.pub"), format!("{ECDSA}\n")),
    ]);
    fs.fail_next(FileSystemOp::ReadText, ErrorCode::Io);
    let names: Vec<String> = list(&fs, &FakeEnv::new(), &none())
        .unwrap()
        .into_iter()
        .map(|k| k.name)
        .collect();
    assert_eq!(names, ["b"]);
}
