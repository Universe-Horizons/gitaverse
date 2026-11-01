//! Gitaverse change map: how a changed path is classified, the same way everywhere.
//!
//! The desktop's changed-files tree and composition bar (`gitaverse-ui-model`) and the
//! `ui.diffLayers` setting (`gitaverse-app-settings`) group files with these rules, so no crate
//! holds a second copy of them:
//!
//! - [`glob`]: a linear-time glob matcher (`*`, `?`, `**`, `{a,b}`) with bounded patterns;
//! - [`layers`]: [`LayerMap`], the architectural layer of a path (first matching rule wins);
//! - [`packages`]: [`package_of`], the crate or package a path belongs to;
//! - [`tests_pairing`]: [`path_kind`] (code, test or docs) and [`tested_code_candidates`],
//!   the code file a Rust test covers.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). Rust-only: it
//! ports no TypeScript module.

pub mod glob;
pub mod layers;
pub mod packages;
mod sha256;
pub mod tests_pairing;

pub use crate::glob::{Glob, GlobError, MAX_ALTERNATIVES, MAX_EXPANSIONS, MAX_GLOB_LEN};
pub use crate::layers::{LayerMap, LayerRule};
pub use crate::packages::{Package, package_of};
pub use crate::tests_pairing::{PathKind, path_kind, tested_code_candidates};
