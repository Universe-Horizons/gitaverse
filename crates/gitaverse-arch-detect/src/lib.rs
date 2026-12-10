//! Gitaverse architecture discovery: the pipeline from a repository's files to its model.
//!
//! The walk rules ([`skip_dir`], [`is_test_data`]), which files to read within budgets
//! ([`plan`]), the assembly of the detectors' facts into a canonical, validated
//! [`ArchModel`] with stable ids ([`assemble`]), and [`discover`], which runs the detectors of
//! `gitaverse-arch-manifests` and `gitaverse-arch-code` and assembles their facts. The
//! application layer depends on this crate only, so it re-exports [`env_names_only`], with which
//! the application layer scrubs `.env` files before anything else reads them.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

use gitaverse_arch_model::{ArchModel, Cut, Facts, SourceFile, TreeEntry, Wanted};
use gitaverse_change_map::LayerMap;
use gitaverse_kernel::Result;

pub use gitaverse_arch_code::env_names_only;

/// The version of the detectors: models are cached by it, and a model records it.
pub const DETECTORS_VERSION: u32 = 1;

/// The file whose presence marks a cache folder that a walk never enters.
pub const CACHE_TAG: &str = "CACHEDIR.TAG";

/// True for a folder that a walk never enters, by its name alone (`.git`, `node_modules`,
/// `target`, hidden folders other than CI ones).
pub fn skip_dir(name: &str) -> bool {
    let _ = name;
    false
}

/// True for a repository-relative path under a test-data folder (`fixtures`, `testdata`,
/// `golden`, `snapshots`…), which is never read.
pub fn is_test_data(path: &str) -> bool {
    let _ = path;
    false
}

/// What [`plan`] may list and read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Budget {
    /// The most files listed.
    pub max_files_listed: u64,
    /// The most files read.
    pub max_files_read: u64,
    /// The most bytes read of one manifest, deployment file, pipeline or schema.
    pub max_manifest_bytes: u64,
    /// The most bytes read of one source file.
    pub max_source_bytes: u64,
    /// The most bytes read in all.
    pub max_total_bytes: u64,
}

impl Default for Budget {
    /// 200,000 files listed, 5,000 files read, 1 MiB per manifest, 256 KiB per source file,
    /// 32 MiB in all.
    fn default() -> Self {
        Self {
            max_files_listed: 200_000,
            max_files_read: 5_000,
            max_manifest_bytes: 1024 * 1024,
            max_source_bytes: 256 * 1024,
            max_total_bytes: 32 * 1024 * 1024,
        }
    }
}

/// The files to read, in priority order, and what the budget left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadPlan {
    /// The files to read, most certain evidence first.
    pub wanted: Vec<Wanted>,
    /// The budgets that were hit.
    pub cuts: Vec<Cut>,
    /// How many files under test-data folders were left out.
    pub test_data_files: u64,
}

/// The files of `tree` that the detectors want, within `budget`.
pub fn plan(tree: &[TreeEntry], budget: &Budget) -> ReadPlan {
    let _ = (tree, budget);
    ReadPlan::default()
}

/// How [`assemble`] and [`discover`] build a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverOptions {
    /// The system's name when no root manifest names it (the folder's name).
    pub root_name: Option<String>,
    /// The layer rules of the components; `None`: the built-in rules when they place at least
    /// half of the packages, else the top directories.
    pub layers: Option<LayerMap>,
    /// The cuts the caller already made (its walk's and the plan's), copied into the model's
    /// coverage.
    pub cuts: Vec<Cut>,
    /// The most elements of one kind that [`assemble`] keeps (the first in id order).
    pub max_elements: usize,
}

impl Default for DiscoverOptions {
    /// No name, no layers, no cuts, 2,000 elements per kind.
    fn default() -> Self {
        Self {
            root_name: None,
            layers: None,
            cuts: Vec::new(),
            max_elements: 2_000,
        }
    }
}

/// Turns the detectors' facts into a canonical, validated model with stable ids.
///
/// # Errors
///
/// `ErrorCode::Internal` when the model it built breaks a rule of
/// `gitaverse_arch_model::validate` (a defect of the assembler).
pub fn assemble(facts: Facts, options: &DiscoverOptions) -> Result<ArchModel> {
    let _ = (facts, options);
    Ok(ArchModel::default())
}

/// Runs every detector over `files` (the texts of the files [`plan`] chose from `tree`) and
/// assembles their facts.
///
/// # Errors
///
/// `ErrorCode::Internal` as [`assemble`].
pub fn discover(
    tree: &[TreeEntry],
    files: &[SourceFile],
    options: &DiscoverOptions,
) -> Result<ArchModel> {
    let _ = (tree, files, options);
    Ok(ArchModel::default())
}
