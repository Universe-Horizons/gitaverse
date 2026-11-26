//! Rust-only tests of `ssh_key_files.rs` (no TS counterpart). The keys are fictional: the
//! public blobs come from throwaway ed25519 keys made for these tests, and the "private keys"
//! are built here in the OpenSSH container format around those blobs, with filler where the
//! secret part would be.

use std::path::PathBuf;

use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{FileSystemPort, Platform};
use gitaverse_testing::{FakeEnv, FakeEnvOptions, FileSystemOp, InMemoryFileSystem};

use super::*;

const BLOB_A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGRh4ld0lLv0JwXtzfNs3/SDLMJkgnwJA+g3oUXP5nBS";
const BLOB_B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAICmpblBahmW5DRLU+XdBgPkm6YokmAbJGL0X03V/6rij";

fn o() -> CallOptions {
    CallOptions::default()
}

fn encode_base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn string(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&u32::try_from(s.len()).unwrap().to_be_bytes());
    out.extend_from_slice(s);
}

/// An OpenSSH-format private key container holding the public blob `blob` (base64), with
/// filler instead of a secret.
fn openssh_private(blob: &str) -> String {
    let mut bytes = OPENSSH_MAGIC.to_vec();
    string(&mut bytes, b"none");
    string(&mut bytes, b"none");
    string(&mut bytes, b"");
    bytes.extend_from_slice(&1u32.to_be_bytes());
    string(&mut bytes, &decode_base64(blob).unwrap());
    string(&mut bytes, &[0x5a; 64]);
    let body = encode_base64(&bytes);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(70)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    format!("{OPENSSH_BEGIN}\n{}\n{OPENSSH_END}\n", lines.join("\n"))
}

fn pub_line(blob: &str, comment: &str) -> String {
    format!("ssh-ed25519 {blob} {comment}")
}

struct Setup {
    env: FakeEnv,
    fs: InMemoryFileSystem,
    dir: String,
}

fn setup() -> Setup {
    let env = FakeEnv::new();
    let fs = InMemoryFileSystem::new();
    let dir = format!("{}/.ssh", env.home_dir().to_string_lossy());
    fs.seed_dir(&dir);
    Setup { env, fs, dir }
}

fn write(fs: &InMemoryFileSystem, path: &str, text: &str) {
    smol::block_on(fs.write_file_atomic(Path::new(path), text.as_bytes(), &o())).unwrap();
}

fn inspect(s: &Setup, private: Option<&str>, public: Option<&str>) -> SshKeyFiles {
    smol::block_on(inspect_ssh_key_files(&s.fs, &s.env, private, public, &o())).unwrap()
}

fn kind(c: Option<&SshKeyFileCheck>) -> Option<SshKeyFileKind> {
    c.map(|c| c.kind)
}

/// `a` (private + .pub), `b` (private + .pub) in `~/.ssh`.
fn with_pairs() -> Setup {
    let s = setup();
    let dir = &s.dir;
    write(&s.fs, &format!("{dir}/a"), &openssh_private(BLOB_A));
    write(
        &s.fs,
        &format!("{dir}/a.pub"),
        &pub_line(BLOB_A, "fixture-a@example.com"),
    );
    write(&s.fs, &format!("{dir}/b"), &openssh_private(BLOB_B));
    write(
        &s.fs,
        &format!("{dir}/b.pub"),
        &pub_line(BLOB_B, "fixture-b@example.com"),
    );
    s
}

#[test]
fn a_matching_pair_is_two_keys_side_by_side_and_the_same_key() {
    let s = with_pairs();
    let (a, a_pub) = (format!("{}/a", s.dir), format!("{}/a.pub", s.dir));
    let r = inspect(&s, Some(&a), Some(&a_pub));
    assert_eq!(
        kind(r.private_key.as_ref()),
        Some(SshKeyFileKind::PrivateKey)
    );
    let public = r.public_key.unwrap();
    assert_eq!(public.kind, SshKeyFileKind::PublicKey);
    assert_eq!(public.key_type.as_deref(), Some("ssh-ed25519"));
    assert_eq!(public.comment.as_deref(), Some("fixture-a@example.com"));
    assert_eq!(r.sibling_public.as_deref(), Some(a_pub.as_str()));
    assert_eq!(r.sibling_private.as_deref(), Some(a.as_str()));
    assert_eq!(r.same_key, Some(true));
}

