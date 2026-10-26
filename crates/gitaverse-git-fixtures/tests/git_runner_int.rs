//! Port of `packages/git-fixtures/src/git-runner.test.ts`: the fixtures' git runner. It spawns
//! processes, so it is a real-git suite here (`text` is a unit test in `src/git_runner.rs`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

use gitaverse_git_fixtures::{
    GitRunOptions, IsolatedGitEnv, assemble_env, is_git_fixture_error, run_git, run_git_ok, text,
};
use gitaverse_kernel::ErrorCode;

/// `assembleEnv({ home: tmpdir(), configPath: devNull, parent: process.env })`.
fn env() -> BTreeMap<String, String> {
    let parent: BTreeMap<String, String> = std::env::vars().collect();
    let dev_null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    assemble_env(&std::env::temp_dir(), Path::new(dev_null), &parent)
}

#[test]
#[ignore = "real-git"]
fn captures_stdout_stderr_and_the_exit_status_without_failing() {
    let env = env();
    let ok = run_git("git", &["--version"], &GitRunOptions::new(&env)).unwrap();
    assert_eq!(ok.code, 0);
    assert!(text(&ok).starts_with("git version "));
    let bad = run_git(
        "git",
        &["definitely-not-a-command"],
        &GitRunOptions::new(&env),
    )
    .unwrap();
    assert_ne!(bad.code, 0);
    assert!(bad.stderr.contains("definitely-not-a-command"));
}

#[test]
#[ignore = "real-git"]
fn feeds_stdin_as_text_and_as_bytes() {
    let env = env();
    let text_input = "hello\n";
    let a = run_git(
        "git",
        &["hash-object", "--stdin"],
        &GitRunOptions {
            stdin: Some(text_input.as_bytes()),
            ..GitRunOptions::new(&env)
        },
    )
    .unwrap();
    let b = run_git(
        "git",
        &["hash-object", "--stdin"],
        &GitRunOptions {
            stdin: Some(b"hello\n"),
            ..GitRunOptions::new(&env)
        },
    )
    .unwrap();
    assert_eq!(text(&a), text(&b));
    assert_eq!(text(&a), "ce013625030ba8dba906f756967f9e9ca394464a");
}

#[test]
#[ignore = "real-git"]
fn tolerates_a_process_that_exits_without_reading_stdin() {
    let env = env();
    let big = vec![b'x'; 5_000_000];
    let r = run_git(
        "git",
        &["--version"],
        &GitRunOptions {
            stdin: Some(&big),
            ..GitRunOptions::new(&env)
        },
    )
    .unwrap();
    assert_eq!(r.code, 0);
}

#[test]
#[ignore = "real-git"]
fn rejects_when_the_executable_does_not_exist() {
    let env = env();
    let e = run_git(
        "/nonexistent/git",
        &[] as &[&str],
        &GitRunOptions::new(&env),
    )
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn kills_the_process_after_the_timeout_and_reports_it() {
    // TypeScript hangs a `node -e setTimeout(...)` process; `sleep` is the portable POSIX hang.
    let env = env();
    let e = run_git(
        "sleep",
        &["60"],
        &GitRunOptions {
            timeout: Some(Duration::from_millis(100)),
            ..GitRunOptions::new(&env)
        },
    )
    .unwrap_err();
    assert!(is_git_fixture_error(&e));
    assert_eq!(e.details().exit_code(), Some(-1));
    assert!(e.to_string().contains("timed out"));
}

#[test]
#[ignore = "real-git"]
fn returns_large_outputs_completely() {
    let git_env = IsolatedGitEnv::new();
    let repo = git_env.init_repo("big");
    let content = vec![b'x'; 3_000_000];
    std::fs::write(repo.join("big.txt"), &content).unwrap();
    let opts = GitRunOptions {
        cwd: Some(&repo),
        ..GitRunOptions::new(git_env.env())
    };
    let oid = text(
        &run_git_ok(
            git_env.git_program(),
            &["hash-object", "-w", "big.txt"],
            &opts,
        )
        .unwrap(),
    );
    let r = run_git(git_env.git_program(), &["cat-file", "blob", &oid], &opts).unwrap();
    assert_eq!(r.stdout.len(), 3_000_000);
}

#[test]
#[ignore = "real-git"]
fn run_git_ok_fails_with_the_command_status_and_stderr() {
    let env = env();
    let e = run_git_ok(
        "git",
        &["definitely-not-a-command"],
        &GitRunOptions::new(&env),
    )
    .unwrap_err();
    assert!(is_git_fixture_error(&e));
    assert!(e.to_string().contains("definitely-not-a-command"));
    assert_ne!(e.details().exit_code(), Some(0));
    assert_eq!(
        e.details().command(),
        Some(&["definitely-not-a-command".to_owned()][..])
    );
}

#[test]
#[ignore = "real-git"]
fn run_git_ok_returns_the_result_on_success() {
    let env = env();
    assert_eq!(
        run_git_ok("git", &["--version"], &GitRunOptions::new(&env))
            .unwrap()
            .code,
        0
    );
}
