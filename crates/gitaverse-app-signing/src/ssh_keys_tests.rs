//! Port of `ssh-keys.test.ts`.

use std::path::PathBuf;

use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{FileSystemPort, Platform};
use gitaverse_testing::{FakeEnv, FakeEnvOptions, FileSystemOp, InMemoryFileSystem};

use super::*;

const BLOB: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOnePieceOfTestKeyMaterial1111111111111111";

fn pub_key(c: &str) -> String {
    format!("ssh-ed25519 {BLOB} {c}\n")
}

fn o() -> CallOptions {
    CallOptions::default()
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

fn list(fs: &InMemoryFileSystem, env: &FakeEnv) -> Result<Vec<SshPublicKey>> {
    smol::block_on(list_ssh_public_keys(fs, env, &o()))
}

fn names(r: &Result<Vec<SshPublicKey>>) -> Vec<String> {
    r.as_ref().unwrap().iter().map(|k| k.name.clone()).collect()
}

// --- parsePubFile ---

#[test]
fn takes_the_first_key_line_skipping_comments_and_blanks() {
    assert_eq!(
        parse_pub_file(
            "/p/id.pub",
            "id",
            &format!("# hi\n\n{}", pub_key("me@host"))
        ),
        Some(SshPublicKey {
            path: "/p/id.pub".into(),
            name: "id".into(),
            key_type: "ssh-ed25519".into(),
            key: BLOB.into(),
            comment: "me@host".into(),
            public_key: format!("ssh-ed25519 {BLOB} me@host"),
            private_key: None,
        })
    );
}

#[test]
fn has_no_comment_suffix_without_a_comment_and_rejects_garbage() {
    assert_eq!(
        parse_pub_file("p", "n", &format!("ssh-ed25519 {BLOB}\r\n"))
            .unwrap()
            .public_key,
        format!("ssh-ed25519 {BLOB}")
    );
    assert_eq!(parse_pub_file("p", "n", "garbage"), None);
    assert_eq!(parse_pub_file("p", "n", ""), None);
    assert_eq!(
        parse_pub_file("p", "n", "-----BEGIN OPENSSH PRIVATE KEY-----"),
        None
    );
}

// --- listSshPublicKeys ---

#[test]
fn lists_only_pub_files_sorted_and_ignores_private_keys_directories_and_junk() {
    let Setup { env, fs, dir } = setup();
    write(&fs, &format!("{dir}/id_rsa.pub"), &pub_key("rsa"));
    write(&fs, &format!("{dir}/id_ed25519.pub"), &pub_key("ed"));
    write(
        &fs,
        &format!("{dir}/id_ed25519"),
        "-----BEGIN OPENSSH PRIVATE KEY-----\n",
    );
    write(
        &fs,
        &format!("{dir}/known_hosts"),
        "github.com ssh-ed25519 AAAA\n",
    );
    write(&fs, &format!("{dir}/broken.pub"), "not a key");
    write(&fs, &format!("{dir}/empty.pub"), "");
    fs.seed_dir(&format!("{dir}/folder.pub"));
    let r = list(&fs, &env).unwrap();
    let got: Vec<(&str, &str)> = r
        .iter()
        .map(|k| (k.name.as_str(), k.comment.as_str()))
        .collect();
    assert_eq!(got, [("id_ed25519", "ed"), ("id_rsa", "rsa")]);
    assert_eq!(r[0].path, format!("{dir}/id_ed25519.pub"));
}

#[test]
fn answers_an_empty_list_when_ssh_does_not_exist() {
    let env = FakeEnv::new();
    assert_eq!(list(&InMemoryFileSystem::new(), &env).unwrap(), Vec::new());
}

#[test]
fn skips_oversized_files() {
    let Setup { env, fs, dir } = setup();
    write(
        &fs,
        &format!("{dir}/huge.pub"),
        &(pub_key("me@host") + &"#".repeat(20_000)),
    );
    write(&fs, &format!("{dir}/ok.pub"), &pub_key("me@host"));
    assert_eq!(names(&list(&fs, &env)), ["ok"]);
}

#[test]
fn works_with_windows_paths_spaces_and_unicode_in_the_home_directory() {
    let env = FakeEnv::with_options(FakeEnvOptions {
        platform: Some(Platform::Win32),
        home_dir: Some(PathBuf::from("C:\\Users\\Zoë Müller")),
        ..FakeEnvOptions::default()
    });
    let fs = InMemoryFileSystem::windows();
    fs.seed_dir("C:\\Users\\Zoë Müller\\.ssh");
    write(
        &fs,
        "C:\\Users\\Zoë Müller\\.ssh\\id_ed25519.pub",
        &pub_key("me@host"),
    );
    let r = list(&fs, &env).unwrap();
    assert_eq!(r[0].path, "C:\\Users\\Zoë Müller\\.ssh\\id_ed25519.pub");
}

#[test]
fn propagates_directory_errors_other_than_not_found() {
    let Setup { env, fs, .. } = setup();
    fs.fail_next(FileSystemOp::ReadDir, ErrorCode::Io);
    assert_eq!(list(&fs, &env).unwrap_err().code(), ErrorCode::Io);
}

#[test]
fn skips_a_file_that_cannot_be_read_but_stops_on_cancellation() {
    let Setup { env, fs, dir } = setup();
    write(&fs, &format!("{dir}/a.pub"), &pub_key("a"));
    write(&fs, &format!("{dir}/b.pub"), &pub_key("b"));
    fs.fail_next(FileSystemOp::ReadText, ErrorCode::Io);
    assert_eq!(names(&list(&fs, &env)), ["b"]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let c = smol::block_on(list_ssh_public_keys(
        &fs,
        &env,
        &CallOptions::with_cancel(cancel),
    ));
    assert_eq!(c.unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn stops_when_a_stat_reports_cancelled() {
    let Setup { env, fs, dir } = setup();
    write(&fs, &format!("{dir}/a.pub"), &pub_key("a"));
    fs.fail_next(FileSystemOp::Stat, AppError::cancelled());
    assert_eq!(list(&fs, &env).unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn stops_when_a_read_times_out_and_skips_a_failing_stat() {
    // Not in TS: the Timeout branch of the read and the skip branch of the stat.
    let Setup { env, fs, dir } = setup();
    write(&fs, &format!("{dir}/a.pub"), &pub_key("a"));
    write(&fs, &format!("{dir}/b.pub"), &pub_key("b"));
    fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert_eq!(names(&list(&fs, &env)), ["b"]);
    fs.fail_next(FileSystemOp::ReadText, ErrorCode::Timeout);
    assert_eq!(list(&fs, &env).unwrap_err().code(), ErrorCode::Timeout);
}

#[test]
fn names_the_private_key_next_to_each_pub_file() {
    // Not in TS: the private key next to the `.pub` (Rust addition).
    let Setup { env, fs, dir } = setup();
    write(&fs, &format!("{dir}/id_ed25519.pub"), &pub_key("a"));
    write(
        &fs,
        &format!("{dir}/id_ed25519"),
        "-----BEGIN OPENSSH PRIVATE KEY-----\n",
    );
    write(&fs, &format!("{dir}/lonely.pub"), &pub_key("b"));
    write(&fs, &format!("{dir}/folder.pub"), &pub_key("c"));
    fs.seed_dir(&format!("{dir}/folder"));
    let r = list(&fs, &env).unwrap();
    let got: Vec<(&str, Option<&str>)> = r
        .iter()
        .map(|k| (k.name.as_str(), k.private_key.as_deref()))
        .collect();
    let private = format!("{dir}/id_ed25519");
    assert_eq!(
        got,
        [
            ("folder", None),
            ("id_ed25519", Some(private.as_str())),
            ("lonely", None)
        ]
    );
}
