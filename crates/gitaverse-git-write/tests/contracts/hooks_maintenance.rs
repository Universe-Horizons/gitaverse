//! Contracts of `HooksPort` and `MaintenancePort` (ADR-0003 layer C; port of
//! `hooks-maintenance.contract.ts`).

use gitaverse_git_fixtures::GitCallOptions;
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    CommitGraphInfo, CommitGraphWriteOptions, GcOptions, HookInfo, HooksPort, MaintenancePort,
};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{WriteSubject, chmod, expect_err, git, git_maybe, o, run_git, unwrap};

/// The subject of the hooks cases.
pub type HooksSubject = WriteSubject<dyn HooksPort>;
/// The subject of the maintenance cases.
pub type MaintenanceSubject = WriteSubject<dyn MaintenancePort>;

/// `HooksPort` cases.
pub mod hooks_cases {
    use super::*;

    type Make = ContractMake<HooksSubject>;

    pub async fn resolves_the_default_hooks_directory_and_core_hooks_path_relative_to_the_worktree(
        make: &Make,
    ) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        assert_eq!(
            unwrap(s.port.hooks_path(&s.info, &o()).await),
            repo.common_dir().join("hooks")
        );
        run_git(repo, &["config", "core.hooksPath", ".githooks"]);
        assert_eq!(
            unwrap(s.port.hooks_path(&s.info, &o()).await),
            repo.path().join(".githooks")
        );
        let absolute = repo.path().join("elsewhere").join("hooks");
        run_git(
            repo,
            &["config", "core.hooksPath", &absolute.to_string_lossy()],
        );
        assert_eq!(unwrap(s.port.hooks_path(&s.info, &o()).await), absolute);
    }

    pub async fn lists_active_hooks_as_enabled_and_samples_as_disabled_sorted(make: &Make) {
        let s = make.make(S::HooksReject).await;
        let repo = &s.repo.repo;
        let hooks = unwrap(s.port.list(&s.info, &o()).await);
        let by_name = |n: &str| hooks.iter().find(|h| h.name == n).cloned();
        assert_eq!(
            by_name("pre-commit"),
            Some(HookInfo {
                name: "pre-commit".to_owned(),
                path: repo.common_dir().join("hooks").join("pre-commit"),
                enabled: true,
            })
        );
        assert_eq!(by_name("commit-msg").map(|h| h.enabled), Some(true));
        let names: Vec<&str> = hooks.iter().map(|h| h.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
        assert!(
            hooks
                .iter()
                .filter(|h| h.path.to_string_lossy().ends_with(".sample"))
                .all(|h| !h.enabled)
        );
    }

    pub async fn reports_a_non_executable_hook_as_disabled_and_ignores_unknown_files(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        let dir = repo.path().join("h");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("pre-push"), "#!/bin/sh\n").expect("write");
        chmod(&dir.join("pre-push"), 0o644);
        std::fs::write(dir.join("README"), "not a hook\n").expect("write");
        std::fs::create_dir(dir.join("pre-commit.d")).expect("mkdir");
        run_git(repo, &["config", "core.hooksPath", "h"]);
        let hooks = unwrap(s.port.list(&s.info, &o()).await);
        assert_eq!(
            hooks.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            ["pre-push"]
        );
        assert_eq!(hooks[0].enabled, cfg!(windows));
    }

    pub async fn returns_an_empty_list_when_the_hooks_directory_is_missing(make: &Make) {
        let s = make.make(S::Basic).await;
        run_git(&s.repo.repo, &["config", "core.hooksPath", "missing-dir"]);
        assert_eq!(unwrap(s.port.list(&s.info, &o()).await), vec![]);
    }

    pub async fn disables_and_enables_by_renaming_idempotently(make: &Make) {
        let s = make.make(S::HooksReject).await;
        let dir = s.repo.repo.common_dir().join("hooks");
        let enabled_of = |hooks: Vec<HookInfo>| {
            hooks
                .into_iter()
                .find(|h| h.name == "pre-push")
                .map(|h| h.enabled)
        };
        unwrap(s.port.set_enabled(&s.info, "pre-push", false, &o()).await);
        assert!(!dir.join("pre-push").exists());
        assert!(dir.join("pre-push.sample").exists());
        unwrap(s.port.set_enabled(&s.info, "pre-push", false, &o()).await);
        assert_eq!(
            enabled_of(unwrap(s.port.list(&s.info, &o()).await)),
            Some(false)
        );
        unwrap(s.port.set_enabled(&s.info, "pre-push", true, &o()).await);
        unwrap(s.port.set_enabled(&s.info, "pre-push", true, &o()).await);
        assert_eq!(
            enabled_of(unwrap(s.port.list(&s.info, &o()).await)),
            Some(true)
        );
    }

    pub async fn enables_a_stock_sample(make: &Make) {
        let s = make.make(S::Basic).await;
        let dir = s.repo.repo.common_dir().join("hooks");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("pre-rebase.sample"), "#!/bin/sh\nexit 0\n").expect("write");
        chmod(&dir.join("pre-rebase.sample"), 0o755);
        unwrap(s.port.set_enabled(&s.info, "pre-rebase", true, &o()).await);
        let hook = unwrap(s.port.list(&s.info, &o()).await)
            .into_iter()
            .find(|h| h.name == "pre-rebase");
        assert_eq!(
            hook,
            Some(HookInfo {
                name: "pre-rebase".to_owned(),
                path: dir.join("pre-rebase"),
                enabled: true,
            })
        );
    }

    pub async fn refuses_names_that_are_not_one_file_name_not_found_for_unknown_hooks(make: &Make) {
        let s = make.make(S::Basic).await;
        for bad in ["../evil", "a/b", "a\\b", ".hidden", "", "x\0y", ".."] {
            expect_err(
                s.port.set_enabled(&s.info, bad, true, &o()).await,
                ErrorCode::InvalidArgument,
            );
        }
        expect_err(
            s.port
                .set_enabled(&s.info, "post-nothing", true, &o())
                .await,
            ErrorCode::NotFound,
        );
    }
}

