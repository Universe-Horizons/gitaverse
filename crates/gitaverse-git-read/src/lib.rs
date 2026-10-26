//! Gitaverse read engine (layer L4): the git CLI implementation of the read ports
//! (discovery, graph source, commit log, refs, status, diff, blob, file history, config).
//!
//! Port of `packages/git-cli-engine/src/read` (module M-13), see
//! `docs/management/rust-port-plan.md` (wave 2, engine split). Deviations from TypeScript go in
//! this crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `createGitCliReadEngine(deps)` | [`create_git_cli_read_engine`]`(`[`GitCliReadEngineDeps`]`)` |
//! | `GitCliReadEngine` (`ReadEngine & { dispose }`) | [`GitCliReadEngine`]: `Deref` to [`ReadEngine`](gitaverse_ports::ReadEngine), `dispose()`, `into_git_engine()` |
//! | `deps.pool: (repo) => CatFileBatchPool` | [`PoolFactory`] returning an `Arc<dyn` [`ObjectPool`]`>` (implemented by `CatFileBatchPool`) |
//! | `deps.capabilitiesOverride: Partial<GitCapabilities>` | [`CapabilitiesOverride`] |
//! | `deps.logger` | none: the engine logs through `tracing` |
//! | `read/internal/{context,args}.ts` | [`internal`] |
//! | `read/__fixtures__/{helpers,scripted-pool}.ts` | `test_support` (feature `test-support`) |
//!
//! Notes carried over from the TypeScript barrel:
//!
//! 1. `deps.executor` is any [`GitRunner`](gitaverse_git_exec::GitRunner), so decorated
//!    executors can be passed. Additive `deps.graph_batch_size`.
//! 2. `deps.pool(repo)` is called at most once per worktree (repository id plus git directory);
//!    the engine owns those pools and `dispose()` stops them.
//! 3. Commit details (`log.commit`/`commits`) use one `git log --no-walk=unsorted --stdin`; the
//!    pool only identifies the first missing id. Search uses `git log`; `containing_refs` uses
//!    `for-each-ref --contains` (full ref names). Text matched in author/committer fields and
//!    `sha_prefix` are applied client-side, with limit/skip then applied client-side too.
//!    Patterns are extended regular expressions; fixed text is escaped.
//! 4. Combined diffs: `DiffSpec::Commit { parent: All }` runs one diff per parent and keeps the
//!    files that differ from every parent (hunks against the first parent);
//!    `combined_summary(oids)` is the union of each commit's first-parent changes, sorted by
//!    path. The worktree diff uses `-2` so unmerged paths are two-sided patches against "ours".
//! 5. The read contract suites live in this crate's `tests/contracts/` (engine-only suites,
//!    rust-port-plan.md §4) and are bound to the real engine by `tests/*_contract_int.rs`.
//! 6. `ConfigPort::list` drops entries of scope `command`; `list(None)` reads `--system` and
//!    `--global` separately. Credential-like keys are refused by `set`/`unset`. A locked config
//!    file is reported as `Io`.
//! 7. `RefsPort::enrich` leaves `ahead_behind_head` absent while HEAD is unborn; refs that do
//!    not peel to a commit have none either.
//!
//! Shared with sibling engine crates (the dependency direction allows only downward use):
//!
//! - [`internal`] (public but engine-internal): `ReadContext`, `read_command`, `run_git`,
//!   `stream_parsed`, `engine_error`, the argument validators. `gitaverse-git-blame` builds on
//!   it.
//! - `test_support` (feature `test-support`): the git-exec-level test helpers of
//!   `read/__fixtures__` (`fake_installation`, `strip_prefix`, `ScriptedPool`, the real-git
//!   stack wiring) that blame and rewrite tests reuse.

mod blob;
mod commit_log;
mod config;
mod diff;
mod discovery;
mod engine;
mod file_history;
mod graph_source;
pub mod internal;
mod op_state;
mod pool;
mod refs;
mod status;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod test_util;

#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod blob_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod commit_log_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod config_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod context_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod diff_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod discovery_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod engine_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod file_history_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod graph_source_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod read_prop_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod refs_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod status_tests;

pub use blob::SNIFF_BYTES;
pub use diff::empty_tree_oid;
pub use engine::{
    CapabilitiesOverride, GitCliReadEngine, GitCliReadEngineDeps, PoolFactory,
    create_git_cli_read_engine,
};
pub use pool::ObjectPool;
pub use refs::INTERNAL_REF_PREFIX;
