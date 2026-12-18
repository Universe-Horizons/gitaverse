//! The records of [`ArchitectureService`](crate::ArchitectureService): what it is asked and what
//! it answers.
//!
//! Most of them cross the API as they are (`Phase`, `SavedFile`, `Discovered`, `ExportChoice`,
//! `ExportChange`, `ExportFile`, `ExportPlan`, `Excerpt`, `DiscoveredAt`, `RevInfo`, `Ages`,
//! `FirstSeen`, `Removals`, `RemovedBy`, `RootSummary`, `SummarySource`, `Drift`): they serialise
//! with camelCase names and survive a JSON round trip unchanged (rust-coding-standards.md §14.3). `Baselines` holds pairs,
//! and the API group serves it as plain records. They carry kinds and numbers, never sentences;
//! `gitaverse-ui-model` writes the texts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{ArchDocument, ArchModel, ArchSummary, ElementId, ExportSections};

/// Where a discovery is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Listing the folder's files.
    Listing,
    /// Reading the files discovery wants.
    Reading,
    /// Turning what was read into the model.
    Assembling,
}

/// How far a discovery got: its phase and the files it has listed or read so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Progress {
    /// The phase.
    pub phase: Phase,
    /// Files listed (while listing) or read (while reading) so far.
    pub files: u32,
}

/// What is on disk at [`SAVED_PATH`](crate::SAVED_PATH).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedFile {
    /// No file.
    Missing,
    /// A readable document.
    Present,
    /// A document written by a newer Gitaverse: never overwritten.
    Newer,
    /// A file that does not parse.
    Invalid,
}

/// What a discovery found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovered {
    /// The model as discovered: the saved document's overrides are not applied and its flows
    /// are not carried (the view model does both).
    pub model: ArchModel,
    /// What is on disk at [`SAVED_PATH`](crate::SAVED_PATH).
    pub saved: SavedFile,
    /// The saved document; `Some` only when `saved` is [`SavedFile::Present`].
    pub saved_document: Option<ArchDocument>,
}

/// Where an export goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "path")]
pub enum ExportChoice {
    /// Into `README.md`.
    Readme,
    /// Into `docs/architecture.md`, with a link line in the README when there is one.
    Docs,
    /// Into the document at this repository-relative path.
    Other(String),
}

/// What an export is asked to write.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ExportRequest {
    /// Where it goes; `None` lets the README's size decide.
    pub choice: Option<ExportChoice>,
    /// The sections.
    pub sections: ExportSections,
    /// The first section "What changed since …"; `None`: no such section.
    pub changes: Option<ExportChanges>,
}

/// The section "What changed since …" of an export: the baseline it compares the exported model
/// with, and how the document names it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ExportChanges {
    /// The baseline's label as the heading prints it: a tag, or a commit id with its date
    /// ("a1b2c3d, 9 Nov 2026"); one line of at most [`MAX_SINCE_CHARS`] characters, never a
    /// relative baseline such as "30 days ago", so that the committed document does not change
    /// by itself.
    pub since: String,
    /// The baseline's model, with the same corrections applied as the exported model.
    pub base: ArchModel,
}

/// The longest label of an export's baseline ([`ExportChanges::since`]), in characters.
pub const MAX_SINCE_CHARS: usize = 80;

/// What an export does to a file (the export crate's own kinds, variant for variant).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportChange {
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

/// One file of an export plan, as kinds and numbers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportFile {
    /// The repository-relative path.
    pub path: String,
    /// Whether the file exists now.
    pub exists: bool,
    /// What the export does to it.
    pub change: ExportChange,
    /// Its lines after the export.
    pub lines: u32,
    /// The lines of the generated region (or of the link line) in it.
    pub region_lines: u32,
}

/// What an export would write.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPlan {
    /// The files, in the order they are written.
    pub files: Vec<ExportFile>,
    /// The generated text, for the dialog's preview.
    pub preview: String,
    /// The target the README's size recommends.
    pub recommended: ExportChoice,
    /// The README's line count; `None` without a README.
    pub readme_lines: Option<u32>,
}

/// The cited lines of an evidence, with some context.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Excerpt {
    /// The repository-relative path.
    pub path: String,
    /// The number of the first line in `lines` (1-based).
    pub first_line: u32,
    /// The lines, context included.
    pub lines: Vec<String>,
    /// The number of the first cited line (1-based).
    pub cited_start: u32,
    /// How many lines are cited.
    pub cited_lines: u32,
    /// Values were masked (an `.env` file).
    pub masked: bool,
}

