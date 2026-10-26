//! Integration (I): `OperationStateReader` and `StatusV2Parser` against repositories left in the
//! middle of merge, rebase (merge and apply backends), cherry-pick, revert and bisect by real
//! git. Port of `src/status/operation-state.int.test.ts`.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::path::{Path, PathBuf};

use gitaverse_domain::{
    ConflictKind, HeadKind, Oid, RefName, RepositoryInfo, RepositoryOperationState, StatusCode,
    UntrackedMode,
};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, GitCallOptions, GitCallResult, Repo,
    RepoFixture, RepoFixtureBuilder, WorktreeOptions,
};
use gitaverse_git_parsers::{
    OperationStateFileSystem, OperationStateReader, RevParseParser, StateFileKind, StatusV2Options,
    StatusV2Parser, StatusV2Result,
};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result};
use gitaverse_test_support::git_env::IsolatedGitEnv;

/// The two `FileSystemPort` members the reader needs, over `std::fs`.
struct StdFs;

impl OperationStateFileSystem for StdFs {
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> impl Future<Output = Result<String>> + Send + 'a {
        let result = std::fs::read(path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| {
                let code = if e.kind() == std::io::ErrorKind::NotFound {
                    ErrorCode::NotFound
                } else {
                    ErrorCode::Io
                };
                AppError::new(code, Message::new("test.fs", "file system error"))
                    .with_path(path.to_string_lossy())
                    .with_cause(&e)
            });
        std::future::ready(result)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        _opts: &'a CallOptions,
    ) -> impl Future<Output = Result<Option<StateFileKind>>> + Send + 'a {
        let kind = std::fs::metadata(path).ok().map(|m| {
            if m.is_dir() {
                StateFileKind::Directory
            } else {
                StateFileKind::File
            }
        });
        std::future::ready(Ok(kind))
    }
}

fn expect_fail() -> GitCallOptions {
    GitCallOptions::expect_fail()
}

/// Runs git in the repository (panics on a failure unless `o.expect_fail`).
fn git(repo: &Repo, args: &[&str], o: &GitCallOptions) -> GitCallResult {
    repo.git_with(args, o).unwrap()
}

fn path_str(repo: &Repo) -> String {
    repo.path().to_str().unwrap().to_owned()
}

fn info(repo: &Repo) -> RepositoryInfo {
    let mut args = vec!["-c", "core.quotepath=false"];
    args.extend_from_slice(&RevParseParser::ARGS);
    let out = git(repo, &args, &expect_fail());
    let mut sym_args = vec!["-c", "core.quotepath=false"];
    sym_args.extend_from_slice(&RevParseParser::SYMBOLIC_REF_ARGS);
    let sym = git(repo, &sym_args, &expect_fail());
    RevParseParser::new()
        .parse_all(&out.stdout, &path_str(repo), &sym.stdout)
        .unwrap()
        .info
}

fn read(info: &RepositoryInfo) -> RepositoryOperationState {
    smol::block_on(OperationStateReader::new(StdFs).read(info, &CallOptions::default())).unwrap()
}

fn operation(repo: &Repo) -> RepositoryOperationState {
    read(&info(repo))
}

fn status(repo: &Repo) -> StatusV2Result {
    let out = git(
        repo,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
        &GitCallOptions::default(),
    );
    StatusV2Parser::new()
        .parse_all(&out.stdout, &StatusV2Options::new(UntrackedMode::All))
        .unwrap()
}

/// Two branches editing the same line of `f.txt`, plus a clean commit on topic.
fn diverged(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("f.txt", "base\n")]))
        .branch("topic", BranchOptions::checkout())
        .commit("t1", files(&[("f.txt", "topic\n")]))
        .commit("t2", files(&[("other.txt", "other\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", files(&[("f.txt", "main\n")]))
}

fn files(entries: &[(&str, &str)]) -> CommitOptions {
    CommitOptions::with_files(entries.iter().copied())
}

fn build(
    env: &IsolatedGitEnv,
    recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> Repo {
    recipe(RepoFixture::in_env(env)).build().unwrap()
}

fn oid(repo: &Repo, label: &str) -> Oid {
    Oid::parse(repo.oid(label)).unwrap()
}

fn topic() -> RefName {
    RefName::parse("refs/heads/topic").unwrap()
}

#[test]
#[ignore = "real-git"]
fn reports_none_for_a_clean_repository() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| b.commit("a", files(&[("a.txt", "a\n")])));
    assert_eq!(operation(&repo), RepositoryOperationState::None);
}

#[test]
#[ignore = "real-git"]
fn reports_a_conflicted_merge_with_its_head_and_the_unmerged_entry() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, diverged);
    git(&repo, &["merge", "topic"], &expect_fail());
    assert_eq!(
        operation(&repo),
        RepositoryOperationState::Merge {
            heads: vec![oid(&repo, "t2")]
        }
    );
    let entries: Vec<_> = status(&repo)
        .entries
        .into_iter()
        .map(|e| (e.path.to_string(), e.index, e.conflict))
        .collect();
    assert_eq!(
        entries,
        [
            ("other.txt".to_owned(), StatusCode::Added, None),
            (
                "f.txt".to_owned(),
                StatusCode::Unmerged,
                Some(ConflictKind::BothModified)
            ),
        ]
    );
}