#[test]
fn halves_of_two_keys_are_not_the_same_key() {
    let s = with_pairs();
    let r = inspect(
        &s,
        Some(&format!("{}/a", s.dir)),
        Some(&format!("{}/b.pub", s.dir)),
    );
    assert_eq!(r.same_key, Some(false));
    // A key line for the public half compares the same way.
    let r = inspect(
        &s,
        Some(&format!("{}/a", s.dir)),
        Some(&format!("key::{}", pub_line(BLOB_A, "c"))),
    );
    assert_eq!(
        kind(r.public_key.as_ref()),
        Some(SshKeyFileKind::PublicKeyLine)
    );
    assert_eq!(r.same_key, Some(true));
}

#[test]
fn one_half_finds_the_other_next_to_it() {
    let s = with_pairs();
    let r = inspect(&s, None, Some(&format!("{}/b.pub", s.dir)));
    assert_eq!(r.sibling_private, Some(format!("{}/b", s.dir)));
    assert!(r.private_key.is_none());
    assert_eq!(r.same_key, None);
    let r = inspect(&s, Some(&format!("{}/b", s.dir)), None);
    assert_eq!(r.sibling_public, Some(format!("{}/b.pub", s.dir)));
    // No file next to it, or a folder there: nothing.
    write(&s.fs, &format!("{}/c.pub", s.dir), &pub_line(BLOB_A, "c"));
    s.fs.seed_dir(&format!("{}/d", s.dir));
    write(&s.fs, &format!("{}/d.pub", s.dir), &pub_line(BLOB_A, "d"));
    assert_eq!(
        inspect(&s, None, Some(&format!("{}/c.pub", s.dir))).sibling_private,
        None
    );
    assert_eq!(
        inspect(&s, None, Some(&format!("{}/d.pub", s.dir))).sibling_private,
        None
    );
}

#[test]
fn every_kind_of_file_is_told_apart() {
    let s = with_pairs();
    let dir = &s.dir;
    write(
        &s.fs,
        &format!("{dir}/config"),
        "Host *\n  IdentityFile ~/.ssh/a\n",
    );
    write(&s.fs, &format!("{dir}/huge.pub"), &"#".repeat(17 * 1024));
    let rows: [(Role, String, SshKeyFileKind); 10] = [
        (
            Role::Private,
            format!("{dir}/missing"),
            SshKeyFileKind::Missing,
        ),
        (Role::Private, dir.clone(), SshKeyFileKind::NotAFile),
        (
            Role::Private,
            "id_ed25519".into(),
            SshKeyFileKind::NotAbsolute,
        ),
        (
            Role::Private,
            format!("{dir}/a.pub"),
            SshKeyFileKind::PublicKey,
        ),
        (
            Role::Private,
            format!("{dir}/config"),
            SshKeyFileKind::NotAKey,
        ),
        (Role::Public, format!("{dir}/a"), SshKeyFileKind::PrivateKey),
        (
            Role::Public,
            format!("{dir}/config"),
            SshKeyFileKind::NotAKey,
        ),
        (
            Role::Public,
            format!("{dir}/huge.pub"),
            SshKeyFileKind::NotAKey,
        ),
        (
            Role::Public,
            pub_line(BLOB_A, "x"),
            SshKeyFileKind::PublicKeyLine,
        ),
        (
            Role::Public,
            "ssh-ed25519 not*base64".into(),
            SshKeyFileKind::NotAKey,
        ),
    ];
    for (role, value, want) in rows {
        let r = match role {
            Role::Private => inspect(&s, Some(&value), None).private_key,
            Role::Public => inspect(&s, None, Some(&value)).public_key,
        };
        assert_eq!(kind(r.as_ref()), Some(want), "{role:?} {value}");
    }
    assert_eq!(inspect(&s, Some("  "), Some("")), SshKeyFiles::default());
}

