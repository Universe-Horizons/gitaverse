//! The records of [`ArchitectureService`](crate::ArchitectureService): what it is asked and what
//! it answers.
//!
//! Eight of them cross the API as they are (`Phase`, `SavedFile`, `Discovered`, `ExportChoice`,
//! `ExportChange`, `ExportFile`, `ExportPlan`, `Excerpt`): they serialise with camelCase names
//! and survive a JSON round trip unchanged (rust-coding-standards.md §14.3). They carry kinds and
//! numbers, never sentences; `gitaverse-ui-model` writes the texts.

use serde::{Deserialize, Serialize};

use crate::model::{ArchDocument, ArchModel, ExportSections};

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
}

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
