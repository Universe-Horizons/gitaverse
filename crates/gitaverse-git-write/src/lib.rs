//! Gitaverse write engine (layer L4): the git CLI implementation of the write ports
//! (working tree, commit, branch, tag, stash, reset, revert, ref update, worktree, submodule,
//! hooks) and `MaintenancePort`.
//!
//! Port of `packages/git-cli-engine/src/write` (module M-14), see
//! `docs/management/rust-port-plan.md` (wave 2, engine split). Deviations from TypeScript are
//! listed in this crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `createGitCliWriteEngine(deps)` | [`create_git_cli_write_engine`] → [`WriteEngine`](gitaverse_ports::WriteEngine) |
//! | `GitCliWriteEngineDeps` (`logger` included) | [`GitCliWriteEngineDeps`] (no logger: `tracing`) |
//! | `PoolRegistry.disposeFor` → `Promise<void>` | [`PoolRegistry::dispose_for`] → `BoxFuture<Result<()>>` (an `Err` is logged, not returned) |
//! | `write/internal/context.ts` | [`internal`] |
//!
//! Notes carried over from the TypeScript module (see `write/index.ts`):
//!
//! 1. Error refinement: besides the shared `StderrClassifier`, each port maps the git messages
//!    the classifier leaves as `GitFailed` (e.g. `reset --keep` → `WouldOverwrite`, dirty
//!    `worktree remove` → `UnstagedChanges`, revert conflicts → `Conflict`). `git commit`
//!    prints nothing of its own when a hook refuses, so a commit failure that git leaves
//!    unexplained while a `pre-commit`/`prepare-commit-msg`/`commit-msg` hook is enabled
//!    becomes `HookRejected` with `details.hookOutput` and `details.hooks`. A signing failure
//!    (classified `PreconditionFailed`/`signingFailed`) becomes `AuthFailed`.
//! 2. `HooksPort::set_enabled` renames only: `FileSystemPort` cannot change permission bits,
//!    so a hook whose file is not executable stays reported as disabled after enabling.
//! 3. `StashPort::create` with paths has no git porcelain equivalent (`stash create` takes no
//!    pathspec); it builds git's stash commit shape with a temporary index under the git
//!    directory (removed afterwards). `rename` honours cancellation only before its first
//!    `drop`; once started it completes, restoring entries on failure.
//! 4. `MaintenancePort::has_commit_graph` reads the (tip) commit-graph file whole to find
//!    Bloom chunks; files above 256 MiB report `changed_paths: false`.
//! 5. git-exec's always-on `--literal-pathspecs`: a `stash push --include-untracked` or
//!    `--keep-index` without paths passes the magic pathspec `:(top)*`. `git stash` also fails
//!    without any message while `index.lock` exists; that case is `IndexLocked`.
//! 6. Init (F-028) is `RepositoryDiscoveryPort::init` (read engine): the write engine has no
//!    init port.
//!
//! Shared with sibling engine crates:
//!
//! - [`PoolRegistry`] (crate root, as in TS `write/index.ts`): `gitaverse-git-remote` takes
//!   one.
//! - [`internal`] (public but engine-internal): `WriteContext`, `Refinement`, `refine`,
//!   `recode`, `stderr_of`, `aborted`, `oid_from_output`, `text`, `without_signal`,
//!   `invalid_argument`, `engine_error`, `PathApi`. `gitaverse-git-rewrite` builds on it.
//! - `test_support` (feature `test-support`): `FakePools`, `ARGV_PREFIX`,
//!   `strip_argv_prefix`, `fake_repo`, `repo_info`, `sha`, `unwrap`.

mod branch;
mod commit;
mod engine;
mod hooks;
pub mod internal;
mod maintenance;
mod ref_update;
mod reset;
mod revert;
mod stash;
mod submodule;
mod tag;
mod working_tree;
mod worktree;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod branch_tag_tests;
#[cfg(test)]
mod commit_tests;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod plumbing_tests;
#[cfg(test)]
mod props;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions on log records, as in gitaverse-testing"
)]
mod repo_admin_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions on log records, as in gitaverse-testing"
)]
mod stash_tests;
#[cfg(test)]
mod working_tree_tests;

pub use engine::create_git_cli_write_engine;
pub use internal::{GitCliWriteEngineDeps, PoolRegistry};
