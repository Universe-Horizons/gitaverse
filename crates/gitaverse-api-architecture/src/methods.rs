//! The method markers of the `architecture` group (rust-coding-standards.md §14.2).

use gitaverse_api::{EmptyParams, api_method};
use gitaverse_application::architecture::model::ArchDocument;
use gitaverse_application::architecture::{Discovered, Excerpt, ExportPlan};

use crate::schemas::{
    ArchitectureDiscoverParams, ArchitectureExcerptParams, ArchitectureExportParams,
    ArchitectureExportWritten, ArchitectureRootParams, ArchitectureSavedWriteParams,
};

api_method! {
    /// `architecture.discover`: reads the folder and discovers its architecture; nothing is
    /// written. `architecture.progress` events follow its phases.
    pub ArchitectureDiscover = "architecture.discover" (ArchitectureDiscoverParams) -> Discovered;
    /// `architecture.saved.read`: the saved document of the folder, if there is one.
    pub ArchitectureSavedRead = "architecture.saved.read" (ArchitectureRootParams) -> Option<ArchDocument>;
    /// `architecture.saved.write`: saves the document at `.gitaverse/architecture.json`.
    pub ArchitectureSavedWrite = "architecture.saved.write" (ArchitectureSavedWriteParams) -> EmptyParams;
    /// `architecture.export.preview`: what an export would write; nothing is written.
    pub ArchitectureExportPreview = "architecture.export.preview" (ArchitectureExportParams) -> ExportPlan;
    /// `architecture.export.write`: writes the export and returns the paths written.
    pub ArchitectureExportWrite = "architecture.export.write" (ArchitectureExportParams) -> ArchitectureExportWritten;
    /// `architecture.excerpt`: the cited lines of an evidence, with context.
    pub ArchitectureExcerpt = "architecture.excerpt" (ArchitectureExcerptParams) -> Excerpt;
}
