//! Architecture over the core's `architecture` method group (Rust addition, F-197 and F-198;
//! ADR-0009): one service method per bridge method, and the mapping of the core's records
//! (`gitaverse_application::architecture`) into the view model's
//! (`gitaverse_ui_model::architecture`).
//!
//! The model and the saved document are the same types on both sides: they are wrapped in
//! [`Arc`]s, never copied field by field.

use std::sync::Arc;

use gitaverse_api_architecture::methods::{
    ArchitectureDiscover, ArchitectureExcerpt, ArchitectureExportPreview, ArchitectureExportWrite,
    ArchitectureSavedWrite,
};
use gitaverse_api_architecture::{
    ArchitectureDiscoverParams, ArchitectureExcerptParams, ArchitectureExportParams,
    ArchitectureSavedWriteParams,
};
use gitaverse_application::architecture as core;
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::BridgeResult;
use gitaverse_ui_model::architecture::{
    ArchDiscovery, ArchDocument, ArchExportPlan, ArchExportRequest, ArchModel, ArchPhase, Excerpt,
    ExportChange, ExportChoice, ExportFile, SavedFile,
};

use super::{RepoService, bridge_error};

// ------------------------------------------------------------------ mapping

/// The view's phase of the core's.
pub fn phase_of(p: core::Phase) -> ArchPhase {
    match p {
        core::Phase::Listing => ArchPhase::Listing,
        core::Phase::Reading => ArchPhase::Reading,
        core::Phase::Assembling => ArchPhase::Assembling,
    }
}

/// The view's saved-file state of the core's.
pub(super) fn saved_file_of(s: core::SavedFile) -> SavedFile {
    match s {
        core::SavedFile::Missing => SavedFile::Missing,
        core::SavedFile::Present => SavedFile::Present,
        core::SavedFile::Newer => SavedFile::Newer,
        core::SavedFile::Invalid => SavedFile::Invalid,
    }
}

/// The view's discovery of the core's: the model and the document are handed on, not copied.
pub(super) fn discovery_of(d: core::Discovered) -> ArchDiscovery {
    ArchDiscovery {
        model: Arc::new(d.model),
        saved: saved_file_of(d.saved),
        saved_document: d.saved_document.map(Arc::new),
    }
}

/// The view's export choice of the core's.
pub(super) fn choice_of(c: core::ExportChoice) -> ExportChoice {
    match c {
        core::ExportChoice::Readme => ExportChoice::Readme,
        core::ExportChoice::Docs => ExportChoice::Docs,
        core::ExportChoice::Other(path) => ExportChoice::Other(path),
    }
}

/// The core's export choice of the view's.
pub(super) fn choice_to_core(c: &ExportChoice) -> core::ExportChoice {
    match c {
        ExportChoice::Readme => core::ExportChoice::Readme,
        ExportChoice::Docs => core::ExportChoice::Docs,
        ExportChoice::Other(path) => core::ExportChoice::Other(path.clone()),
    }
}

/// The view's change of the core's.
pub(super) fn change_of(c: core::ExportChange) -> ExportChange {
    match c {
        core::ExportChange::NewFile => ExportChange::NewFile,
        core::ExportChange::RegionAdded => ExportChange::RegionAdded,
        core::ExportChange::RegionReplaced => ExportChange::RegionReplaced,
        core::ExportChange::LinkAdded => ExportChange::LinkAdded,
        core::ExportChange::LinkReplaced => ExportChange::LinkReplaced,
        core::ExportChange::Unchanged => ExportChange::Unchanged,
    }
}

/// The view's export file of the core's.
pub(super) fn export_file_of(f: core::ExportFile) -> ExportFile {
    ExportFile {
        path: f.path,
        exists: f.exists,
        change: change_of(f.change),
        lines: f.lines,
        region_lines: f.region_lines,
    }
}

