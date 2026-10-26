//! Binds the `BlamePort` contract to the CLI blame port over real git, cached and uncached
//! (every scenario). Port of `blame/blame.contract.int.test.ts` and of `bindBlameContract` in
//! `blame/__fixtures__/int.ts`.
//!
//! Each case builds its scenarios in their own isolated environment (TypeScript builds each
//! scenario once per file): Rust tests run on parallel threads.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

#[path = "contracts/blame.rs"]
mod blame;

use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;

use gitaverse_domain::Oid;
use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, ScenarioName};
use gitaverse_ports::BlamePort;
use gitaverse_testing::contract::{ContractScenarioName, ContractSubject, LocalBoxFuture};

use crate::blame::{BlameSubject, Labels};
use crate::support::{info_of, int_stack, real_blame};

/// A scenario repository with its environment; dropping it removes both (the repository
/// first: fields drop in declaration order).
struct Fixture {
    repo: Repo,
    #[allow(dead_code, reason = "kept alive until the repository is removed")]
    env: IsolatedGitEnv,
}

impl Labels for Fixture {
    fn oid(&self, label: &str) -> Oid {
        Oid::parse(self.repo.oid(label)).unwrap()
    }
}

/// The factory of a binding: builds the scenario, and a blame port over a fresh real stack.
fn factory(
    cache_max_bytes: Option<usize>,
) -> impl Fn(ContractScenarioName) -> LocalBoxFuture<'static, BlameSubject> + 'static {
    move |scenario| {
        Box::pin(async move {
            let name = ScenarioName::from_str(scenario.as_str()).unwrap();
            let env = IsolatedGitEnv::new();
            let repo = name
                .build(&env)
                .unwrap_or_else(|e| panic!("scenario {scenario} failed to build: {e:?}"));
            let stack = int_stack(&env);
            let port: Arc<dyn BlamePort> = Arc::new(real_blame(&stack, cache_max_bytes));
            let info = info_of(&repo);
            let fixture: Rc<dyn Labels> = Rc::new(Fixture { repo, env });
            ContractSubject::new(port, info, fixture)
        })
    }
}

/// One `#[test]` per case of the suite.
macro_rules! case_tests {
    ($cache:expr; $($case:ident),* $(,)?) => {
        $(
            #[test]
            #[ignore = "real-git"]
            fn $case() {
                let make = ContractMake::new(crate::factory($cache));
                smol::block_on(run_contract_case(&make, crate::blame::$case(&make)));
            }
        )*
    };
}

/// One `#[test]` per scenario of the sweep case.
macro_rules! sweep_tests {
    ($cache:expr; $($name:ident => $scenario:ident),* $(,)?) => {
        $(
            #[test]
            #[ignore = "real-git"]
            fn $name() {
                assert!(crate::blame::SCENARIOS.contains(&S::$scenario));
                let make = ContractMake::new(crate::factory($cache));
                smol::block_on(run_contract_case(
                    &make,
                    crate::blame::readme_blames_to_a_well_formed_cover_or_fails_cleanly(
                        &make,
                        S::$scenario,
                    ),
                ));
            }
        )*
    };
}

/// Binds every case (and the sweep, per scenario) to the port with `$cache` as its cache
/// capacity.
macro_rules! bind_blame_contract {
    ($label:ident, $cache:expr) => {
        mod $label {
            use gitaverse_testing::contract::{ContractMake, run_contract_case};

            case_tests!(
                $cache;
                attributes_a_changed_line_to_the_commit_that_changed_it,
                blames_an_older_revision_branch_ancestor_expression_full_id,
                follows_renames_hunks_carry_the_file_name_at_their_commit,
                unicode_and_spaced_paths,
                keeps_the_cr_of_crlf_files,
                sha256_repositories_report_64_digit_ids,
                a_shallow_boundary_is_reported_as_boundary,
                works_in_a_bare_repository,
                options_do_not_change_coverage_of_a_plain_file,
                errors_missing_path_unborn_head_unknown_revision_directory_aborted_signal,
                a_path_that_is_a_hostile_option_is_just_a_missing_file,
                cancel_ends_the_stream_with_cancelled,
            );

            /// `%s: README.md blames to a well-formed cover or fails cleanly`.
            mod readme_blames_to_a_well_formed_cover_or_fails_cleanly {
                use gitaverse_testing::contract::ContractScenarioName as S;
                use gitaverse_testing::contract::{ContractMake, run_contract_case};

                sweep_tests!(
                    $cache;
                    basic => Basic,
                    tracked_branch => TrackedBranch,
                    detached => Detached,
                    bare => Bare,
                    shallow => Shallow,
                    worktrees => Worktrees,
                    sha256 => Sha256,
                    unicode_paths => UnicodePaths,
                    crlf => Crlf,
                    octopus => Octopus,
                    orphan => Orphan,
                    binary => Binary,
                    renames => Renames,
                    empty => Empty,
                );
            }
        }
    };
}

bind_blame_contract!(git_cli_cached, None);
bind_blame_contract!(git_cli_uncached, Some(0));
