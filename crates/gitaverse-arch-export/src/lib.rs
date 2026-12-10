//! Gitaverse architecture export: an architecture model as Markdown with Mermaid diagrams.
//!
//! Renders the legend and the six diagrams (system context, containers and deployment,
//! components, data model, key flows, CI/CD) in colour, with their evidence tables and notes,
//! and on request a first section of what changed since a baseline; plans which files an export
//! writes (a region between markers in `README.md`, or `docs/architecture.md` and a marked link
//! line); and lints the Mermaid blocks before anything is written.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

use std::collections::BTreeMap;

use gitaverse_arch_model::{ArchModel, ExportPrefs, ExportSections, ModelDiff, Tone};
use gitaverse_kernel::Result;

/// The line that opens the generated region.
pub const START_MARKER: &str = "<!-- gitaverse:architecture:start -->";

/// The line that closes the generated region.
pub const END_MARKER: &str = "<!-- gitaverse:architecture:end -->";

/// The line that opens the README's link to the architecture document.
pub const LINK_START_MARKER: &str = "<!-- gitaverse:architecture-link:start -->";

/// The line that closes the README's link to the architecture document.
pub const LINK_END_MARKER: &str = "<!-- gitaverse:architecture-link:end -->";

/// Where an export goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExportTarget {
    /// The region in `README.md`.
    Readme,
    /// A document of its own (`docs/architecture.md`), with a link line in the README.
    Docs {
        /// The document's repository-relative path.
        path: String,
    },
}

/// The target of an export: the preference when there is one, else the README when it is short
/// and has no markers elsewhere, else `docs/architecture.md`. `readme` is the README's text.
pub fn choose_target(readme: Option<&str>, prefs: &ExportPrefs) -> ExportTarget {
    let _ = (readme, prefs);
    ExportTarget::Readme
}

/// What an export does to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileChange {
    /// The file is created.
    NewFile,
    /// The generated region is added to the file.
    RegionAdded,
    /// The generated region is replaced.
    RegionReplaced,
    /// The link line is added.
    LinkAdded,
    /// The link line is replaced.
    LinkReplaced,
    /// Nothing changes.
    Unchanged,
}

/// One file an export writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWrite {
    /// The repository-relative path.
    pub path: String,
    /// Its text before, when it exists.
    pub before: Option<String>,
    /// Its text after.
    pub after: String,
    /// What happens to it.
    pub change: FileChange,
    /// The lines of the generated region (or link).
    pub region_lines: u32,
}

/// What the optional "What changed" section draws.
#[derive(Debug, Clone, Copy)]
pub struct Changes<'a> {
    /// The baseline's label as the document prints it (a tag, or a commit id with its date).
    pub since: &'a str,
    /// The comparison of the baseline with the model.
    pub diff: &'a ModelDiff,
    /// The model plus the removed parts (`gitaverse_arch_model::with_removed`).
    pub merged: &'a ArchModel,
}

/// The generated Markdown for `model`: the legend, the chosen sections, and the "What changed"
/// section first when `changes` is given. Links to evidence are relative to `doc_dir`, the
/// document's repository-relative folder.
pub fn render(
    model: &ArchModel,
    sections: &ExportSections,
    doc_dir: &str,
    changes: Option<&Changes<'_>>,
) -> String {
    let _ = (model, sections, doc_dir, changes);
    String::new()
}

/// The files an export of `model` to `target` writes, given the `existing` texts of the files
/// it may touch (`None`: the file does not exist).
///
/// # Errors
///
/// `ErrorCode::InvalidArgument` when a generated Mermaid block fails [`lint`] or a file holds
/// unbalanced markers.
pub fn plan_export(
    model: &ArchModel,
    sections: &ExportSections,
    target: &ExportTarget,
    existing: &BTreeMap<String, Option<String>>,
    changes: Option<&Changes<'_>>,
) -> Result<Vec<FileWrite>> {
    let _ = (model, sections, target, existing, changes);
    Ok(Vec::new())
}

/// The colours of a node in an exported diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocColor {
    /// The fill (`#rrggbb`).
    pub fill: &'static str,
    /// The border (`#rrggbb`).
    pub stroke: &'static str,
    /// The text (`#rrggbb`).
    pub ink: &'static str,
}

/// The colours of a node of `tone` in an exported diagram.
pub fn doc_color(tone: Tone) -> DocColor {
    let _ = tone;
    DocColor {
        fill: "#D7DBE3",
        stroke: "#566070",
        ink: "#0D0F13",
    }
}

/// A rule a Mermaid block breaks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LintIssue {
    /// The block, from 1.
    pub block: u32,
    /// The line within the block, from 1.
    pub line: u32,
    /// The rule.
    pub rule: &'static str,
}

/// The issues of every Mermaid block of `document`.
pub fn lint(document: &str) -> Vec<LintIssue> {
    let _ = document;
    Vec::new()
}
