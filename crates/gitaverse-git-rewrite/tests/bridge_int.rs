//! The generated bridge script and `sh_quote` under a real POSIX shell. Port of
//! `rewrite/bridge.int.test.ts` (POSIX only, as in TypeScript). These tests run real
//! processes (`/bin/sh`), so they carry the `real-git` marker like every real-process test.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test helpers fail like assertions; plain emptiness assertions as in TS"
)]
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use gitaverse_domain::{ObjectFormat, Oid, RepoId, RepoPath, RepositoryInfo};
use gitaverse_git_fixtures::real_os::RealFileSystem;
use gitaverse_git_rewrite::{RenderedRebaseTodo, SequenceEditorBridge, sh_quote};
use gitaverse_kernel::CallOptions;
use gitaverse_ports::Platform;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

struct Fixture {
    root: tempfile::TempDir,
    repo: RepositoryInfo,
    bridge: SequenceEditorBridge,
}

fn fixture() -> Fixture {
    let root = tempfile::Builder::new()
        .prefix("gitaverse bridge it's-")
        .tempdir()
        .unwrap();
    let git_dir = root.path().join(".git");
    std::fs::create_dir_all(git_dir.join("rebase-merge")).unwrap();
    let path = |p: &Path| RepoPath::parse(&p.to_string_lossy()).unwrap();
    let repo = RepositoryInfo {
        id: RepoId::parse("bridge").unwrap(),
        worktree: Some(path(root.path())),
        git_dir: path(&git_dir),
        common_dir: path(&git_dir),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    };
    Fixture {
        bridge: SequenceEditorBridge::new(Arc::new(RealFileSystem), Platform::Linux),
        root,
        repo,
    }
}

fn a() -> Oid {
    Oid::parse(&"a".repeat(40)).unwrap()
}

fn b() -> Oid {
    Oid::parse(&"b".repeat(40)).unwrap()
}

fn rebase_merge(f: &Fixture) -> PathBuf {
    f.root.path().join(".git").join("rebase-merge")
}

/// git runs editors as: `sh -c '<editor> "$@"' '<editor>' <file>`.
fn run_editor(value: &str, file: &Path) {
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{value} \"$@\""))
        .arg(value)
        .arg(file)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .status()
        .unwrap();
    assert!(status.success(), "editor failed: {status}");
}

fn prepare(
    f: &Fixture,
    text: &str,
    messages: Vec<(Oid, String)>,
) -> std::collections::BTreeMap<String, String> {
    let todo = RenderedRebaseTodo {
        text: text.to_owned(),
        messages,
    };
    smol::block_on(
        f.bridge
            .prepare(&f.repo, &todo, None, &CallOptions::default()),
    )
    .unwrap()
    .env
}

#[test]
#[ignore = "real-git"]
fn seq_mode_replaces_the_todo_git_proposes() {
    let f = fixture();
    let env = prepare(
        &f,
        &format!("pick {}\nbreak\n", a()),
        vec![(b(), "msg for b\n".to_owned())],
    );
    let todo_file = rebase_merge(&f).join("git-rebase-todo");
    std::fs::write(&todo_file, "pick 123 proposed by git\n# help\n").unwrap();
    run_editor(&env["GIT_SEQUENCE_EDITOR"], &todo_file);
    assert_eq!(
        std::fs::read_to_string(&todo_file).unwrap(),
        format!("pick {}\nbreak\n", a())
    );
}

#[test]
#[ignore = "real-git"]
fn msg_mode_supplies_the_message_of_the_last_replayed_commit() {
    let (a, b) = (a(), b());
    let rows = [
        (format!("pick {a} a\nreword {b} b\n"), "msg for b\n"),
        (format!("pick {a} a\nfixup -c {b} b\n"), "msg for b\n"),
        (format!("pick {b} b\nexec make\n"), "msg for b\n"),
        (format!("pick {b} b\npick {a} a\n"), "original\n"),
        (
            format!("reword {b}\nlabel x\nmerge -C {a} x\n"),
            "original\n",
        ),
        ("merge x\n".to_owned(), "original\n"),
        (String::new(), "original\n"),
    ];
    for (done, expected) in rows {
        let f = fixture();
        let env = prepare(&f, "break\n", vec![(b.clone(), "msg for b\n".to_owned())]);
        std::fs::write(rebase_merge(&f).join("done"), &done).unwrap();
        let msg_file = f.root.path().join(".git").join("COMMIT_EDITMSG");
        std::fs::write(&msg_file, "original\n").unwrap();
        run_editor(&env["GIT_EDITOR"], &msg_file);
        assert_eq!(
            std::fs::read_to_string(&msg_file).unwrap(),
            expected,
            "done {done:?}"
        );
    }
}

#[test]
#[ignore = "real-git"]
fn msg_mode_without_a_done_file_leaves_the_message_alone() {
    let f = fixture();
    let env = prepare(&f, "break\n", vec![]);
    let _ = std::fs::remove_file(rebase_merge(&f).join("done"));
    let msg_file = f.root.path().join(".git").join("MERGE_MSG");
    std::fs::write(&msg_file, "keep\n").unwrap();
    run_editor(&env["GIT_EDITOR"], &msg_file);
    assert_eq!(std::fs::read_to_string(&msg_file).unwrap(), "keep\n");
}

#[test]
#[ignore = "real-git"]
fn sh_quote_survives_any_string_under_sh() {
    let mut runner = TestRunner::new(Config::with_cases(60));
    let strings =
        prop::collection::vec(any::<char>().prop_filter("no NUL", |c| *c != '\0'), 0..=40)
            .prop_map(|cs| cs.into_iter().collect::<String>());
    runner
        .run(&strings, |s| {
            let out = Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("printf '%s' {}", sh_quote(&s)))
                .output()
                .unwrap();
            prop_assert_eq!(String::from_utf8_lossy(&out.stdout), s);
            Ok(())
        })
        .unwrap();
}