/// The view's export plan of the core's.
pub(super) fn plan_of(p: core::ExportPlan) -> ArchExportPlan {
    ArchExportPlan {
        files: p.files.into_iter().map(export_file_of).collect(),
        preview: Arc::from(p.preview),
        recommended: choice_of(p.recommended),
        readme_lines: p.readme_lines,
    }
}

/// The view's excerpt of the core's.
pub(super) fn excerpt_of(e: core::Excerpt) -> Excerpt {
    Excerpt {
        path: e.path,
        first_line: e.first_line,
        lines: e.lines,
        cited_start: e.cited_start,
        cited_lines: e.cited_lines,
        masked: e.masked,
    }
}

/// The API's export parameters of the view's request.
fn export_params(
    root: String,
    model: &ArchModel,
    request: &ArchExportRequest,
) -> ArchitectureExportParams {
    ArchitectureExportParams {
        root,
        model: model.clone(),
        choice: request.choice.as_ref().map(choice_to_core),
        sections: request.sections,
    }
}

// ------------------------------------------------------------------ calls

impl RepoService {
    /// Discovers the architecture of the folder at `root`: the model as discovered beside what is
    /// saved. `repo_id` is the repository open at `root`. Nothing is written.
    ///
    /// # Errors
    ///
    /// The core's error (`Cancelled` when `o` is cancelled, `NotFound` or `Io` when the folder
    /// cannot be read).
    pub async fn architecture_discover(
        &self,
        root: &str,
        repo_id: Option<&str>,
        o: &CallOptions,
    ) -> BridgeResult<ArchDiscovery> {
        let s = self.scoped(repo_id, o);
        let found = self
            .client
            .call::<ArchitectureDiscover>(
                ArchitectureDiscoverParams {
                    root: root.to_owned(),
                    repo_id: repo_id.map(str::to_owned),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(discovery_of(found))
    }

    /// Writes `document` to `.gitaverse/architecture.json` in the folder at `root`.
    ///
    /// # Errors
    ///
    /// The core's error (`Conflict` over a newer file, `Io`).
    pub async fn architecture_save(
        &self,
        root: &str,
        document: ArchDocument,
        o: &CallOptions,
    ) -> BridgeResult<()> {
        let s = self.scoped(None, o);
        self.client
            .call::<ArchitectureSavedWrite>(
                ArchitectureSavedWriteParams {
                    root: root.to_owned(),
                    document,
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(())
    }

    /// The files an export of `model` into the folder at `root` would write. Nothing is written.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn architecture_export_preview(
        &self,
        root: &str,
        model: &ArchModel,
        request: &ArchExportRequest,
        o: &CallOptions,
    ) -> BridgeResult<ArchExportPlan> {
        let s = self.scoped(None, o);
        let plan = self
            .client
            .call::<ArchitectureExportPreview>(
                export_params(root.to_owned(), model, request),
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(plan_of(plan))
    }

    /// Writes the export and answers the repository-relative paths written.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn architecture_export_write(
        &self,
        root: &str,
        model: &ArchModel,
        request: &ArchExportRequest,
        o: &CallOptions,
    ) -> BridgeResult<Vec<String>> {
        let s = self.scoped(None, o);
        let written = self
            .client
            .call::<ArchitectureExportWrite>(
                export_params(root.to_owned(), model, request),
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(written.written)
    }

    /// The `lines` cited lines from line `start` of `path` in the folder at `root`, with context.
    ///
    /// # Errors
    ///
    /// The core's error (`NotFound` for a file that is gone).
    pub async fn architecture_excerpt(
        &self,
        root: &str,
        path: &str,
        start: u32,
        lines: u32,
        o: &CallOptions,
    ) -> BridgeResult<Excerpt> {
        let s = self.scoped(None, o);
        let excerpt = self
            .client
            .call::<ArchitectureExcerpt>(
                ArchitectureExcerptParams {
                    root: root.to_owned(),
                    path: path.to_owned(),
                    start,
                    lines,
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(excerpt_of(excerpt))
    }
}
