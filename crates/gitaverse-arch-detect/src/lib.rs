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

mod assemble;
mod discover;
mod plan;
mod walk;

use gitaverse_arch_model::{ArchModel, Cut, Facts, SourceFile, TreeEntry, Wanted};
use gitaverse_change_map::LayerMap;
use gitaverse_kernel::Result;

pub use gitaverse_arch_code::{Product, env_names_only, product_of_image};

/// The version of the detectors: models are cached by it, and a model records it. Version 2
/// added the Python, Go, JVM and .NET manifests, Kubernetes, Terraform, Helm, Pulumi,
/// `CloudFormation` and GitLab CI, the sources of Python, Go, Java, Kotlin and C#, and the
/// `TypeORM`, Django, `SQLAlchemy`, Diesel and `SeaORM` schemas.
pub const DETECTORS_VERSION: u32 = 2;

/// The file whose presence marks a cache folder that a walk never enters.
pub const CACHE_TAG: &str = "CACHEDIR.TAG";

/// True for a folder that a walk never enters, by its name alone: `.git`, `node_modules`,
/// `target` and any name starting with `target.` (Cargo's build folder and relocated copies of
/// it), `__pycache__`, `site-packages`, `venv`, `Pods`, `DerivedData` (Xcode's build folder)
/// and any copy of it whose name goes on after `-`, `.`, `_` or a space (`DerivedData-gestures`,
/// `DerivedData.noindex`; `DerivedDataService` is a folder of its own and is entered),
/// `bower_components`, and every name starting with `.` except `.github`, `.gitlab`,
/// `.circleci`, `.buildkite`, `.devcontainer` and `.docker`. Names are compared
/// case-sensitively. A walk also never enters a folder that holds a file named
/// [`CACHE_TAG`]; that rule needs the folder's listing, so the walk applies it.
pub fn skip_dir(name: &str) -> bool {
    walk::skip_dir(name)
}

/// True for a repository-relative file path under a test-data folder: a folder named
/// `fixtures`, `__fixtures__`, `testdata`, `test-data`, `test_data`, `golden`, `goldens`,
/// `__snapshots__`, `snapshots` or `__mocks__`, at any depth. Such files are listed but never
/// read: test data is not architecture.
pub fn is_test_data(path: &str) -> bool {
    walk::is_test_data(path)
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
    /// Source files are read. When `false`, [`plan`] leaves every file of the role
    /// [`FileRole::Source`](gitaverse_arch_model::FileRole::Source) out by design and adds no
    /// [`Cut`] for them: the manifests, deployment files, pipelines, schemas and env names are
    /// read as usual.
    pub source_files: bool,
}

impl Default for Budget {
    /// 200,000 files listed, 5,000 files read, 1 MiB per manifest, 256 KiB per source file,
    /// 32 MiB in all, source files read.
    fn default() -> Self {
        Self {
            max_files_listed: 200_000,
            max_files_read: 5_000,
            max_manifest_bytes: 1024 * 1024,
            max_source_bytes: 256 * 1024,
            max_total_bytes: 32 * 1024 * 1024,
            source_files: true,
        }
    }
}

impl Budget {
    /// The budget of a quick read (the summaries of a folder home): 2,000 files listed, 300 files
    /// read, 1 MiB per manifest, 4 MiB in all, and no source files (a read of the manifests,
    /// deployment files, pipelines, schemas and env names only).
    pub const fn quick() -> Self {
        Self {
            max_files_listed: 2_000,
            max_files_read: 300,
            max_manifest_bytes: 1024 * 1024,
            max_source_bytes: 256 * 1024,
            max_total_bytes: 4 * 1024 * 1024,
            source_files: false,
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
///
/// Files under test-data folders are left out and counted ([`ReadPlan::test_data_files`]).
/// Every source file is left out, with no [`Cut`], when the budget reads none
/// ([`Budget::source_files`] is `false`). Source files that are not what the program does are left out: those that
/// `gitaverse_change_map::path_kind` calls tests, those under a folder named `examples` or
/// `benches`, and Cargo build scripts (a `build.rs` beside a `Cargo.toml` of `tree`; any other
/// `build.rs` is ordinary code). Every other file under a folder named exactly `examples`, at any
/// depth, is left out too (package manifests, deployment files, schemas, env files):
/// an example is not the system. The rest are ordered by
/// role (manifests, deployment files, pipelines, schemas, env names, source) then by path, so a
/// cut costs the least certain evidence first. Each budget that is hit adds a [`Cut`] saying how
/// many files it left out: the listing (the first files by path are kept), bytes per file (a file
/// whose known size is over its role's limit), files read, and bytes in all (counted from the
/// known sizes). The order of `tree` does not change the plan.
pub fn plan(tree: &[TreeEntry], budget: &Budget) -> ReadPlan {
    plan::plan(tree, budget)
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

/// Turns the detectors' facts into a canonical, validated model with stable ids, by the eleven
/// rules of the design (containers, components and layers, external systems, configuration
/// names, environments, pipelines, actors, data, the deploy flows, notes and coverage, canonical
/// form). Rule 3 also gives every program the uses of the packages it is built from, with their
/// evidence counted as `Heuristic` at best, so those links read as inferred; the package keeps its
/// own. Rule 8 also joins an ORM entity with the SQL migration that creates its table (same name
/// ignoring case, the migration's owning root the entity's package root or an ancestor of it,
/// exactly one ORM entity that fits). A workload of a Kubernetes manifest or a `CloudFormation`
/// template is a container of its own kind (a job, an API, a worker, a function) and a
/// deployment of each environment its overlays name; an external system that infrastructure
/// code declares says it is managed. The same facts in any order give the same model, byte for
/// byte. The cuts of
/// `options.cuts` are copied into the coverage; at most `options.max_elements` elements of each
/// kind are kept (the first in id order), with a [`Cut`] for each kind that was cut.
///
/// # Errors
///
/// `ErrorCode::Internal` when the model it built breaks a rule of
/// `gitaverse_arch_model::validate` (a defect of the assembler).
pub fn assemble(facts: Facts, options: &DiscoverOptions) -> Result<ArchModel> {
    assemble::assemble(facts, options)
}

/// Runs every detector over `files` (the texts of the files [`plan`] chose from `tree`) and
/// assembles their facts.
///
/// Whatever the caller passes, files under test-data folders, source files that
/// `gitaverse_change_map::path_kind` calls tests, build, bench and example source files, and
/// every other file under a folder named `examples` (as [`plan`] leaves them out) are left out
/// first, and up to four coverage notes say how many of each the tree holds (a file both a test
/// and an example counts once, as a test). The detectors do not see any file under `examples` in
/// the tree either, so none counts a detector as found. Those notes
/// name and cite nothing, so the export leaves them out. The coverage counts the files listed and
/// read and the bytes read; the model's `detectors` is [`DETECTORS_VERSION`].
///
/// A use found in a library package is also stated, as inferred (`Heuristic` at best), for every
/// program built from that package ([`assemble`], rule 3).
///
/// # Errors
///
/// `ErrorCode::Internal` as [`assemble`].
pub fn discover(
    tree: &[TreeEntry],
    files: &[SourceFile],
    options: &DiscoverOptions,
) -> Result<ArchModel> {
    discover::discover(tree, files, options)
}