/// The model of a commit ([`ArchitectureService::discover_at`](crate::ArchitectureService::discover_at)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredAt {
    /// The model as discovered at the commit (no override applied).
    pub model: ArchModel,
    /// The commit the revision resolved to.
    pub oid: String,
    /// The commit's author time, in Unix seconds.
    pub time: i64,
    /// The model came from the cache.
    pub cached: bool,
}

/// A commit, as the Since control and the ages name it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevInfo {
    /// The commit id.
    pub oid: String,
    /// Its author time, in Unix seconds (the same time by every route).
    pub time: i64,
    /// The first line of its message.
    pub summary: String,
}

/// The revisions the Since control offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Baselines {
    /// HEAD; `None` in a repository without a commit.
    pub head: Option<RevInfo>,
    /// `HEAD~10` and `HEAD~50`, those that exist, by their count.
    pub commits_ago: Vec<(u32, RevInfo)>,
    /// The newest commit of HEAD's history at or before HEAD's date minus 7, 30 and 90 days,
    /// those that exist, by their days.
    pub days_ago: Vec<(u32, RevInfo)>,
    /// The five newest tags by their commit's date, each with its commit.
    pub tags: Vec<(String, RevInfo)>,
}

/// Where a part of HEAD's model first appears.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstSeen {
    /// The commit it is first seen in (the newer end of the range when not `exact`).
    pub by: RevInfo,
    /// The newest commit known to lack it; `None` when `by` is the root commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<RevInfo>,
    /// `after` is `by`'s first parent (or `by` is the root): the commit is the one that added
    /// the part. Otherwise the part appeared somewhere after `after`, up to `by`.
    pub exact: bool,
}

/// The age of the young parts of HEAD's model
/// ([`ArchitectureService::ages`](crate::ArchitectureService::ages)).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ages {
    /// The commit HEAD resolved to.
    pub head: String,
    /// The window, in days before HEAD's date.
    pub window_days: u32,
    /// For each element of HEAD's model younger than the window, where it first appears.
    pub parts: BTreeMap<ElementId, FirstSeen>,
    /// The models read to make this answer.
    pub probes: u32,
    /// HEAD's first-parent history held more commits than the window takes before one old
    /// enough: the window is its newest commits only.
    pub cut: bool,
}

/// The commit that removed a part of a baseline
/// ([`ArchitectureService::removals`](crate::ArchitectureService::removals)).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedBy {
    /// The oldest commit known to lack it (the newer end of the range when not `exact`).
    pub by: RevInfo,
    /// The newest commit known to hold it.
    pub last: RevInfo,
    /// `last` is `by`'s first parent: `by` is the commit that removed the part. Otherwise it was
    /// removed somewhere after `last`, up to `by`.
    pub exact: bool,
}

/// Where the parts of a baseline that HEAD's model lacks were removed
/// ([`ArchitectureService::removals`](crate::ArchitectureService::removals)).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Removals {
    /// The commit HEAD resolved to.
    pub head: String,
    /// The commit the baseline resolved to.
    pub base: String,
    /// For each part asked about that the baseline's model holds and HEAD's lacks, the commit
    /// that removed it; empty when the baseline is not on HEAD's first-parent chain within the
    /// limit.
    pub parts: BTreeMap<ElementId, RemovedBy>,
}

/// Where a summary comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SummarySource {
    /// The saved model, with its overrides applied.
    Saved,
    /// A quick read of the folder's manifests.
    Quick,
    /// The folder could not be read.
    Nothing,
}

/// How a saved model differs from what the folder's manifests declare now: the services and
/// data stores (containers, compared by id) only one of them holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Drift {
    /// Containers only the quick read has.
    pub added: u32,
    /// Containers only the saved model has.
    pub removed: u32,
}

/// The one-line summary of a folder's architecture, for the folder home.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootSummary {
    /// The folder, as asked.
    pub root: String,
    /// Where the summary comes from.
    pub source: SummarySource,
    /// The names of the services, sorted, at most six.
    pub services: Vec<String>,
    /// The names of the data stores (the product each runs when that names it alone), sorted,
    /// at most six.
    pub data_stores: Vec<String>,
    /// The folder has data stores and every one of them is a cache.
    pub caches_only: bool,
    /// The names of the external systems, sorted, at most six.
    pub externals: Vec<String>,
    /// The full counts (not cut at six).
    pub counts: ArchSummary,
    /// How the saved model differs from the manifests now; `None` unless the summary is
    /// [`SummarySource::Saved`] and a quick read saw the whole folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift: Option<Drift>,
}
