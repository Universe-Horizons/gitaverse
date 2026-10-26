//! Contracts of `ResetPort` and `RevertPort` (ADR-0003 layer C; port of
//! `reset-revert.contract.ts`).

use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{ResetMode, ResetOptions, ResetPort, RevertOptions, RevertPort};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{
    WriteSubject, expect_err, git, o, oid, read_worktree, rev, run_git, spec, staged_paths,
    unstaged_paths, unwrap, write,
};

/// The subject of the reset cases.
pub type ResetSubject = WriteSubject<dyn ResetPort>;
/// The subject of the revert cases.
pub type RevertSubject = WriteSubject<dyn RevertPort>;

fn reset(target: &str, mode: ResetMode) -> ResetOptions {
    ResetOptions {
        target: rev(target),
        mode,
        paths: Vec::new(),
    }
}

/// `ResetPort` cases.
pub mod reset_cases {
    use super::*;

    type Make = ContractMake<ResetSubject>;

    pub async fn soft_keeps_index_and_worktree(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        unwrap(
            s.port
                .reset(&s.info, &reset(repo.oid("b"), ResetMode::Soft), &o())
                .await,
        );
        assert_eq!(git(repo, &["rev-parse", "HEAD"]), repo.oid("b"));
        assert_eq!(staged_paths(repo), ["docs/guide.md"]);
    }

    pub async fn mixed_resets_the_index_and_keeps_the_worktree(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        unwrap(
            s.port
                .reset(&s.info, &reset(repo.oid("b"), ResetMode::Mixed), &o())
                .await,
        );
        assert_eq!(staged_paths(repo), Vec::<String>::new());
        assert_eq!(
            read_worktree(repo, "docs/guide.md").as_deref(),
            Some("# Guide\n")
        );
    }

    pub async fn hard_resets_everything(make: &Make) {
        let s = make.make(S::DirtyTree).await;
        let repo = &s.repo.repo;
        unwrap(
            s.port
                .reset(&s.info, &reset("HEAD", ResetMode::Hard), &o())
                .await,
        );
        assert_eq!(staged_paths(repo), Vec::<String>::new());
        assert_eq!(unstaged_paths(repo), Vec::<String>::new());
        assert_eq!(read_worktree(repo, "tracked.txt").as_deref(), Some("one\n"));
    }

    pub async fn keep_moves_head_keeping_unrelated_local_changes_would_overwrite_otherwise(
        make: &Make,
    ) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        write(repo, "src/index.ts", "local\n");
        unwrap(
            s.port
                .reset(&s.info, &reset(repo.oid("b"), ResetMode::Keep), &o())
                .await,
        );
        assert_eq!(
            read_worktree(repo, "src/index.ts").as_deref(),
            Some("local\n")
        );
        write(repo, "README.md", "local readme\n");
        expect_err(
            s.port
                .reset(&s.info, &reset(repo.oid("a"), ResetMode::Keep), &o())
                .await,
            ErrorCode::WouldOverwrite,
        );
        assert_eq!(git(repo, &["rev-parse", "HEAD"]), repo.oid("b"));
    }

    pub async fn resets_index_entries_of_paths_mixed_only(make: &Make) {
        let s = make.make(S::DirtyTree).await;
        let repo = &s.repo.repo;
        let with_paths = |mode| ResetOptions {
            paths: vec![spec("staged.txt")],
            ..reset("HEAD", mode)
        };
        unwrap(
            s.port
                .reset(&s.info, &with_paths(ResetMode::Mixed), &o())
                .await,
        );
        let staged = staged_paths(repo);
        assert!(!staged.contains(&"staged.txt".to_owned()));
        assert!(staged.contains(&"added.txt".to_owned()));
        expect_err(
            s.port
                .reset(&s.info, &with_paths(ResetMode::Hard), &o())
                .await,
            ErrorCode::InvalidArgument,
        );
    }

    pub async fn reports_unknown_revision_for_an_unknown_target(make: &Make) {
        let s = make.make(S::Basic).await;
        expect_err(
            s.port
                .reset(&s.info, &reset("no-such-rev", ResetMode::Hard), &o())
                .await,
            ErrorCode::UnknownRevision,
        );
    }
}