/// `MaintenancePort` cases.
pub mod maintenance_cases {
    use super::*;

    type Make = ContractMake<MaintenanceSubject>;

    fn graph(present: bool, changed_paths: bool) -> CommitGraphInfo {
        CommitGraphInfo {
            present,
            changed_paths,
        }
    }

    // commit-graph

    pub async fn has_none_at_first_then_one_with_changed_path_filters_after_writing(make: &Make) {
        let s = make.make(S::Basic).await;
        assert_eq!(
            unwrap(s.port.has_commit_graph(&s.info, &o()).await),
            graph(false, false)
        );
        unwrap(
            s.port
                .write_commit_graph(
                    &s.info,
                    &CommitGraphWriteOptions {
                        changed_paths: true,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            unwrap(s.port.has_commit_graph(&s.info, &o()).await),
            graph(true, true)
        );
    }

    pub async fn writes_without_changed_paths(make: &Make) {
        let s = make.make(S::Basic).await;
        unwrap(
            s.port
                .write_commit_graph(
                    &s.info,
                    &CommitGraphWriteOptions {
                        changed_paths: false,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            unwrap(s.port.has_commit_graph(&s.info, &o()).await),
            graph(true, false)
        );
    }

    pub async fn reads_a_split_commit_graph_chain(make: &Make) {
        let s = make.make(S::Basic).await;
        run_git(
            &s.repo.repo,
            &[
                "commit-graph",
                "write",
                "--reachable",
                "--split",
                "--changed-paths",
            ],
        );
        assert_eq!(
            unwrap(s.port.has_commit_graph(&s.info, &o()).await),
            graph(true, true)
        );
    }

    pub async fn works_in_bare_and_sha256_repositories(make: &Make) {
        for scenario in [S::Bare, S::Sha256] {
            let s = make.make(scenario).await;
            unwrap(
                s.port
                    .write_commit_graph(
                        &s.info,
                        &CommitGraphWriteOptions {
                            changed_paths: true,
                        },
                        &o(),
                    )
                    .await,
            );
            assert!(unwrap(s.port.has_commit_graph(&s.info, &o()).await).present);
        }
    }

    // gc

    pub async fn prunes_unreachable_objects_with_prune_now(make: &Make) {
        let s = make.make(S::Basic).await;
        let repo = &s.repo.repo;
        let written = repo
            .git_with(
                &["hash-object", "-w", "--stdin"],
                &GitCallOptions::stdin("dangling ✓\n".as_bytes().to_vec()),
            )
            .expect("hash-object");
        let dangling = String::from_utf8_lossy(&written.stdout).trim().to_owned();
        unwrap(
            s.port
                .gc(
                    &s.info,
                    &GcOptions {
                        prune: Some("now".to_owned()),
                        auto: false,
                    },
                    &o(),
                )
                .await,
        );
        assert_ne!(git_maybe(repo, &["cat-file", "-e", &dangling]).code, 0);
        assert_eq!(git(repo, &["rev-parse", "HEAD"]), repo.oid("c"));
    }

    pub async fn runs_with_auto_and_refuses_an_invalid_prune_expiry(make: &Make) {
        let s = make.make(S::Basic).await;
        unwrap(
            s.port
                .gc(
                    &s.info,
                    &GcOptions {
                        prune: None,
                        auto: true,
                    },
                    &o(),
                )
                .await,
        );
        expect_err(
            s.port
                .gc(
                    &s.info,
                    &GcOptions {
                        prune: Some(String::new()),
                        auto: false,
                    },
                    &o(),
                )
                .await,
            ErrorCode::InvalidArgument,
        );
    }
}

/// Binds the `HooksPort` suite: one `#[test]` per case.
macro_rules! hooks_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::hooks_maintenance::hooks_cases, $make;
            resolves_the_default_hooks_directory_and_core_hooks_path_relative_to_the_worktree,
            lists_active_hooks_as_enabled_and_samples_as_disabled_sorted,
            reports_a_non_executable_hook_as_disabled_and_ignores_unknown_files,
            returns_an_empty_list_when_the_hooks_directory_is_missing,
            disables_and_enables_by_renaming_idempotently,
            enables_a_stock_sample,
            refuses_names_that_are_not_one_file_name_not_found_for_unknown_hooks,
        );
    };
}

/// Binds the `MaintenancePort` suite: one `#[test]` per case.
macro_rules! maintenance_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::hooks_maintenance::maintenance_cases, $make;
            has_none_at_first_then_one_with_changed_path_filters_after_writing,
            writes_without_changed_paths,
            reads_a_split_commit_graph_chain,
            works_in_bare_and_sha256_repositories,
            prunes_unreachable_objects_with_prune_now,
            runs_with_auto_and_refuses_an_invalid_prune_expiry,
        );
    };
}
