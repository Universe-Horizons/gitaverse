//! Port of `packages/git-fixtures/src/large-repo.int.test.ts`: `LargeRepoGenerator` against
//! real git.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use gitaverse_git_fixtures::{
    FixtureEnv, GitCallOptions, IsolatedGitEnv, LargeRepoGenerator, LargeRepoOptions, Repo,
};

fn out(repo: &Repo, args: &[&str]) -> String {
    String::from_utf8_lossy(&repo.git(args).unwrap().stdout)
        .trim_end()
        .to_owned()
}

fn options(commits: u32, branches: u32, files: u32, seed: u32, cache: &Path) -> LargeRepoOptions {
    LargeRepoOptions {
        commits,
        branches,
        files,
        seed,
        cache_dir: cache.to_path_buf(),
    }
}

#[test]
#[ignore = "real-git"]
fn generates_10k_commits_in_under_10_s_and_hits_the_cache_on_the_second_call() {
    let env = IsolatedGitEnv::new();
    let cache = tempfile::Builder::new()
        .prefix("fx-cache-")
        .tempdir()
        .unwrap();
    let opts = options(10_000, 20, 500, 42, cache.path());
    // TypeScript also asserts a 10 s budget for the cold generation. Gating tests make no timing
    // assertions (ADR-0003, rust-coding-standards.md §10); the budget is the `large_repo` bench
    // of this crate (`cargo xtask bench -p gitaverse-git-fixtures`).
    let first = LargeRepoGenerator::generate_with_info(&opts, &env).unwrap();
    assert!(!first.cache_hit);
    assert_eq!(out(&first.repo, &["rev-list", "--count", "main"]), "10000");

    let second = LargeRepoGenerator::generate_with_info(&opts, &env).unwrap();
    assert!(second.cache_hit);
    assert_eq!(
        out(&second.repo, &["rev-parse", "main"]),
        out(&first.repo, &["rev-parse", "main"])
    );
    assert_ne!(first.repo.path(), second.repo.path());
    // The cache holds exactly one entry for these parameters and the clone is a working tree.
    assert_eq!(
        out(&second.repo, &["rev-parse", "--is-bare-repository"]),
        "false"
    );
    assert_eq!(out(&second.repo, &["status", "--porcelain"]), "");
}

#[test]
#[ignore = "real-git"]
fn produces_the_requested_branches_files_and_a_clean_checked_out_worktree() {
    let env = IsolatedGitEnv::new();
    let cache = tempfile::tempdir().unwrap();
    let repo = LargeRepoGenerator::generate(&options(60, 5, 40, 7, cache.path()), &env).unwrap();
    let branches = out(
        &repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads/feature-*",
        ],
    );
    assert_eq!(branches.split('\n').count(), 5);
    assert_eq!(out(&repo, &["rev-list", "--count", "--all"]), "60");
    assert_eq!(out(&repo, &["ls-files"]).split('\n').count(), 40);
    assert_eq!(out(&repo, &["status", "--porcelain"]), "");
    assert_eq!(out(&repo, &["branch", "--show-current"]), "main");
    assert_eq!(out(&repo, &["rev-parse", "--is-bare-repository"]), "false");
    assert_eq!(
        repo.oid("first"),
        out(&repo, &["rev-list", "--max-parents=0", "main"])
    );
    assert_eq!(repo.oid("tip"), out(&repo, &["rev-parse", "main"]));
    let fsck = repo
        .git_with(
            &["fsck", "--no-dangling", "--no-progress"],
            &GitCallOptions::expect_fail(),
        )
        .unwrap();
    assert_eq!(fsck.code, 0, "{}", fsck.stderr);
    assert_eq!(fsck.stdout.len(), 0);
}