#[test]
fn pem_rsa_and_other_private_formats_are_private_keys_without_a_same_key_answer() {
    let s = with_pairs();
    let rsa = format!("{}/id_rsa", s.dir);
    write(
        &s.fs,
        &rsa,
        "-----BEGIN RSA PRIVATE KEY-----\nMIIfiller\n-----END RSA PRIVATE KEY-----\n",
    );
    let r = inspect(&s, Some(&rsa), Some(&format!("{}/a.pub", s.dir)));
    assert_eq!(
        kind(r.private_key.as_ref()),
        Some(SshKeyFileKind::PrivateKey)
    );
    assert_eq!(r.same_key, None);
    let pkcs8 = format!("{}/enc", s.dir);
    write(
        &s.fs,
        &pkcs8,
        "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIfiller\n-----END ENCRYPTED PRIVATE KEY-----\n",
    );
    let r = inspect(&s, Some(&pkcs8), None);
    assert_eq!(
        kind(r.private_key.as_ref()),
        Some(SshKeyFileKind::PrivateKey)
    );
}

#[test]
fn a_home_relative_path_is_expanded() {
    let s = with_pairs();
    let r = inspect(&s, Some("~/.ssh/a"), Some("~/.ssh/a.pub"));
    let private = r.private_key.unwrap();
    assert_eq!(private.path, format!("{}/a", s.dir));
    assert_eq!(private.kind, SshKeyFileKind::PrivateKey);
    assert_eq!(r.same_key, Some(true));
}

#[test]
fn windows_home_paths_are_expanded_with_backslashes() {
    let env = FakeEnv::with_options(FakeEnvOptions {
        platform: Some(Platform::Win32),
        home_dir: Some(PathBuf::from("C:\\Users\\Zoë")),
        ..FakeEnvOptions::default()
    });
    let fs = InMemoryFileSystem::windows();
    fs.seed_dir("C:\\Users\\Zoë\\.ssh");
    write(&fs, "C:\\Users\\Zoë\\.ssh\\id.pub", &pub_line(BLOB_A, "z"));
    let r = smol::block_on(inspect_ssh_key_files(
        &fs,
        &env,
        None,
        Some("~\\.ssh\\id.pub"),
        &o(),
    ))
    .unwrap();
    assert_eq!(r.public_key.unwrap().path, "C:\\Users\\Zoë\\.ssh\\id.pub");
}

#[test]
fn private_content_never_appears_in_the_result() {
    let s = with_pairs();
    let text = openssh_private(BLOB_A);
    let r = inspect(
        &s,
        Some(&format!("{}/a", s.dir)),
        Some(&format!("{}/a.pub", s.dir)),
    );
    let debug = format!("{r:?}");
    let json = serde_json::to_string(&r).unwrap();
    for line in text.lines().filter(|l| !l.starts_with("-----")) {
        assert!(!debug.contains(line), "{line}");
        assert!(!json.contains(line), "{line}");
    }
    assert!(!debug.contains(BLOB_A), "not even the public blob");
}

#[test]
fn read_failures_are_unreadable_but_cancellation_stops() {
    let s = with_pairs();
    let a = format!("{}/a", s.dir);
    s.fs.fail_next(FileSystemOp::ReadText, ErrorCode::Io);
    assert_eq!(
        kind(inspect(&s, Some(&a), None).private_key.as_ref()),
        Some(SshKeyFileKind::Unreadable)
    );
    s.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert_eq!(
        kind(inspect(&s, Some(&a), None).private_key.as_ref()),
        Some(SshKeyFileKind::Unreadable)
    );
    s.fs.fail_next(FileSystemOp::Stat, AppError::cancelled());
    let r = smol::block_on(inspect_ssh_key_files(&s.fs, &s.env, Some(&a), None, &o()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = smol::block_on(inspect_ssh_key_files(
        &s.fs,
        &s.env,
        Some(&a),
        None,
        &CallOptions::with_cancel(cancel),
    ));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn base64_and_the_container_reader_refuse_malformed_input() {
    assert_eq!(decode_base64("YWJj").as_deref(), Some(&b"abc"[..]));
    assert_eq!(decode_base64("YWI=").as_deref(), Some(&b"ab"[..]));
    assert_eq!(decode_base64("YQ").as_deref(), Some(&b"a"[..]));
    assert_eq!(decode_base64("Y"), None);
    assert_eq!(decode_base64("YW*j"), None);
    assert_eq!(decode_base64("YQ==="), None);
    assert_eq!(openssh_public_blob("no key here"), None);
    assert_eq!(
        openssh_public_blob(&format!("{OPENSSH_BEGIN}\nAAAA\n{OPENSSH_END}")),
        None
    );
    assert_eq!(
        openssh_public_blob(&openssh_private(BLOB_A)),
        decode_base64(BLOB_A)
    );
}
