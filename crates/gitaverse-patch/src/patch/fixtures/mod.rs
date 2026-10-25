//! Test-only helpers of the patch algebra (port of `patch/__fixtures__`). Compiled into the
//! library's unit tests (`#[cfg(test)]`) and included by `tests/patch_oracle.rs` with `#[path]`,
//! so they only use the crate's public API through `crate::` paths that both re-export.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

pub(crate) mod arb;
pub(crate) mod content;
pub(crate) mod from_git;