#[test]
#[ignore = "real-git"]
fn reports_a_stopped_merge_backend_rebase_with_progress() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        diverged(b).checkout("topic", CheckoutOptions::default())
    });
    git(&repo, &["rebase", "--merge", "main"], &expect_fail());
    // Since git 2.26 the merge backend is the sequencer and writes rebase-merge/interactive, so
    // git status itself calls this an interactive rebase.
    assert_eq!(
        operation(&repo),
        RepositoryOperationState::Rebase {
            interactive: true,
            onto: Some(oid(&repo, "m1")),
            head_name: Some(topic()),
            current: Some(1),
            total: Some(2),
        }
    );
    assert_eq!(status(&repo).head.kind, HeadKind::Detached);
}

#[test]
#[ignore = "real-git"]
fn reports_an_interactive_rebase() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        diverged(b).checkout("topic", CheckoutOptions::default())
    });
    git(&repo, &["rebase", "-i", "main"], &expect_fail());
    let RepositoryOperationState::Rebase {
        interactive,
        head_name,
        ..
    } = operation(&repo)
    else {
        panic!("not a rebase");
    };
    assert!(interactive);
    assert_eq!(head_name, Some(topic()));
}

#[test]
#[ignore = "real-git"]
fn reports_an_apply_backend_rebase() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        diverged(b).checkout("topic", CheckoutOptions::default())
    });
    git(&repo, &["rebase", "--apply", "main"], &expect_fail());
    let RepositoryOperationState::Rebase {
        interactive,
        head_name,
        current,
        total,
        ..
    } = operation(&repo)
    else {
        panic!("not a rebase");
    };
    assert!(!interactive);
    assert_eq!(head_name, Some(topic()));
    assert_eq!((current, total), (Some(1), Some(2)));
}

#[test]
#[ignore = "real-git"]
fn reports_a_conflicted_cherry_pick_and_revert() {
    let env = IsolatedGitEnv::new();
    let pick = build(&env, diverged);
    git(&pick, &["cherry-pick", pick.oid("t1")], &expect_fail());
    assert_eq!(
        operation(&pick),
        RepositoryOperationState::CherryPick {
            head: oid(&pick, "t1")
        }
    );

    let revert = build(&env, |b| {
        b.commit("a", files(&[("f.txt", "one\n")]))
            .commit("b", files(&[("f.txt", "two\n")]))
            .commit("c", files(&[("f.txt", "three\n")]))
    });
    git(
        &revert,
        &["revert", "--no-edit", revert.oid("b")],
        &expect_fail(),
    );
    assert_eq!(
        operation(&revert),
        RepositoryOperationState::Revert {
            head: oid(&revert, "b")
        }
    );
}

#[test]
#[ignore = "real-git"]
fn reports_bisect() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", files(&[("f.txt", "1\n")]))
            .commit("b", files(&[("f.txt", "2\n")]))
            .commit("c", files(&[("f.txt", "3\n")]))
    });
    git(
        &repo,
        &["bisect", "start", repo.oid("c"), repo.oid("a")],
        &GitCallOptions::default(),
    );
    assert_eq!(operation(&repo), RepositoryOperationState::Bisect);
}

#[test]
#[ignore = "real-git"]
fn reads_the_per_worktree_state_of_a_linked_worktree() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        diverged(b).worktree(
            "wt",
            WorktreeOptions {
                branch: Some("topic".to_owned()),
                detach: false,
            },
        )
    });
    let list = git(
        &repo,
        &["worktree", "list", "--porcelain"],
        &GitCallOptions::default(),
    );
    let wt_path = String::from_utf8_lossy(&list.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .nth(1)
        .expect("linked worktree missing")
        .to_owned();
    let in_wt = GitCallOptions {
        cwd: Some(PathBuf::from(&wt_path)),
        stdin: None,
        expect_fail: true,
    };
    git(&repo, &["merge", "main"], &in_wt);
    let out = git(&repo, &RevParseParser::ARGS, &in_wt);
    let sym = git(&repo, &RevParseParser::SYMBOLIC_REF_ARGS, &in_wt);
    let d = RevParseParser::new()
        .parse_all(&out.stdout, &wt_path, &sym.stdout)
        .unwrap();
    assert_eq!(
        read(&d.info),
        RepositoryOperationState::Merge {
            heads: vec![oid(&repo, "m1")]
        }
    );
    // The main worktree is not affected.
    assert_eq!(operation(&repo), RepositoryOperationState::None);
}
