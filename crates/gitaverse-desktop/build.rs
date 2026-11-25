//! Build script of `gitaverse-desktop` (Rust addition, F-148 "What's new"): builds the
//! changelog and the commit into the binary.
//!
//! - `GITAVERSE_CHANGELOG`: the path of the repository's `CHANGELOG.md` (an empty file in
//!   `OUT_DIR` when the source has none), read with `include_str!`.
//! - `GITAVERSE_BUILD_COMMIT`: the commit, 12 hex digits. A packager building from a source
//!   tarball sets the environment variable of that name (7 to 64 hex digits); otherwise
//!   `git rev-parse` answers; without git it is empty.
//!
//! The script runs again when the changelog changes and when a commit, pull or checkout moves
//! `HEAD` (its file, its reflog, the branch it points to and `packed-refs`; the reflog also
//! catches a commit after `git gc` packed the branch's ref), so `make update` embeds the new
//! notes. git is asked only when the source tree is the top of its repository, so a tarball
//! unpacked inside some other repository does not embed that one's commit. Only the standard
//! library is used.

#![allow(
    clippy::print_stdout,
    reason = "a build script talks to Cargo through standard output"
)]

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn is_hex(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `git -C <root> <args>`, its trimmed output when it succeeded.
fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// A path `git rev-parse --git-path` printed, made absolute.
fn git_path(root: &Path, name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(git(root, &["rev-parse", "--git-path", name])?);
    let path = if path.is_absolute() {
        path
    } else {
        root.join(path)
    };
    path.exists().then_some(path)
}

/// `root` is the top of the repository git finds from it (not a folder inside another one).
fn is_toplevel(root: &Path) -> bool {
    let Some(top) = git(root, &["rev-parse", "--show-toplevel"]) else {
        return false;
    };
    match (PathBuf::from(top).canonicalize(), root.canonicalize()) {
        (Ok(top), Ok(root)) => top == root,
        _ => true,
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=GITAVERSE_BUILD_COMMIT");
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let root = manifest.join("..").join("..");

    let changelog = root.join("CHANGELOG.md");
    let changelog = if changelog.is_file() {
        let changelog = changelog.canonicalize().unwrap_or(changelog);
        println!("cargo:rerun-if-changed={}", changelog.display());
        changelog
    } else {
        let empty = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default()).join("CHANGELOG.md");
        if let Err(e) = std::fs::write(&empty, "") {
            println!("cargo:warning=could not write an empty changelog: {e}");
        }
        empty
    };

    let packaged = env::var("GITAVERSE_BUILD_COMMIT")
        .ok()
        .map(|c| c.trim().to_ascii_lowercase())
        .filter(|c| is_hex(c, 7, 64));
    let commit = match packaged {
        Some(c) => c,
        None => match git(&root, &["rev-parse", "--short=12", "HEAD"]) {
            Some(c) if is_hex(&c, 7, 64) && is_toplevel(&root) => {
                // A commit, pull or checkout moves HEAD, the branch it points to or packed-refs,
                // and always adds a line to HEAD's reflog.
                let mut watched = vec![
                    git_path(&root, "HEAD"),
                    git_path(&root, "logs/HEAD"),
                    git_path(&root, "packed-refs"),
                ];
                if let Some(head_ref) = git(&root, &["symbolic-ref", "-q", "HEAD"]) {
                    watched.push(git_path(&root, &head_ref));
                }
                for path in watched.into_iter().flatten() {
                    println!("cargo:rerun-if-changed={}", path.display());
                }
                c
            }
            _ => String::new(),
        },
    };

    println!("cargo:rustc-env=GITAVERSE_BUILD_COMMIT={commit}");
    println!(
        "cargo:rustc-env=GITAVERSE_CHANGELOG={}",
        changelog.display()
    );
}
