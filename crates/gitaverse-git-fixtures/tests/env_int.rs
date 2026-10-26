//! Port of `packages/git-fixtures/src/env.int.test.ts`: the isolated environment
//! (`gitaverse_test_support::git_env::IsolatedGitEnv`, re-exported here) against real git.
//!
//! TypeScript plants variables in `process.env` around each test. Rust cannot do that safely
//! (`set_var` is `unsafe` and would race with the other test threads), so those tests re-run a
//! `child_*` test of this binary in a child process with the planted environment
//! ([`common::run_child`]); the child halves do nothing in the normal run.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use common::{exists, in_child, run_child};
use gitaverse_git_fixtures::{
    CommitOptions, GitRunOptions, IsolatedGitEnv, IsolatedGitEnvOptions, RepoFixture,
    RepoFixtureOptions, remove_with_retry, run_git, text,
};

fn git_in_home(env: &IsolatedGitEnv, args: &[&str]) -> String {
    let r = run_git(
        env.git_program(),
        args,
        &GitRunOptions {
            cwd: Some(env.home()),
            ..GitRunOptions::new(env.env())
        },
    )
    .unwrap();
    text(&r)
}

fn one_commit(env: &IsolatedGitEnv) -> gitaverse_git_fixtures::Repo {
    RepoFixture::in_env(env)
        .commit("a", CommitOptions::with_files([("f", "1")]))
        .build()
        .unwrap()
}

fn log_one(env: &IsolatedGitEnv, repo: &Path, format: &str) -> String {
    let arg = format!("--format={format}");
    let r = run_git(
        env.git_program(),
        &["log", "-1", &arg],
        &GitRunOptions {
            cwd: Some(repo),
            ..GitRunOptions::new(env.env())
        },
    )
    .unwrap();
    text(&r)
}

#[test]
#[ignore = "real-git"]
fn ignores_a_planted_gitconfig_with_user_name_and_core_autocrlf() {
    let fake_home = tempfile::Builder::new()
        .prefix("fx-planted-")
        .tempdir()
        .unwrap();
    std::fs::write(
        fake_home.path().join(".gitconfig"),
        "[user]\n\tname = Planted Person\n\temail = planted@evil.example\n[core]\n\tautocrlf = true\n\tfsmonitor = true\n",
    )
    .unwrap();
    std::fs::create_dir_all(fake_home.path().join("xdg/git")).unwrap();
    std::fs::write(
        fake_home.path().join("xdg/git/config"),
        "[user]\n\tname = Planted XDG\n",
    )
    .unwrap();
    let xdg = fake_home.path().join("xdg");
    run_child(
        "child_ignores_a_planted_gitconfig",
        &[
            ("HOME", fake_home.path().as_os_str()),
            ("XDG_CONFIG_HOME", xdg.as_os_str()),
        ],
        &[],
    );
}

#[test]
#[ignore = "real-git"]
fn child_ignores_a_planted_gitconfig() {
    if !in_child() {
        return;
    }
    let fake_home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(
        fake_home.join(".gitconfig").is_file(),
        "the parent planted it"
    );
    let env = IsolatedGitEnv::new();
    assert_ne!(env.home(), fake_home);
    assert_eq!(
        git_in_home(&env, &["config", "--get", "user.name"]),
        "Fixture User"
    );
    assert_eq!(
        git_in_home(&env, &["config", "--get", "core.autocrlf"]),
        "false"
    );
    let origins = git_in_home(&env, &["config", "--list", "--show-origin"]);
    assert!(!origins.contains("Planted"));
    assert!(!origins.contains(fake_home.to_string_lossy().as_ref()));
    let prefix = format!("file:{}", env.home().join(".gitconfig").display());
    for line in origins.split('\n') {
        assert!(line.starts_with(&prefix), "{line}");
    }
    // And a real commit made through the fixture carries the pinned identity.
    let repo = one_commit(&env);
    assert_eq!(
        log_one(&env, repo.path(), "%an <%ae>"),
        "Fixture User <fixture@example.com>"
    );
}

const PLANTED_GIT_VARIABLES: [(&str, &str); 10] = [
    ("GIT_AUTHOR_NAME", "Parent Author"),
    ("GIT_AUTHOR_EMAIL", "parent@example.com"),
    ("GIT_COMMITTER_NAME", "Parent Committer"),
    ("GIT_DIR", "/nonexistent/dir"),
    ("GIT_WORK_TREE", "/nonexistent/tree"),
    ("GIT_INDEX_FILE", "/nonexistent/index"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "user.name"),
    ("GIT_CONFIG_VALUE_0", "Injected"),
    ("GIT_CONFIG_GLOBAL", "/nonexistent/config"),
];