#[test]
#[ignore = "real-git"]
fn is_deterministic_across_cache_directories_same_seed_gives_the_same_oids() {
    let env = IsolatedGitEnv::new();
    let cache = tempfile::tempdir().unwrap();
    let other = tempfile::Builder::new()
        .prefix("fx-cache2-")
        .tempdir()
        .unwrap();
    let a = LargeRepoGenerator::generate(&options(30, 2, 10, 99, cache.path()), &env).unwrap();
    let b = LargeRepoGenerator::generate(&options(30, 2, 10, 99, other.path()), &env).unwrap();
    let refs = ["for-each-ref", "--format=%(refname) %(objectname)"];
    assert_eq!(out(&a, &refs), out(&b, &refs));
    let c = LargeRepoGenerator::generate(&options(30, 2, 10, 100, other.path()), &env).unwrap();
    assert_ne!(
        out(&c, &["rev-parse", "main"]),
        out(&a, &["rev-parse", "main"])
    );
}

#[test]
#[ignore = "real-git"]
fn returns_independent_clones_mutating_one_does_not_touch_the_cache_or_siblings() {
    let env = IsolatedGitEnv::new();
    let cache = tempfile::tempdir().unwrap();
    let o = options(10, 0, 5, 5, cache.path());
    let a = LargeRepoGenerator::generate(&o, &env).unwrap();
    a.write_file("dir-00/file-000000.txt", "changed\n").unwrap();
    a.git(&["commit", "-aqm", "extra"]).unwrap();
    let b = LargeRepoGenerator::generate(&o, &env).unwrap();
    assert_eq!(out(&b, &["rev-list", "--count", "main"]), "10");
    assert_eq!(out(&b, &["status", "--porcelain"]), "");
}

#[test]
#[ignore = "real-git"]
fn survives_concurrent_generation_of_the_same_cache_entry() {
    let env = IsolatedGitEnv::new();
    let shared = FixtureEnv::from(&env);
    let cache = tempfile::tempdir().unwrap();
    let o = options(200, 3, 20, 11, cache.path());
    let results: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..3)
            .map(|_| s.spawn(|| LargeRepoGenerator::generate_with_info(&o, &shared).unwrap()))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let tips: std::collections::BTreeSet<String> = results
        .iter()
        .map(|r| out(&r.repo, &["rev-parse", "main"]))
        .collect();
    assert_eq!(tips.len(), 1);
}

#[test]
#[ignore = "real-git"]
fn leaves_no_temporary_directories_in_the_cache() {
    let env = IsolatedGitEnv::new();
    let dir = tempfile::Builder::new()
        .prefix("fx-cache3-")
        .tempdir()
        .unwrap();
    let _repo = LargeRepoGenerator::generate(&options(3, 0, 1, 3, dir.path()), &env).unwrap();
    let entries: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries.len(), 1, "{entries:?}");
    let name = &entries[0];
    let key = name.strip_suffix(".git").unwrap();
    assert!(
        key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "{name}"
    );
    assert!(dir.path().join(name).join("HEAD").is_file());
}

#[test]
#[ignore = "real-git"]
fn single_commit_single_file_edge_case() {
    let env = IsolatedGitEnv::new();
    let cache = tempfile::tempdir().unwrap();
    let repo = LargeRepoGenerator::generate(&options(1, 0, 1, 0, cache.path()), &env).unwrap();
    assert_eq!(out(&repo, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(out(&repo, &["ls-files"]), "dir-00/file-000000.txt");
}

#[test]
#[ignore = "real-git"]
fn gitaverse_test_large_100k_commits_opt_in() {
    if std::env::var("GITAVERSE_TEST_LARGE").as_deref() != Ok("1") {
        return;
    }
    let env = IsolatedGitEnv::new();
    let cache = tempfile::tempdir().unwrap();
    let repo = LargeRepoGenerator::generate(&options(100_000, 200, 20_000, 1, cache.path()), &env)
        .unwrap();
    assert_eq!(out(&repo, &["rev-list", "--count", "main"]), "100000");
}
