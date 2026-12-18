//! Gitaverse git fixtures (test crate, dev-dependency only): deterministic real-git repositories
//! for integration, contract and end-to-end tests.
//!
//! Port of `packages/git-fixtures` (`@gitaverse/git-fixtures`, module M-03), see
//! `docs/management/rust-port-plan.md` (wave 2). Built on `gitaverse-test-support`, whose
//! [`IsolatedGitEnv`], fixture dates and sync runner it extends instead of re-implementing them.
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `builder.ts`, `repo.ts`, `types.ts` | [`RepoFixture`], [`RepoFixtureBuilder`], [`Repo`] |
//! | `scenarios.ts` | [`ScenarioName`], [`scenario_names`] |
//! | `state.ts` | [`observable_state`], [`ObservableState`], [`ScenarioData`] |
//! | `large-repo.ts` | [`LargeRepoGenerator`] (`git fast-import`; `GITAVERSE_TEST_LARGE=1` for the 100k test) |
//! | `hooks.ts`, `external.ts`, `skip.ts`, `fs-utils.ts`, `bytes.ts` | [`build_hook_script`], [`with_external_git`], [`skip_unless_git`] and friends, [`remove_with_retry`], [`deterministic_bytes`] and friends |
//! | `env.ts`, `dates.ts`, `git-runner.ts` | [`IsolatedGitEnv`] and the date format re-exported from `gitaverse-test-support`; [`FixtureEnv`], [`DateSequence`], [`run_git`] added here |
//! | `git-cli-engine/src/{read,write}/__fixtures__/real-*.ts` | [`real_os`] |
//! | (Rust addition, F-195) | [`workspace_folder`], [`WorkspaceFolder`]: a folder full of repositories of every kind, for the scan of repositories in a folder (`cargo run -p gitaverse-git-fixtures --example workspace_folder -- <dir>` builds one for a demo) |
//! | (Rust addition, F-196, F-199) | [`arch`]: the architecture fixtures' shop as a real repository, one version or its history of three commits (`cargo run -p gitaverse-git-fixtures --example polyglot_history -- <dir>` builds one for a demo) |
//!
//! # Example
//!
//! ```no_run
//! use gitaverse_git_fixtures::{BranchOptions, CommitOptions, IsolatedGitEnv, RepoFixture};
//!
//! let env = IsolatedGitEnv::new();
//! let repo = RepoFixture::in_env(&env)
//!     .commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
//!     .branch("feature", BranchOptions::default())
//!     .build()?;
//! assert_eq!(repo.state()?.refs["refs/heads/feature"], repo.oid("a"));
//! # Ok::<(), gitaverse_kernel::AppError>(())
//! ```
//!
//! # Errors
//!
//! Fixture failures are [`AppError`](gitaverse_kernel::AppError)s: TypeScript's
//! `GitFixtureError`, `RangeError` and `Error` become `GitFailed`, `InvalidArgument` and
//! `PreconditionFailed` (see [`is_git_fixture_error`]). A few helpers used like assertions
//! ([`Repo::oid`], [`git_satisfies`]) panic instead.
//!
//! Like every test crate it may spawn processes and touch the file system; it never uses the
//! network, real credentials or the developer's git, GPG or SSH configuration.

// Test helpers report a broken test setup by panicking with a clear message, like an assertion
// (as in gitaverse-test-support).
#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::missing_panics_doc
)]

pub mod arch;
mod builder;
mod bytes;
mod dates;
mod env;
mod error;
mod external;
mod fs_utils;
mod git_runner;
mod hash;
mod hooks;
mod large_repo;
#[cfg(feature = "parsers-corpus")]
pub mod parsers_corpus;
pub mod real_os;
mod repo;
mod scenarios;
mod skip;
mod state;
mod workspace_folder;

pub use builder::{
    BranchOptions, CheckoutOptions, CommitOptions, ConflictSpec, FileContent, InitOptions,
    MergeOptions, Person, RemoteOptions, RepoFixture, RepoFixtureBuilder, RepoFixtureOptions,
    StashOptions, SubmoduleOptions, SubmoduleSource, TagOptions, WorktreeOptions,
};
pub use bytes::{
    DEFAULT_BYTES_SEED, SeededRandom, deterministic_bytes, hash_string, seeded_random, to_crlf,
};
pub use dates::{
    DateSequence, FIXTURE_DATE_STEP_SECONDS, FIXTURE_EPOCH_SECONDS, format_fixture_date,
};
pub use env::{
    FixtureEnv, IsolatedGitEnv, IsolatedGitEnvOptions, PINNED_ENV_KEYS, assemble_env,
    render_global_config,
};
pub use error::is_git_fixture_error;
pub use external::with_external_git;
pub use fs_utils::{
    RemoveOptions, keep_temporary_files, keep_temporary_files_in, remove_tree, remove_with_retry,
    remove_with_retry_using,
};
pub use git_runner::{DEFAULT_GIT_TIMEOUT, GitRun, GitRunOptions, run_git, run_git_ok, text};
pub use hooks::{build_hook_script, hook_file_mode, host_platform};
pub use large_repo::{
    FastImportStream, LargeRepoGenerator, LargeRepoOptions, LargeRepoResult, cache_key,
    fast_import_stream,
};
pub use repo::{GitCallOptions, GitCallResult, Repo, safe_join};
pub use scenarios::{Recipe, SCENARIO_NAMES, ScenarioName, scenario_names};
pub use skip::{
    Skip, Version, current_platform, git_satisfies, has_tool, installed_git_version, is_os,
    parse_git_version, skip_unless_git, skip_unless_os, skip_unless_tool, version_satisfies,
};
pub use state::{
    HeadKind, HeadState, ObservableState, ScenarioCommit, ScenarioData, ScenarioSignature,
    ScenarioStash, ScenarioSubmodule, ScenarioTag, ScenarioTreeEntry, ScenarioWorktree, blob_oid,
    observable_state, snapshot_of,
};
pub use workspace_folder::{WorkspaceFolder, workspace_folder};
