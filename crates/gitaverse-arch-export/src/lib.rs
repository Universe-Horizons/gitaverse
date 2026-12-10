//! Gitaverse architecture export: an architecture model as Markdown with Mermaid diagrams.
//!
//! Renders the legend and the six diagrams (system context, containers and deployment,
//! components, data model, key flows, CI/CD) in colour, with their evidence tables and notes,
//! on request a first section of what changed since a baseline, and a last section of what was
//! read; plans which files an export
//! writes (a region between markers in `README.md`, or `docs/architecture.md` and a marked link
//! line); and lints the Mermaid blocks before anything is written.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

mod changes;
mod chart;
mod color;
mod lint;
mod plan;
mod render;
mod text;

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

/// The target of an export: the saved preference when there is one (`README.md` is
/// [`ExportTarget::Readme`], any other path a document of its own); else the README when it
/// exists, has fewer than 150 lines and either holds the region's markers already or holds no
/// link markers; else `docs/architecture.md`. `readme` is the README's text.
pub fn choose_target(readme: Option<&str>, prefs: &ExportPrefs) -> ExportTarget {
    plan::choose_target(readme, prefs)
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

/// The generated region of `model`, from [`START_MARKER`] to [`END_MARKER`] and a final line
/// end: the heading "Architecture"; the legend, when a flowchart is drawn; the section "What
/// changed since …" when `changes` is given; the sections `sections` turns on (system context,
/// containers and deployment, components, data model, key flows, CI/CD), each a Mermaid block
/// with its evidence table and its notes; the closing "Notes" when a note belongs to no section;
/// and last, in every document, "What was read".
///
/// Every node of a flowchart wears one class. A part coloured by its kind wears `k_<kind>`. A
/// component coloured by its layer (one of the first ten of `ArchModel::layers`), and the folded
/// node "N more in <layer>" of that layer, wear `layer_<rank>` instead: a layer borrows a kind's
/// colours (`layer_tone`) without being that kind. The legend lists the kinds that nodes no
/// layer colours wear, then one entry per drawn layer ("Layer: Core"), then "inferred (≈)" and,
/// with `changes`, the three statuses.
///
/// "What was read" says which budgets were hit (their limits, not their counts), what was
/// looked for and not found, the coverage notes that name an element or cite evidence, and what
/// is always left out; a coverage note with neither is a count of files and is not printed.
/// Links to evidence are relative to `doc_dir`, the document's repository-relative folder (`""`
/// for the root). The same model always gives the same bytes: no date, no commit id, no count
/// of files, the model's sorted order.
pub fn render(
    model: &ArchModel,
    sections: &ExportSections,
    doc_dir: &str,
    changes: Option<&Changes<'_>>,
) -> String {
    render::render(model, *sections, doc_dir, changes)
}

/// The files an export of `model` to `target` writes, given the `existing` texts of the files
/// it may touch (`None`, or no entry: the file does not exist). For a document of its own: the
/// document (its region replaced, or a new file with a title and the region) and, when the
/// README exists, the README with its marked link line added or replaced. For the README: the
/// README with its region replaced, appended after a blank line, or created. Text outside the
/// markers is copied byte for byte; the region takes the file's line ends. A file the export
/// would not change is reported [`FileChange::Unchanged`].
///
/// # Errors
///
/// `ErrorCode::InvalidArgument` when a generated Mermaid block fails [`lint`]
/// (`architecture.export.lint`) or a file holds unbalanced markers
/// (`architecture.export.markers`, naming the file).
pub fn plan_export(
    model: &ArchModel,
    sections: &ExportSections,
    target: &ExportTarget,
    existing: &BTreeMap<String, Option<String>>,
    changes: Option<&Changes<'_>>,
) -> Result<Vec<FileWrite>> {
    plan::plan_export(model, *sections, target, existing, changes)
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

/// The colours of a node of `tone` in an exported diagram: the fill is the kind's dark-theme
/// colour, the border its light-theme colour and the text the app's dark ink (white on the
/// pipeline's fill), so a node reads on GitHub's white and dark pages alike. One table, the
/// palette of ui-spec.md §15.1.
pub fn doc_color(tone: Tone) -> DocColor {
    color::doc_color(tone)
}

/// A rule a Mermaid block breaks. The rules: `keyword` (a known diagram keyword first),
/// `balance` (subgraph/end, alt/else/end, opt/end, loop/end, entity braces), `node-id`
/// (`[A-Za-z_][A-Za-z0-9_]*`), `label-quote` (no raw double quote inside a label),
/// `label-list` (no label that starts like a Markdown list item, such as `+ x`, which Mermaid 11
/// shows as "Unsupported markdown: list"),
/// `undefined-class` (a class used and not defined in its block), `color` (a colour that is not
/// `#` and six hex digits), `link-style-index` (a `linkStyle` index at or past the block's
/// number of links) and `size` (more than 45,000 characters).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LintIssue {
    /// The block, from 1.
    pub block: u32,
    /// The line within the block, from 1.
    pub line: u32,
    /// The rule.
    pub rule: &'static str,
}

/// The issues of every Mermaid block (a ```` ```mermaid ```` fence) of the Markdown text
/// `document`, in order. Never panics, whatever the text.
pub fn lint(document: &str) -> Vec<LintIssue> {
    lint::lint(document)
}
