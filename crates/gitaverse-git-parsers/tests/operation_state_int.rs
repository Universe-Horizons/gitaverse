//! Integration (I): `OperationStateReader` and `StatusV2Parser` against repositories left in the
//! middle of merge, rebase (merge and apply backends), cherry-pick, revert and bisect by real
//! git. Port of `src/status/operation-state.int.test.ts`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::future::Future;
use std::path::Path;

use common::fixture::{Fixture, GitOpts, Repo};
use gitaverse_domain::{
    ConflictKind, HeadKind, Oid, RefName, RepositoryInfo, RepositoryOperationState, StatusCode,
    UntrackedMode,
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

fn expect_fail() -> GitOpts<'static> {
    GitOpts {
        expect_fail: true,
        ..GitOpts::default()
    }
}

fn info(repo: &Repo<'_>) -> RepositoryInfo {
    let mut args = vec!["-c", "core.quotepath=false"];
    args.extend_from_slice(&RevParseParser::ARGS);
    let out = repo.git(&args, expect_fail());
    let mut sym_args = vec!["-c", "core.quotepath=false"];
    sym_args.extend_from_slice(&RevParseParser::SYMBOLIC_REF_ARGS);
    let sym = repo.git(&sym_args, expect_fail());
    RevParseParser::new()
        .parse_all(&out.stdout, &repo.path_str(), &sym.stdout)
        .unwrap()
        .info
}

fn read(info: &RepositoryInfo) -> RepositoryOperationState {
    smol::block_on(OperationStateReader::new(StdFs).read(info, &CallOptions::default())).unwrap()
}

fn operation(repo: &Repo<'_>) -> RepositoryOperationState {
    read(&info(repo))
}

fn status(repo: &Repo<'_>) -> StatusV2Result {
    let out = repo.git(
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
        GitOpts::default(),
    );
    StatusV2Parser::new()
        .parse_all(&out.stdout, &StatusV2Options::new(UntrackedMode::All))
        .unwrap()
}

/// Two branches editing the same line of `f.txt`, plus a clean commit on topic.
fn diverged(b: Fixture<'_>) -> Fixture<'_> {
    b.commit_files("base", &[("f.txt", "base\n")])
        .branch("topic", None, true)
        .commit_files("t1", &[("f.txt", "topic\n")])
        .commit_files("t2", &[("other.txt", "other\n")])
        .checkout("main")
        .commit_files("m1", &[("f.txt", "main\n")])
}

fn oid(repo: &Repo<'_>, label: &str) -> Oid {
    Oid::parse(&repo.oid(label)).unwrap()
}

fn topic() -> RefName {
    RefName::parse("refs/heads/topic").unwrap()
}

#[test]
#[ignore = "real-git"]
fn reports_none_for_a_clean_repository() {
    let env = IsolatedGitEnv::new();
    let repo = Fixture::new(&env)
        .commit_files("a", &[("a.txt", "a\n")])
        .build();
    assert_eq!(operation(&repo), RepositoryOperationState::None);
}

#[test]
#[ignore = "real-git"]
fn reports_a_conflicted_merge_with_its_head_and_the_unmerged_entry() {
    let env = IsolatedGitEnv::new();
    let repo = diverged(Fixture::new(&env)).build();
    repo.git(&["merge", "topic"], expect_fail());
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
    let repo = diverged(Fixture::new(&env)).checkout("topic").build();
    repo.git(&["rebase", "--merge", "main"], expect_fail());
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
    let repo = diverged(Fixture::new(&env)).checkout("topic").build();
    repo.git(&["rebase", "-i", "main"], expect_fail());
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
    let repo = diverged(Fixture::new(&env)).checkout("topic").build();
    repo.git(&["rebase", "--apply", "main"], expect_fail());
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
    let pick = diverged(Fixture::new(&env)).build();
    pick.git(&["cherry-pick", &pick.oid("t1")], expect_fail());
    assert_eq!(
        operation(&pick),
        RepositoryOperationState::CherryPick {
            head: oid(&pick, "t1")
        }
    );

    let revert = Fixture::new(&env)
        .commit_files("a", &[("f.txt", "one\n")])
        .commit_files("b", &[("f.txt", "two\n")])
        .commit_files("c", &[("f.txt", "three\n")])
        .build();
    revert.git(&["revert", "--no-edit", &revert.oid("b")], expect_fail());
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
    let repo = Fixture::new(&env)
        .commit_files("a", &[("f.txt", "1\n")])
        .commit_files("b", &[("f.txt", "2\n")])
        .commit_files("c", &[("f.txt", "3\n")])
        .build();
    repo.git(
        &["bisect", "start", &repo.oid("c"), &repo.oid("a")],
        GitOpts::default(),
    );
    assert_eq!(operation(&repo), RepositoryOperationState::Bisect);
}

#[test]
#[ignore = "real-git"]
fn reads_the_per_worktree_state_of_a_linked_worktree() {
    let env = IsolatedGitEnv::new();
    let repo = diverged(Fixture::new(&env))
        .worktree("wt", Some("topic"), false)
        .build();
    let list = repo.git(&["worktree", "list", "--porcelain"], GitOpts::default());
    let wt_path = String::from_utf8_lossy(&list.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .nth(1)
        .expect("linked worktree missing")
        .to_owned();
    let cwd = Some(Path::new(&wt_path));
    repo.git(
        &["merge", "main"],
        GitOpts {
            cwd,
            stdin: None,
            expect_fail: true,
        },
    );
    let in_wt = GitOpts {
        cwd,
        stdin: None,
        expect_fail: true,
    };
    let out = repo.git(&RevParseParser::ARGS, in_wt);
    let sym = repo.git(&RevParseParser::SYMBOLIC_REF_ARGS, in_wt);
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
