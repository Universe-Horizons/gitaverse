//! Gitaverse git invocation (layer L4): everything between a domain request and a running git
//! process — locating git, hardened command construction, execution with scheduling, timeouts
//! and cancellation, stderr classification and the `cat-file --batch-command` pool.
//!
//! Port of `packages/git-cli-exec` (`@gitaverse/git-cli-exec`, module M-11), see
//! `docs/management/rust-port-plan.md`. Rules: `docs/documentation/rust-coding-standards.md`.
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `GitCommandBuilder.for(repo, inst)` | [`GitCommandBuilder::new`] (`&self` methods returning a new builder) |
//! | `GitCommand`, `validateCommand` | [`GitCommand`] (plain data), [`validate_command`] |
//! | `StderrClassifier`, `defaultStderrMatchers` | [`StderrClassifier`], [`default_stderr_matchers`] |
//! | `ProcessScheduler.acquire` → `Promise<Release>` | [`ProcessScheduler::acquire`] → [`Acquire`] future of a [`Release`](gitaverse_kernel::Release) guard |
//! | `GitExecutor.run(cmd, { maxStdoutBytes, ...o })` | [`GitExecutor::run`]`(cmd, RunOptions, &CallOptions)` |
//! | `GitExecutor.stream` → `{ stdout, stderr, done, stdin }` | [`GitStream`] with [`GitStdout`], [`GitStderr`], [`GitDone`], [`GitStdin`] |
//! | `GitRunner`, `TimingGitExecutor`, `LoggingGitExecutor` | [`GitRunner`] (object-safe), [`TimingGitExecutor`], [`LoggingGitExecutor`] (`tracing`) |
//! | `GitLocator`, `GitInstallation`, `RepoCapabilities` | [`GitLocator`], [`GitInstallation`], [`RepoCapabilities`] |
//! | `CatFileBatchPool` | [`CatFileBatchPool`] (plus [`CatFileBatchPool::run`], a reaper a host may spawn) |
//! | `path.posix`/`path.win32` (locator, engine `ctx.path`) | [`PathApi`] (shared with the engine crates) |
//!
//! Processes are spawned only through `ProcessSpawnerPort` from `gitaverse-ports`; the real
//! spawner lives in an adapter crate (and in this crate's integration tests until then). No
//! task is spawned: every handle drives the invocation it belongs to (see [`GitExecutor`]).

mod command;
mod errors;
mod exec;
mod locate;
mod paths;
mod pool;

#[cfg(test)]
mod test_support;

pub use command::{
    ALLOWED_CONFIG_KEYS, CancelMode, DEFAULT_GIT_TIMEOUT, EnvPolicy, GIT_SUBCOMMANDS, GitCommand,
    GitCommandBuilder, INHERITED_ENV_ALLOWLIST, PATHSPEC_ARGV_BUDGET, TRACE_ENV,
    filter_inherited_env, is_allowed_config_key, is_git_subcommand, validate_command,
};
pub use errors::{
    StderrClassifier, StderrInput, StderrMatcher, StderrPredicate, default_stderr_matchers,
    js_regex,
};
pub use exec::{
    Acquire, ClassMax, GitDone, GitExecutor, GitExecutorDeps, GitOutput, GitOutputMeta, GitRunner,
    GitStderr, GitStdin, GitStdout, GitStream, LoggingGitExecutor, PRIORITIES, PriorityCounts,
    ProcessScheduler, ProcessSchedulerOptions, RunOptions, SchedulerKey, SchedulerStats,
    TimingGitExecutor, default_max_concurrent,
};
pub use locate::{
    GitInstallation, GitLocator, GitLocatorDeps, MAX_COMMIT_GRAPH_PROBE_BYTES, PROBE_TIMEOUT,
    RefFormat, RepoCapabilities, capabilities_for, commit_graph_chunk_ids, compare_git_versions,
    git_at_least, minimum_git_version, parse_git_version, well_known_git_paths,
};
pub use paths::PathApi;
pub use pool::{
    CatFileBatchPool, CatFileBatchPoolOptions, CatFilePoolStats, ObjectContent, ObjectInfo,
    ObjectReadOptions,
};
