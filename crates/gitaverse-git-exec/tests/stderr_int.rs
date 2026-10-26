//! Port of `errors/stderr.int.test.ts`: a live recall check of the classifier against the git
//! under test (the golden corpus is recorded from git 2.43; this suite re-produces the most
//! important cases on whatever git runs, so wording changes in newer versions are caught).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{IntStack, Repo, files, int_stack};
use gitaverse_domain::{RefName, Revspec};
use gitaverse_git_exec::{GitCommand, GitCommandBuilder, RunOptions};
use gitaverse_git_fixtures::{BranchOptions, CheckoutOptions, RemoteOptions};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_test_support::git_env::IsolatedGitEnv;

fn code_of(stack: &IntStack, cmd: &GitCommand) -> Option<ErrorCode> {
    smol::block_on(
        stack
            .executor
            .run(cmd, RunOptions::default(), &CallOptions::default()),
    )
    .err()
    .map(|e| e.code())
}

fn git(stack: &IntStack, repo: &Repo) -> GitCommandBuilder {
    GitCommandBuilder::new(Some(&repo.info("fixture")), &stack.installation)
}

fn fixture(env: &IsolatedGitEnv) -> (IntStack, Repo) {
    let stack = int_stack(env, &[]);
    let repo = Repo::build(env, |b| {
        b.commit("base", files(&[("f.txt", b"base\n")]))
            .branch("topic", BranchOptions::checkout())
            .commit("t", files(&[("f.txt", b"topic\n")]))
            .checkout("main", CheckoutOptions::default())
            .commit("m", files(&[("f.txt", b"main\n")]))
            .remote("origin", RemoteOptions::default())
    });
    (stack, repo)
}

#[test]
#[ignore = "real-git"]
fn maps_branch_ref_and_revision_failures() {
    let env = IsolatedGitEnv::new();
    let (stack, repo) = fixture(&env);
    let g = || git(&stack, &repo);
    assert_eq!(
        code_of(&stack, &g().sub("branch").arg("topic").build()),
        Some(ErrorCode::PreconditionFailed)
    );
    assert_eq!(
        code_of(&stack, &g().sub("branch").flag("-d").arg("topic").build()),
        Some(ErrorCode::PreconditionFailed)
    );
    assert_eq!(
        code_of(&stack, &g().sub("branch").flag("-d").arg("nope").build()),
        Some(ErrorCode::NotFound)
    );
    assert_eq!(
        code_of(
            &stack,
            &g().sub("rev-parse")
                .flag("--verify")
                .rev(&Revspec::parse("nope").unwrap())
                .read_only()
                .build()
        ),
        Some(ErrorCode::UnknownRevision)
    );
    let wrong_old = repo.oid("base");
    assert_eq!(
        code_of(
            &stack,
            &g().sub("update-ref")
                .ref_name(&RefName::parse("refs/heads/main").unwrap())
                .arg(&repo.oid("t"))
                .arg(&wrong_old)
                .build()
        ),
        Some(ErrorCode::PreconditionFailed)
    );
    assert_eq!(
        code_of(
            &stack,
            &g().sub("rev-parse").arg("topic@{u}").read_only().build()
        ),
        Some(ErrorCode::PreconditionFailed)
    );
    assert_eq!(
        code_of(&stack, &g().sub("stash pop").build()),
        Some(ErrorCode::NotFound)
    );
}

#[test]
#[ignore = "real-git"]
fn maps_merge_conflicts_refusal_to_overwrite_and_unrelated_histories() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let r = Repo::build(&env, |b| {
        b.commit("base", files(&[("f.txt", b"base\n")]))
            .branch("topic", BranchOptions::checkout())
            .commit("t", files(&[("f.txt", b"topic\n")]))
            .checkout("main", CheckoutOptions::default())
            .commit("m", files(&[("f.txt", b"main\n")]))
            .orphan("lonely")
            .commit("l", files(&[("l.txt", b"l\n")]))
            .checkout("main", CheckoutOptions::default())
    });
    let g = || git(&stack, &r);
    r.write("f.txt", "dirty\n");
    assert_eq!(
        code_of(&stack, &g().sub("checkout").arg("topic").build()),
        Some(ErrorCode::WouldOverwrite)
    );
    r.git(&["checkout", "--", "f.txt"]);
    assert_eq!(
        code_of(
            &stack,
            &g().sub("merge").flag("--no-edit").arg("lonely").build()
        ),
        Some(ErrorCode::UnrelatedHistories)
    );
    assert_eq!(
        code_of(
            &stack,
            &g().sub("merge").flag("--ff-only").arg("topic").build()
        ),
        Some(ErrorCode::NonFastForward)
    );
    assert_eq!(
        code_of(
            &stack,
            &g().sub("merge").flag("--no-edit").arg("topic").build()
        ),
        Some(ErrorCode::Conflict)
    );
    assert_eq!(
        code_of(&stack, &g().sub("commit").opt("-m", "x").build()),
        Some(ErrorCode::Conflict)
    );
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn maps_push_rejections_against_a_local_bare_remote() {
    use std::os::unix::fs::PermissionsExt;

    let env = IsolatedGitEnv::new();
    let (stack, repo) = fixture(&env);
    repo.git(&["push", "-q", "origin", "main"]);
    repo.git(&["update-ref", "refs/heads/main", &repo.oid("base")]);
    assert_eq!(
        code_of(
            &stack,
            &git(&stack, &repo)
                .sub("push")
                .arg("origin")
                .arg("main")
                .build()
        ),
        Some(ErrorCode::NonFastForward)
    );
    let remote = repo.remote("origin");
    let hook = Repo::build(&env, |b| b.commit("x", files(&[("x.txt", b"x\n")])));
    hook.git(&["remote", "add", "origin", &remote.to_string_lossy()]);
    // A pre-receive hook in the bare remote declines every push.
    std::fs::create_dir_all(remote.join("hooks")).unwrap();
    let path = remote.join("hooks").join("pre-receive");
    std::fs::write(&path, "#!/bin/sh\necho \"policy: no\"\nexit 1\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        code_of(
            &stack,
            &git(&stack, &hook)
                .sub("push")
                .arg("origin")
                .arg("HEAD:refs/heads/other")
                .build()
        ),
        Some(ErrorCode::HookRejected)
    );
}

#[test]
#[ignore = "real-git"]
fn maps_detached_and_unborn_states() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let r = Repo::build(&env, |b| {
        b.commit("a", files(&[("a.txt", b"a\n")])).detach()
    });
    assert_eq!(
        code_of(
            &stack,
            &git(&stack, &r)
                .sub("symbolic-ref")
                .arg("HEAD")
                .read_only()
                .build()
        ),
        Some(ErrorCode::DetachedHead)
    );
    let empty = Repo::build(&env, |b| b);
    assert_eq!(
        code_of(&stack, &git(&stack, &empty).sub("log").read_only().build()),
        Some(ErrorCode::PreconditionFailed)
    );
}
