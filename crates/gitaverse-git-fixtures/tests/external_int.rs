//! Port of `packages/git-fixtures/src/external.int.test.ts`: `with_external_git`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, IsolatedGitEnv, Repo, RepoFixture, is_git_fixture_error,
    with_external_git,
};
use gitaverse_kernel::AppError;

fn one_commit(env: &IsolatedGitEnv) -> Repo {
    RepoFixture::in_env(env)
        .commit("a", CommitOptions::with_files([("f", "1")]))
        .build()
        .unwrap()
}

#[test]
#[ignore = "real-git"]
fn changes_the_repository_behind_the_back_and_returns_the_callback_value() {
    let env = IsolatedGitEnv::new();
    let repo = one_commit(&env);
    let before = repo.state().unwrap();
    let result = with_external_git(&repo, |git| {
        repo.write_file("f", "2")?;
        git(&["commit", "-aqm", "external"])?;
        git(&["branch", "external-branch"])?;
        Ok(42)
    })
    .unwrap();
    assert_eq!(result, 42);
    let after = repo.state().unwrap();
    assert_ne!(after.head.oid, before.head.oid);
    assert_eq!(
        after.refs.get("refs/heads/external-branch"),
        after.head.oid.as_ref()
    );
}

#[test]
#[ignore = "real-git"]
fn uses_counter_dates_that_continue_after_the_build_so_external_commits_stay_deterministic() {
    let env = IsolatedGitEnv::new();
    let run = || {
        let repo = one_commit(&env);
        with_external_git(&repo, |git| {
            repo.write_file("f", "2")?;
            git(&["commit", "-aqm", "external"])
        })
        .unwrap();
        repo.state().unwrap().head.oid
    };
    let first = run();
    assert!(first.is_some());
    assert_eq!(first, run());
}

#[test]
#[ignore = "real-git"]
fn propagates_a_failing_git_command_and_still_returns_through_fn_errors() {
    let env = IsolatedGitEnv::new();
    let repo = one_commit(&env);
    let e = with_external_git(&repo, |git| git(&["checkout", "no-such-branch"])).unwrap_err();
    assert!(is_git_fixture_error(&e), "{e:?}");
    let e = with_external_git(&repo, |_| -> Result<(), AppError> {
        Err(AppError::internal("callback failed"))
    })
    .unwrap_err();
    assert_eq!(
        e.cause().map(|c| c.message.as_str()),
        Some("callback failed")
    );
}

#[test]
#[ignore = "real-git"]
fn can_simulate_a_concurrent_index_lock_holder_and_a_deleted_branch() {
    let env = IsolatedGitEnv::new();
    let repo = RepoFixture::in_env(&env)
        .commit("a", CommitOptions::with_files([("f", "1")]))
        .branch("gone", BranchOptions::default())
        .build()
        .unwrap();
    with_external_git(&repo, |git| git(&["branch", "-D", "gone"])).unwrap();
    assert!(!repo.state().unwrap().refs.contains_key("refs/heads/gone"));
}