/// `RevertPort` cases.
pub mod revert_cases {
    use super::*;

    type Make = ContractMake<RevertSubject>;

    fn revert(oids: &[&str]) -> RevertOptions {
        RevertOptions {
            oids: oids.iter().map(|o| oid(o)).collect(),
            ..RevertOptions::default()
        }
    }

    pub async fn creates_an_inverse_commit(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        unwrap(
            s.port
                .revert(&s.info, &revert(&[repo.oid("b")]), &o())
                .await,
        );
        assert_eq!(read_worktree(repo, "README.md").as_deref(), Some("hello\n"));
        assert_eq!(git(repo, &["rev-parse", "HEAD^"]), repo.oid("c"));
        assert!(git(repo, &["log", "-1", "--format=%s"]).contains("Revert"));
    }

    pub async fn reverts_several_commits_or_stages_only_with_no_commit(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        unwrap(
            s.port
                .revert(
                    &s.info,
                    &RevertOptions {
                        no_commit: true,
                        ..revert(&[repo.oid("c"), repo.oid("b")])
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(git(repo, &["rev-parse", "HEAD"]), repo.oid("c"));
        let mut staged = staged_paths(repo);
        staged.sort();
        assert_eq!(staged, ["README.md", "docs/guide.md"]);
    }

    pub async fn reports_conflict_and_leaves_the_revert_in_progress(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        write(repo, "README.md", "diverged\n");
        run_git(repo, &["commit", "-q", "-am", "diverge"]);
        expect_err(
            s.port
                .revert(&s.info, &revert(&[repo.oid("b")]), &o())
                .await,
            ErrorCode::Conflict,
        );
        assert_eq!(git(repo, &["rev-parse", "REVERT_HEAD"]), repo.oid("b"));
    }

    pub async fn needs_mainline_for_a_merge(make: &Make) {
        let s = make.make(S::Octopus).await;
        let repo = &s.repo.repo;
        let merge = revert(&[repo.oid("octopus")]);
        expect_err(
            s.port.revert(&s.info, &merge, &o()).await,
            ErrorCode::InvalidArgument,
        );
        unwrap(
            s.port
                .revert(
                    &s.info,
                    &RevertOptions {
                        mainline: Some(1),
                        ..merge
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(read_worktree(repo, "one.txt"), None);
    }

    /// The fractional `mainline: 1.5` row cannot be expressed with Rust's `u32`.
    pub async fn refuses_an_empty_list_and_a_bad_mainline(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        expect_err(
            s.port.revert(&s.info, &revert(&[]), &o()).await,
            ErrorCode::InvalidArgument,
        );
        expect_err(
            s.port
                .revert(
                    &s.info,
                    &RevertOptions {
                        mainline: Some(0),
                        ..revert(&[repo.oid("b")])
                    },
                    &o(),
                )
                .await,
            ErrorCode::InvalidArgument,
        );
    }
}

/// Binds the `ResetPort` suite: one `#[test]` per case.
macro_rules! reset_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::reset_revert::reset_cases, $make;
            soft_keeps_index_and_worktree,
            mixed_resets_the_index_and_keeps_the_worktree,
            hard_resets_everything,
            keep_moves_head_keeping_unrelated_local_changes_would_overwrite_otherwise,
            resets_index_entries_of_paths_mixed_only,
            reports_unknown_revision_for_an_unknown_target,
        );
    };
}

/// Binds the `RevertPort` suite: one `#[test]` per case.
macro_rules! revert_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::reset_revert::revert_cases, $make;
            creates_an_inverse_commit,
            reverts_several_commits_or_stages_only_with_no_commit,
            reports_conflict_and_leaves_the_revert_in_progress,
            needs_mainline_for_a_merge,
            refuses_an_empty_list_and_a_bad_mainline,
        );
    };
}