#[test]
#[ignore = "real-git"]
fn ignores_git_variables_of_the_parent_process() {
    let planted: Vec<(&str, &OsStr)> = PLANTED_GIT_VARIABLES
        .iter()
        .map(|(k, v)| (*k, OsStr::new(*v)))
        .collect();
    run_child(
        "child_ignores_git_variables_of_the_parent_process",
        &planted,
        &[],
    );
}

#[test]
#[ignore = "real-git"]
fn child_ignores_git_variables_of_the_parent_process() {
    if !in_child() {
        return;
    }
    assert_eq!(std::env::var("GIT_DIR").as_deref(), Ok("/nonexistent/dir"));
    let env = IsolatedGitEnv::new();
    for (key, _) in &PLANTED_GIT_VARIABLES[..9] {
        assert!(!env.env().contains_key(*key), "{key}");
    }
    assert_eq!(
        env.env().get("GIT_CONFIG_GLOBAL").map(PathBuf::from),
        Some(env.home().join(".gitconfig"))
    );
    let repo = one_commit(&env);
    assert_eq!(
        log_one(&env, repo.path(), "%an|%cn"),
        "Fixture User|Fixture User"
    );
    assert_eq!(repo.git_dir(), repo.path().join(".git"));
}

#[test]
#[ignore = "real-git"]
fn honours_autocrlf_and_extra_config() {
    let env = IsolatedGitEnv::with_options(IsolatedGitEnvOptions {
        autocrlf: true,
        extra_config: vec![
            ("user.name".into(), "Custom".into()),
            ("core.abbrev".into(), "12".into()),
            ("url.https://x/.insteadOf".into(), "x:".into()),
        ],
        ..IsolatedGitEnvOptions::default()
    });
    assert_eq!(
        git_in_home(&env, &["config", "--get", "core.autocrlf"]),
        "true"
    );
    assert_eq!(
        git_in_home(&env, &["config", "--get", "user.name"]),
        "Custom"
    );
    assert_eq!(git_in_home(&env, &["config", "--get", "core.abbrev"]), "12");
    let config = std::fs::read_to_string(env.home().join(".gitconfig")).unwrap();
    assert!(config.contains("insteadOf"));
}

#[test]
#[ignore = "real-git"]
fn autocrlf_true_really_converts_a_checkout_and_false_does_not() {
    let eol = |autocrlf: bool| -> Vec<u8> {
        let env = IsolatedGitEnv::with_options(IsolatedGitEnvOptions {
            autocrlf,
            ..IsolatedGitEnvOptions::default()
        });
        let repo = RepoFixture::in_env(&env)
            .commit("a", CommitOptions::with_files([("f.txt", "a\nb\n")]))
            .build()
            .unwrap();
        repo.git(&["rm", "--cached", "-q", "f.txt"]).unwrap();
        repo.delete_file("f.txt").unwrap();
        repo.git(&["reset", "--hard", "-q"]).unwrap();
        std::fs::read(repo.path().join("f.txt")).unwrap()
    };
    assert_eq!(eol(false), b"a\nb\n");
    assert_eq!(eol(true), b"a\r\nb\r\n");
}

#[test]
#[ignore = "real-git"]
fn rejects_an_invalid_extra_config_key_and_a_missing_git_binary_leaving_nothing_behind() {
    // A private temporary directory (`std::env::temp_dir` reads TMPDIR, TEMP or TMP) shows
    // what was left behind.
    let private = tempfile::Builder::new()
        .prefix("fx-private-tmp-")
        .tempdir()
        .unwrap();
    let dir = private.path().as_os_str();
    run_child(
        "child_rejects_invalid_environments",
        &[("TMPDIR", dir), ("TEMP", dir), ("TMP", dir)],
        &[],
    );
    let left: Vec<_> = std::fs::read_dir(private.path()).unwrap().collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

#[test]
#[ignore = "real-git"]
fn child_rejects_invalid_environments() {
    if !in_child() {
        return;
    }
    let attempt = |options: IsolatedGitEnvOptions| -> String {
        let payload = std::panic::catch_unwind(|| IsolatedGitEnv::with_options(options))
            .expect_err("the environment must be rejected");
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default()
    };
    let nodot = attempt(IsolatedGitEnvOptions {
        extra_config: vec![("nodot".into(), "x".into())],
        ..IsolatedGitEnvOptions::default()
    });
    assert!(nodot.contains("nodot"), "{nodot}");
    let option = attempt(IsolatedGitEnvOptions {
        extra_config: vec![("--file".into(), "x".into())],
        ..IsolatedGitEnvOptions::default()
    });
    assert!(option.contains("invalid extra config"), "{option}");
    attempt(IsolatedGitEnvOptions {
        git: Some("/nonexistent/git".into()),
        ..IsolatedGitEnvOptions::default()
    });
}

#[test]
#[ignore = "real-git"]
fn accepts_an_explicit_git_binary() {
    let env = IsolatedGitEnv::with_options(IsolatedGitEnvOptions {
        git: Some("git".into()),
        ..IsolatedGitEnvOptions::default()
    });
    assert_eq!(env.git_program(), "git");
}

/// The absolute path of `git` on `PATH`, so the child can tell the variable was used.
fn absolute_git() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap();
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(&path)
        .map(|dir| dir.join(exe))
        .find(|p| p.is_file())
        .expect("git on PATH")
}

