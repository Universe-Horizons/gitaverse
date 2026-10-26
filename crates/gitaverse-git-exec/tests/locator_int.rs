//! Port of `locate/git-locator.int.test.ts`: locating real git and probing real repositories.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use common::{RealEnv, Repo, files, int_stack, locator_for};
use gitaverse_domain::{ObjectFormat, RepoPath};
use gitaverse_git_exec::{EnvPolicy, RefFormat, RepoCapabilities, well_known_git_paths};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_test_support::git_env::IsolatedGitEnv;

fn locate(
    vars: &BTreeMap<String, String>,
    preferred: Option<&str>,
) -> gitaverse_kernel::Result<gitaverse_git_exec::GitInstallation> {
    let locator = locator_for(vars.clone(), EnvPolicy::default());
    smol::block_on(locator.locate(preferred, &CallOptions::default()))
}

fn git_version_text(env: &IsolatedGitEnv) -> String {
    let out = env.command(env.home()).arg("--version").output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
#[ignore = "real-git"]
fn finds_git_on_path_and_parses_its_version_and_capabilities() {
    let env = IsolatedGitEnv::new();
    let inst = locate(env.env(), None).unwrap();
    assert!(git_version_text(&env).contains(&inst.version.raw));
    assert!(inst.version.major >= 2);
    assert_eq!(inst.capabilities.executable, inst.executable);
    assert_eq!(
        inst.capabilities.ahead_behind_format,
        inst.version.minor >= 41 || inst.version.major > 2
    );
    assert!(!inst.env.contains_key("GIT_CONFIG_GLOBAL"));
    assert_eq!(inst.env.get("HOME"), env.env().get("HOME"));
}

#[test]
#[ignore = "real-git"]
fn uses_a_preferred_absolute_path() {
    let env = IsolatedGitEnv::new();
    let found = locate(env.env(), None).unwrap();
    let real = std::fs::canonicalize(&found.executable).unwrap();
    let real = real.to_string_lossy().into_owned();
    let inst = locate(env.env(), Some(&real)).unwrap();
    assert_eq!(inst.executable.to_string_lossy(), real);
    assert_eq!(inst.version, found.version);
}

#[test]
#[ignore = "real-git"]
fn falls_back_to_well_known_locations_when_path_has_no_git() {
    let env = IsolatedGitEnv::new();
    let mut vars = env.env().clone();
    vars.insert("PATH".to_owned(), "/nonexistent-dir".to_owned());
    vars.insert("Path".to_owned(), "C:\\nonexistent".to_owned());
    let known = well_known_git_paths(&RealEnv::new(vars.clone()));
    let r = locate(&vars, None);
    if known.iter().any(|p| std::fs::canonicalize(p).is_ok()) {
        let exe = r.unwrap().executable.to_string_lossy().into_owned();
        assert!(known.contains(&exe), "{exe}");
    } else {
        assert!(r.is_err());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "real-git"]
fn finds_git_exe_in_program_files_on_windows() {
    let env = IsolatedGitEnv::new();
    let mut vars = env.env().clone();
    vars.insert("Path".to_owned(), "C:\\Windows\\System32".to_owned());
    let inst = locate(&vars, None).unwrap();
    assert!(
        inst.executable
            .to_string_lossy()
            .to_lowercase()
            .ends_with("git.exe")
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "real-git"]
fn finds_homebrew_git_or_the_clt_git_on_macos_without_path() {
    let env = IsolatedGitEnv::new();
    let mut vars = env.env().clone();
    vars.insert("PATH".to_owned(), "/nonexistent".to_owned());
    let inst = locate(&vars, None).unwrap();
    let known = well_known_git_paths(&RealEnv::new(env.env().clone()));
    assert!(known.contains(&inst.executable.to_string_lossy().into_owned()));
}

#[test]
#[ignore = "real-git"]
fn reports_git_not_found_for_a_missing_preferred_executable() {
    let env = IsolatedGitEnv::new();
    let r = locate(env.env(), Some("/definitely/not/here/git"));
    assert_eq!(r.unwrap_err().code(), ErrorCode::GitNotFound);
}

fn probe(
    stack: &common::IntStack,
    info: &gitaverse_domain::RepositoryInfo,
) -> gitaverse_kernel::Result<RepoCapabilities> {
    smol::block_on(
        stack
            .locator
            .probe_repo(&stack.installation, info, &CallOptions::default()),
    )
}

#[test]
#[ignore = "real-git"]
fn probe_repo_detects_object_format_commit_graph_and_bloom_filters() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build(&env, |b| {
        b.commit("a", files(&[("a.txt", b"a\n")]))
            .commit("b", files(&[("b.txt", b"b\n")]))
    });
    assert_eq!(
        probe(&stack, &repo.info("fixture")).unwrap(),
        RepoCapabilities {
            object_format: ObjectFormat::Sha1,
            has_commit_graph: false,
            changed_paths_bloom: false,
            ref_format: RefFormat::Files,
            is_shallow: false,
        }
    );
    repo.git(&["commit-graph", "write", "--reachable"]);
    let caps = probe(&stack, &repo.info("fixture")).unwrap();
    assert!(caps.has_commit_graph && !caps.changed_paths_bloom);
    repo.git(&["commit-graph", "write", "--reachable", "--changed-paths"]);
    let caps = probe(&stack, &repo.info("fixture")).unwrap();
    assert!(caps.has_commit_graph && caps.changed_paths_bloom);
}

#[test]
#[ignore = "real-git"]
fn probe_repo_detects_a_split_commit_graph_chain_and_a_sha256_repository() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build_with_format(&env, ObjectFormat::Sha256, |b| {
        b.commit("a", files(&[("a.txt", b"a\n")]))
    });
    repo.git(&[
        "commit-graph",
        "write",
        "--reachable",
        "--split",
        "--changed-paths",
    ]);
    assert_eq!(
        probe(&stack, &repo.info("fixture")).unwrap(),
        RepoCapabilities {
            object_format: ObjectFormat::Sha256,
            has_commit_graph: true,
            changed_paths_bloom: true,
            ref_format: RefFormat::Files,
            is_shallow: false,
        }
    );
}

#[test]
#[ignore = "real-git"]
fn probe_repo_reports_not_a_repository_outside_a_repository() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env, &[]);
    let repo = Repo::build(&env, |b| b.commit("a", files(&[("a.txt", b"a\n")])));
    // HOME of the isolated environment is a plain directory outside any repository.
    let home = RepoPath::parse(&env.home().to_string_lossy()).unwrap();
    let info = gitaverse_domain::RepositoryInfo {
        worktree: None,
        git_dir: home.clone(),
        common_dir: home,
        ..repo.info("fixture")
    };
    assert_eq!(
        probe(&stack, &info).unwrap_err().code(),
        ErrorCode::NotARepository
    );
}
