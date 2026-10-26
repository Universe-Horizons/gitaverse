//! Gitaverse blame engine (layer L4): `git blame --porcelain` over the read engine's context,
//! the porcelain parser and the blame cache (`CachingBlamePort`).
//!
//! Port of `packages/git-cli-engine/src/blame` (module M-49), see
//! `docs/management/rust-port-plan.md` (wave 2, engine split). `BlamePort` and its records are
//! in `gitaverse-ports`. Builds on `gitaverse-git-read`'s `internal` module (TS imports
//! `read/internal/context.ts`); its tests reuse that crate's `test-support` helpers.
//! Deviations from TypeScript go in this crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `createGitCliBlame(deps)` | [`create_git_cli_blame`]`(`[`GitCliBlameDeps`]`)` |
//! | `GitCliBlame` (`BlamePort & { cache }`) | [`GitCliBlame`]: implements [`BlamePort`], [`cache()`](GitCliBlame::cache) |
//! | `deps.cacheMaxBytes?: number` | `cache_max_bytes: Option<usize>` (`Some(0)` disables the cache) |
//! | `deps.logger` | none: the engine logs through `tracing` |
//! | `BlameCli`, `blameCommand` | [`BlameCli`], [`blame_command`] |
//! | `BlameCache`, `CachingBlamePort`, `defaultBlameCacheBytes`, `estimateHunksBytes` | [`BlameCache`], [`CachingBlamePort`], [`DEFAULT_BLAME_CACHE_BYTES`], [`estimate_hunks_bytes`] |
//! | `BlamePorcelainParser` | [`BlamePorcelainParser`] (implements `StreamingParser`) |
//! | `BlamePort`, `BlameHunk`, `BlameOptions` (`types.ts`) | re-exported from `gitaverse-ports` |
//!
//! Notes carried over from the TypeScript barrel:
//!
//! 1. `--porcelain` (file order, content included) is used rather than `--incremental`: the
//!    latter emits hunks in discovery order without content, which is not a usable stream. git
//!    prints porcelain entries once blaming finished, so hunks arrive at the end of the run; the
//!    parser itself is incremental and bounded by the largest entry.
//! 2. Rename following is git's: blame walks history across renames and each hunk reports the
//!    file's name at its commit (`path`) and the previous version (`previous`).
//! 3. The cache is keyed by (repository id and common dir, resolved commit id, path, flags):
//!    the revision is resolved with one `rev-parse --verify <rev>^{commit}` first, so moving
//!    refs are never stale. A full object id skips that call.
//! 4. Line content keeps a CR of CRLF endings and is decoded as lossy UTF-8; a BOM at the start
//!    of the first line is preserved.
//! 5. `blame` does not accept `--end-of-options`; the command builder omits it for this
//!    subcommand and the revision/path are protected by the `Revspec` invariant and `--`.
//! 6. The `BlamePort` contract suite lives in this crate's `tests/contracts/` (an engine-only
//!    suite, rust-port-plan.md §4) and is bound to the port over real git, cached and uncached,
//!    by `tests/blame_contract_int.rs`.

mod blame_cli;
mod cache;
mod engine;
mod porcelain_parser;

#[cfg(test)]
mod test_util;

#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod blame_cli_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod cache_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod porcelain_parser_prop_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter commit ids are kept"
)]
mod porcelain_parser_tests;

pub use blame_cli::{BlameCli, blame_command};
pub use cache::{BlameCache, CachingBlamePort, DEFAULT_BLAME_CACHE_BYTES, estimate_hunks_bytes};
pub use engine::{GitCliBlame, GitCliBlameDeps, create_git_cli_blame};
pub use porcelain_parser::BlamePorcelainParser;

/// The port and its records (TS `export type { BlameHunk, BlameOptions, BlamePort }` of the
/// blame barrel; they live in `gitaverse-ports` since the wave 2 consolidation).
pub use gitaverse_ports::{BlameHunk, BlameOptions, BlamePort, BlamePrevious};