#[test]
#[ignore = "real-git"]
fn git_defaults_from_gitaverse_test_git() {
    let git = absolute_git();
    run_child(
        "child_git_defaults_from_gitaverse_test_git",
        &[
            ("GITAVERSE_TEST_GIT", git.as_os_str()),
            ("EXPECTED_GIT", git.as_os_str()),
        ],
        &[],
    );
}

#[test]
#[ignore = "real-git"]
fn child_git_defaults_from_gitaverse_test_git() {
    if !in_child() {
        return;
    }
    let env = IsolatedGitEnv::new();
    assert_eq!(
        env.git_program(),
        &std::env::var_os("EXPECTED_GIT").unwrap()
    );
    let repo = one_commit(&env);
    assert_eq!(repo.git_executable(), env.git_program().as_os_str());
}

#[test]
#[ignore = "real-git"]
fn next_date_is_environment_wide_monotonic_and_independent_of_builds() {
    let env = IsolatedGitEnv::new();
    let first = env.next_date();
    let _repo = one_commit(&env);
    let second = env.next_date();
    assert_eq!(first, "2024-01-01T00:00:00+0000");
    assert_eq!(second, "2024-01-01T00:01:00+0000");
    // git accepts the format.
    let mut vars = env.env().clone();
    vars.insert("GIT_COMMITTER_DATE".into(), first);
    let r = run_git(
        env.git_program(),
        &["-c", "x.y=z", "var", "GIT_COMMITTER_IDENT"],
        &GitRunOptions {
            cwd: Some(env.home()),
            ..GitRunOptions::new(&vars)
        },
    )
    .unwrap();
    assert!(text(&r).contains("1704067200 +0000"), "{}", text(&r));
}

#[test]
#[ignore = "real-git"]
fn dispose_removes_home_and_repositories_and_is_idempotent() {
    let env = IsolatedGitEnv::new();
    let mut repo = one_commit(&env);
    let home = env.home().to_path_buf();
    drop(env);
    assert!(!exists(&home));
    assert!(!exists(repo.path()));
    // Disposing what is already gone is fine (and dropping twice is impossible).
    repo.dispose().unwrap();
}

#[test]
#[ignore = "real-git"]
fn gitaverse_test_keep_tmp_1_keeps_the_temporary_directories() {
    run_child(
        "child_gitaverse_test_keep_tmp_1_keeps_the_temporary_directories",
        &[("GITAVERSE_TEST_KEEP_TMP", OsStr::new("1"))],
        &[],
    );
}

#[test]
#[ignore = "real-git"]
fn child_gitaverse_test_keep_tmp_1_keeps_the_temporary_directories() {
    if !in_child() {
        return;
    }
    let env = IsolatedGitEnv::new();
    let mut repo = one_commit(&env);
    repo.dispose().unwrap();
    let (root, home) = (env.root().to_path_buf(), env.home().to_path_buf());
    drop(env);
    assert!(exists(&home));
    assert!(exists(repo.path()));
    remove_with_retry(&root).unwrap();
}

#[test]
#[ignore = "real-git"]
fn two_environments_are_fully_separate() {
    let (a, b) = (IsolatedGitEnv::new(), IsolatedGitEnv::new());
    assert_ne!(a.home(), b.home());
    for env in [&a, &b] {
        RepoFixture::with_options(env, RepoFixtureOptions::named("same"))
            .commit("a", CommitOptions::with_files([("f", "1")]))
            .build()
            .unwrap();
    }
}
