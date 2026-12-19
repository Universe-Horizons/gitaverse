//! The method markers of the `architecture` group (rust-coding-standards.md §14.2).

use gitaverse_api::{EmptyParams, NoParams, api_method};
use gitaverse_application::architecture::model::ArchDocument;
use gitaverse_application::architecture::{
    Ages, CachedFlows, Discovered, DiscoveredAt, Excerpt, ExportPlan, FlowsPlan, FlowsResult,
    Removals,
};

use crate::schemas::{
    ArchitectureBaselineRevisions, ArchitectureDiscoverAtParams, ArchitectureDiscoverParams,
    ArchitectureExcerptAtParams, ArchitectureExcerptParams, ArchitectureExportParams,
    ArchitectureExportWritten, ArchitectureFlowsCachedParams, ArchitectureFlowsPrepareParams,
    ArchitectureFlowsPreviewParams, ArchitectureFlowsPreviewResult, ArchitectureFlowsRunParams,
    ArchitectureRemovalsParams, ArchitectureRepoParams, ArchitectureRootParams,
    ArchitectureSavedWriteParams, ArchitectureSummaries, ArchitectureSummaryParams,
};

api_method! {
    /// `architecture.discover`: reads the folder and discovers its architecture; nothing is
    /// written. `architecture.progress` events follow its phases. A folder whose files did not
    /// change answers the model kept for it, unless `fresh` asks to read every file again.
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
    /// `architecture.discoverAt`: the model at a revision of an open repository (cached by
    /// commit), with the commit and its author time.
    pub ArchitectureDiscoverAt = "architecture.discoverAt" (ArchitectureDiscoverAtParams) -> DiscoveredAt;
    /// `architecture.baselines`: the revisions the Since control offers.
    pub ArchitectureBaselines = "architecture.baselines" (ArchitectureRepoParams) -> ArchitectureBaselineRevisions;
    /// `architecture.ages`: the commit in which each young part of HEAD's model first appears.
    pub ArchitectureAges = "architecture.ages" (ArchitectureRepoParams) -> Ages;
    /// `architecture.summary`: one-line summaries of folders, for the folder home.
    pub ArchitectureSummary = "architecture.summary" (ArchitectureSummaryParams) -> ArchitectureSummaries;
    /// `architecture.excerptAt`: the cited lines of a file at a revision.
    pub ArchitectureExcerptAt = "architecture.excerptAt" (ArchitectureExcerptAtParams) -> Excerpt;
    /// `architecture.cache.clear`: empties the cache of models.
    pub ArchitectureCacheClear = "architecture.cache.clear" (NoParams) -> EmptyParams;
    /// `architecture.flows.prepare`: chooses the evidence windows of a git repository's source,
    /// renders and scans the prompt and answers what would be sent; nothing is sent.
    pub ArchitectureFlowsPrepare = "architecture.flows.prepare" (ArchitectureFlowsPrepareParams) -> FlowsPlan;
    /// `architecture.flows.preview`: the exact prompt of a prepared plan; local.
    pub ArchitectureFlowsPreview = "architecture.flows.preview" (ArchitectureFlowsPreviewParams) -> ArchitectureFlowsPreviewResult;
    /// `architecture.flows.run`: sends a prepared plan once, after consent, and verifies the
    /// answer against the model. `architecture.flows.progress` events follow its phases.
    pub ArchitectureFlowsRun = "architecture.flows.run" (ArchitectureFlowsRunParams) -> FlowsResult;
    /// `architecture.flows.cached`: the newest stored flows of the repository, checked against
    /// the current model; reads no repository file and sends nothing.
    pub ArchitectureFlowsCached = "architecture.flows.cached" (ArchitectureFlowsCachedParams) -> Option<CachedFlows>;
    /// `architecture.removals`: the commit that removed each of the baseline's parts that
    /// HEAD's model lacks, from the repository's own history.
    pub ArchitectureRemovals = "architecture.removals" (ArchitectureRemovalsParams) -> Removals;
}
