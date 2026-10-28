//! Real-git checks of the isolated environment (run with `npm run rust:test:int`).

use gitaverse_test_support::git_env::IsolatedGitEnv;

#[test]
fn object_ids_are_identical_across_environments() {
    let make = || {
        let env = IsolatedGitEnv::new();
        let repo = env.init_repo("repo");
        let first = env.commit_files(&repo, &[("a.txt", b"one\n")], "first");
        let second = env.commit_files(&repo, &[("dir/b.txt", b"two\n")], "second");
        (first, second)
    };
    assert_eq!(make(), make());
}

#[test]
fn the_developer_configuration_is_ignored() {
    let env = IsolatedGitEnv::new();
    let repo = env.init_repo("repo");
    let name = env.run_ok(&repo, &["config", "user.name"]).stdout_text();
    assert_eq!(name, "Fixture User");
    let origin = env
        .run_ok(&repo, &["config", "--show-origin", "user.email"])
        .stdout_text();
    // Git quotes an origin holding `\` (Windows paths) and doubles each one.
    assert!(
        origin
            .replace("\\\\", "\\")
            .contains(&*env.home().to_string_lossy()),
        "{origin}"
    );
    let branch = env.run_ok(&repo, &["symbolic-ref", "HEAD"]).stdout_text();
    assert_eq!(branch, "refs/heads/main");
}
