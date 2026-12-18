//! `workspace_folder` (Rust addition, F-195): the folder of repositories it builds, its refusal
//! of a folder that is in use, and the same commit ids on every run.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use gitaverse_git_fixtures::{GitRunOptions, IsolatedGitEnv, run_git_ok, text, workspace_folder};
use gitaverse_kernel::ErrorCode;

fn git(env: &IsolatedGitEnv, cwd: &Path, args: &[&str]) -> String {
    let options = GitRunOptions {
        cwd: Some(cwd),
        ..GitRunOptions::new(env.env())
    };
    text(&run_git_ok(env.git_program(), args, &options).unwrap())
}

#[test]
fn builds_every_repository_in_its_state() {
    let env = IsolatedGitEnv::new();
    let f = workspace_folder(&env, &env.root().join("folder")).unwrap();
    let status = |p: &Path| git(&env, p, &["status", "--porcelain=v1", "-b"]);
    assert_eq!(
        status(&f.shop_api),
        "## main\n M README.md\nA  src/payments.txt\n?? scratch.txt"
    );
    assert_eq!(
        status(&f.shop_web),
        "## feat/cart...origin/feat/cart [ahead 2]"
    );
    assert_eq!(
        status(&f.tools_scripts),
        "## HEAD (no branch)\n M deploy.sh"
    );
    assert_eq!(status(&f.api_hotfix), "## hotfix/1.2");
    assert_eq!(
        git(
            &env,
            &f.archive_site,
            &["rev-parse", "--is-bare-repository"]
        ),
        "true"
    );
    assert_eq!(
        git(&env, &f.web_remote, &["rev-parse", "--is-bare-repository"]),
        "true"
    );
    assert!(f.deep_far.join(".git").is_dir());
    assert!(f.node_modules_pkg.join(".git").is_dir());
    assert!(f.linked_tool.join(".git").is_dir());
    assert!(f.notes.join("todo.md").is_file() && f.notes.join("ideas.txt").is_file());
    assert_eq!(
        git(
            &env,
            &f.shop_api,
            &["log", "-1", "--format=%an <%ae> %ad", "--date=unix"]
        ),
        "Fixture User <fixture@example.com> 1704067260"
    );
    if cfg!(unix) {
        let link = f.tool_link.as_ref().unwrap();
        assert_eq!(std::fs::read_link(link).unwrap(), Path::new(".linked/tool"));
    } else {
        assert!(f.tool_link.is_none());
    }
}

#[test]
fn the_commit_ids_are_the_same_in_every_folder() {
    let env = IsolatedGitEnv::new();
    let one = workspace_folder(&env, &env.root().join("one")).unwrap();
    let two = workspace_folder(&env, &env.root().join("two")).unwrap();
    for (a, b) in [
        (&one.shop_api, &two.shop_api),
        (&one.shop_web, &two.shop_web),
        (&one.tools_scripts, &two.tools_scripts),
        (&one.deep_far, &two.deep_far),
        (&one.linked_tool, &two.linked_tool),
    ] {
        assert_eq!(
            git(&env, a, &["rev-parse", "HEAD"]),
            git(&env, b, &["rev-parse", "HEAD"])
        );
    }
}

#[test]
fn refuses_a_folder_that_is_not_empty_and_keeps_what_it_built() {
    let env = IsolatedGitEnv::new();
    let root = env.root().join("used");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("mine.txt"), "keep me\n").unwrap();
    let e = workspace_folder(&env, &root).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert!(root.join("mine.txt").is_file());
    let empty = env.root().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let f = workspace_folder(&env, &empty).unwrap();
    drop(f);
    assert!(empty.join("shop/api/.git").is_dir());
}
