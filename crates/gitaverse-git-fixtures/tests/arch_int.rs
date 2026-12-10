//! `arch` (Rust addition, F-196, F-199): the architecture fixtures' shop as a real repository,
//! the same commit ids on every run, the dates a caller asks for and the tags of the history.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use gitaverse_git_fixtures::arch::{
    polyglot_dir, polyglot_history, polyglot_history_at, polyglot_repo,
};
use gitaverse_git_fixtures::{GitRunOptions, IsolatedGitEnv, run_git_ok, text};
use gitaverse_kernel::ErrorCode;

fn git(env: &IsolatedGitEnv, cwd: &Path, args: &[&str]) -> String {
    let options = GitRunOptions {
        cwd: Some(cwd),
        ..GitRunOptions::new(env.env())
    };
    text(&run_git_ok(env.git_program(), args, &options).unwrap())
}

#[test]
fn the_fixture_folders_exist() {
    for v in ["v1", "v2", "v3"] {
        assert!(polyglot_dir(v).join("package.json").is_file(), "{v}");
    }
}

#[test]
fn the_history_has_the_same_three_commits_on_every_run() {
    let env = IsolatedGitEnv::new();
    let a = polyglot_history(&env, &env.root().join("a")).unwrap();
    let b = polyglot_history(&env, &env.root().join("b")).unwrap();
    assert_eq!(a, b);
    let root = env.root().join("a");
    assert_eq!(
        git(&env, &root, &["rev-list", "--reverse", "main"]),
        a.commits.join("\n")
    );
    assert_eq!(
        git(&env, &root, &["rev-parse", "v1^{commit}"]),
        a.commits[0]
    );
    assert_eq!(
        git(&env, &root, &["rev-parse", "v2^{commit}"]),
        a.commits[1]
    );
    // Each commit holds its version's tree, without the fixture's truth.
    let files = git(&env, &root, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(files.contains("docker-compose.prod.yml"));
    assert!(!files.contains("truth.json"));
    assert!(!files.contains("services/mailer"), "v3 removed the mailer");
    let v1 = git(&env, &root, &["ls-tree", "-r", "--name-only", "v1"]);
    assert!(v1.contains("services/mailer/package.json"));
    assert_eq!(git(&env, &root, &["status", "--porcelain"]), "");
}

#[test]
fn the_history_is_dated_as_asked_and_keeps_its_tags() {
    let env = IsolatedGitEnv::new();
    let root = env.root().join("dated");
    let dates = [1_760_000_000, 1_762_000_000, 1_764_000_000];
    let h = polyglot_history_at(&env, &root, dates).unwrap();
    assert_eq!(
        git(&env, &root, &["log", "--reverse", "--format=%ct", "main"]),
        "1760000000\n1762000000\n1764000000"
    );
    assert_eq!(
        git(&env, &root, &["log", "--reverse", "--format=%at", "main"]),
        "1760000000\n1762000000\n1764000000"
    );
    assert_eq!(git(&env, &root, &["tag", "--list"]), "v1\nv2");
    assert_eq!(
        git(&env, &root, &["rev-parse", "v2^{commit}"]),
        h.commits[1]
    );
    let counter = polyglot_history(&env, &env.root().join("counter")).unwrap();
    assert_ne!(h.commits, counter.commits, "the dates change the ids");
}

#[test]
fn one_version_is_one_commit_on_main() {
    let env = IsolatedGitEnv::new();
    let root = env.root().join("one");
    polyglot_repo(&env, &root, "v3").unwrap();
    assert_eq!(git(&env, &root, &["rev-list", "--count", "main"]), "1");
    assert!(root.join("services/worker/package.json").is_file());
    let err = polyglot_repo(&env, &env.root().join("bad"), "v9").unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
    let err = polyglot_repo(&env, &root, "v1").unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument, "a folder in use");
}
