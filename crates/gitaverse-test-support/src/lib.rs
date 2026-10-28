//! Test helpers shared by the Gitaverse crates. Use it only as a dev-dependency.
//!
//! This is the Rust counterpart of the parts of `packages/git-fixtures` and `packages/testing`
//! that the foundation crates need (see `docs/management/rust-port-plan.md`, "Test support"):
//!
//! - [`git_env`]: an isolated git environment (temporary `HOME`, pinned global config,
//!   `GIT_CONFIG_NOSYSTEM`, counter-based dates) and a small synchronous git runner, ported from
//!   `packages/git-fixtures/src/{env,dates,git-runner}.ts`.
//! - [`golden`]: locating and reading the golden corpora each crate keeps in
//!   `crates/<crate>/tests/golden/<area>/` (moved there from the TypeScript packages, byte for
//!   byte) and comparing serialised Rust output with their `.expected.json` files.
//! - [`chunks`]: splitting inputs into chunks, and a proptest strategy for chunk boundaries, for
//!   the chunk-invariance properties of streaming parsers.
//! - [`bench`]: the bench protocol (`gitaverse-bench {json}` lines) and the harness bench
//!   targets use to print them; `cargo xtask bench` collects the lines.
//!
//! The crate has no dependency on any other workspace crate, so every crate (the kernel included)
//! can use it without a dependency cycle. Helpers that need domain types (the `RepoFixture`
//! builder, `observableState`, fakes for ports) arrive with `gitaverse-git-fixtures` and
//! `gitaverse-testing` in wave 2.

// Test helpers report a broken test setup by panicking with a clear message, like an assertion.
#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::missing_panics_doc
)]

pub mod bench;
pub mod chunks;
pub mod git_env;
pub mod golden;

use std::path::{Path, PathBuf};

/// Absolute path of the repository root (the Cargo workspace root).
pub fn workspace_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .ancestors()
        .nth(2)
        .expect("crates/gitaverse-test-support has two ancestors")
        .to_path_buf()
}
