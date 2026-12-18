//! Architecture over the core's `architecture` method group (Rust addition, F-197 and F-198;
//! ADR-0009): one service method per bridge method, and the mapping of the core's records
//! (`gitaverse_application::architecture`) into the view model's
//! (`gitaverse_ui_model::architecture`).
//!
//! The model and the saved document are the same types on both sides: they are wrapped in
//! [`Arc`]s, never copied field by field.

use std::sync::Arc;

use gitaverse_api_architecture::methods::{
    ArchitectureAges, ArchitectureBaselines, ArchitectureDiscover, ArchitectureDiscoverAt,
    ArchitectureExcerpt, ArchitectureExcerptAt, ArchitectureExportPreview, ArchitectureExportWrite,
    ArchitectureRemovals, ArchitectureSavedWrite, ArchitectureSummary,
};
use gitaverse_api_architecture::{
    ArchitectureBaselineRevisions, ArchitectureDiscoverAtParams, ArchitectureDiscoverParams,
    ArchitectureExcerptAtParams, ArchitectureExcerptParams, ArchitectureExportChanges,
    ArchitectureExportParams, ArchitectureRemovalsParams, ArchitectureRepoParams,
    ArchitectureSavedWriteParams, ArchitectureSummaryParams, MAX_SUMMARY_ROOTS,
};
use gitaverse_application::architecture as core;
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::BridgeResult;
use gitaverse_ui_model::architecture::{
    ArchAges, ArchBaseline, ArchBaselines, ArchCommit, ArchDiscovery, ArchDocument, ArchDrift,
    ArchExportPlan, ArchExportRequest, ArchFirstSeen, ArchModel, ArchPhase, ArchRemovals,
    ArchRemovedBy, ArchRootSummary, ArchSource, ArchTag, ElementId, Excerpt, ExportChange,
    ExportChoice, ExportFile, SavedFile,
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

/// The view's time in milliseconds of the core's Unix seconds.
pub(super) fn ms_of(seconds: i64) -> i64 {
    seconds.saturating_mul(1000)
}

/// The view's commit of the core's.
pub(super) fn commit_of(r: core::RevInfo) -> ArchCommit {
    ArchCommit {
        oid: r.oid,
        time_ms: ms_of(r.time),
        summary: r.summary,
    }
}

/// The view's baselines of the core's plain records.
pub(super) fn baselines_of(b: ArchitectureBaselineRevisions) -> ArchBaselines {
    let commit = |oid: String, time: i64, summary: String| ArchCommit {
        oid,
        time_ms: ms_of(time),
        summary,
    };
    ArchBaselines {
        head: b.head.map(commit_of),
        commits_ago: b
            .commits_ago
            .into_iter()
            .map(|c| (c.commits, commit(c.oid, c.time, c.summary)))
            .collect(),
        days_ago: b
            .days_ago
            .into_iter()
            .map(|d| (d.days, commit(d.oid, d.time, d.summary)))
            .collect(),
        tags: b
            .tags
            .into_iter()
            .map(|t| ArchTag {
                name: t.name,
                commit: commit(t.oid, t.time, t.summary),
            })
            .collect(),
    }
}

/// The view's first sighting of the core's.
pub(super) fn first_seen_of(f: core::FirstSeen) -> ArchFirstSeen {
    ArchFirstSeen {
        by_oid: f.by.oid,
        by_ms: ms_of(f.by.time),
        after_oid: f.after.as_ref().map(|a| a.oid.clone()),
        after_ms: f.after.map(|a| ms_of(a.time)),
        exact: f.exact,
    }
}

/// The view's ages of the core's.
pub(super) fn ages_of(a: core::Ages) -> ArchAges {
    ArchAges {
        head: a.head,
        parts: a
            .parts
            .into_iter()
            .map(|(id, f)| (id, first_seen_of(f)))
            .collect(),
        cut: a.cut,
    }
}

/// The view's removals of the core's: each part with the commit that removed it (its id and
/// its first line) and the last commit that held it.
pub(super) fn removals_of(r: core::Removals) -> ArchRemovals {
    ArchRemovals {
        base: r.base,
        parts: r
            .parts
            .into_iter()
            .map(|(id, gone)| {
                (
                    id,
                    ArchRemovedBy {
                        by_oid: gone.by.oid,
                        by_summary: gone.by.summary,
                        last_oid: gone.last.oid,
                        exact: gone.exact,
                    },
                )
            })
            .collect(),
    }
}

/// The view's summary source of the core's.
pub(super) fn source_of(s: core::SummarySource) -> ArchSource {
    match s {
        core::SummarySource::Saved => ArchSource::Saved,
        core::SummarySource::Quick => ArchSource::Quick,
        core::SummarySource::Nothing => ArchSource::Nothing,
    }
}

/// The view's summary of the core's: the names are the ones the core chose to show.
pub(super) fn summary_of(s: core::RootSummary) -> ArchRootSummary {
    ArchRootSummary {
        root: s.root,
        source: source_of(s.source),
        services: s.services,
        data_stores: s.data_stores,
        externals: s.externals,
        caches_only: s.caches_only,
        counts: s.counts,
        drift: s.drift.map(|d| ArchDrift {
            added: d.added,
            removed: d.removed,
        }),
    }
}

/// The API's export parameters of the view's request; the section "What changed since …"
/// passes its label and its base model on as they are.
pub(super) fn export_params(
    root: String,
    model: &ArchModel,
    request: &ArchExportRequest,
) -> ArchitectureExportParams {
    ArchitectureExportParams {
        root,
        model: model.clone(),
        choice: request.choice.as_ref().map(choice_to_core),
        sections: request.sections,
        changes: request.changes.as_ref().map(|c| ArchitectureExportChanges {
            since: c.since.clone(),
            base: ArchModel::clone(&c.base),
        }),
    }
}

// ------------------------------------------------------------------ calls

impl RepoService {
    /// Discovers the architecture of the folder at `root`: the model as discovered beside what is
    /// saved. `repo_id` is the repository open at `root`; `fresh` reads every file again, where
    /// a folder whose files did not change answers its kept model (Refresh). Nothing is written.
    ///
    /// # Errors
    ///
    /// The core's error (`Cancelled` when `o` is cancelled, `NotFound` or `Io` when the folder
    /// cannot be read).
    pub async fn architecture_discover(
        &self,
        root: &str,
        repo_id: Option<&str>,
        fresh: bool,
        o: &CallOptions,
    ) -> BridgeResult<ArchDiscovery> {
        let s = self.scoped(repo_id, o);
        let found = self
            .client
            .call::<ArchitectureDiscover>(
                ArchitectureDiscoverParams {
                    root: root.to_owned(),
                    repo_id: repo_id.map(str::to_owned),
                    fresh: fresh.then_some(true),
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

    /// The architecture of the repository at `repo_path` at the commit `rev`, with the commit it
    /// resolved to and its date in milliseconds.
    ///
    /// # Errors
    ///
    /// The core's error (`UnknownRevision`, `Cancelled`, not a repository).
    pub async fn architecture_at(
        &self,
        repo_path: &str,
        rev: &str,
        o: &CallOptions,
    ) -> BridgeResult<ArchBaseline> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        let found = self
            .client
            .call::<ArchitectureDiscoverAt>(
                ArchitectureDiscoverAtParams {
                    repo_id,
                    rev: rev.to_owned(),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(ArchBaseline {
            model: Arc::new(found.model),
            oid: found.oid,
            time_ms: ms_of(found.time),
        })
    }

    /// The commits the Since menu of the repository at `repo_path` offers.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn architecture_baselines(
        &self,
        repo_path: &str,
        o: &CallOptions,
    ) -> BridgeResult<ArchBaselines> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        let found = self
            .client
            .call::<ArchitectureBaselines>(ArchitectureRepoParams { repo_id }, &s.opts)
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(baselines_of(found))
    }

    /// When the young parts of HEAD's model of the repository at `repo_path` first appear.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn architecture_ages(
        &self,
        repo_path: &str,
        o: &CallOptions,
    ) -> BridgeResult<ArchAges> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        let found = self
            .client
            .call::<ArchitectureAges>(ArchitectureRepoParams { repo_id }, &s.opts)
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(ages_of(found))
    }

    /// For each of `ids` that the model of the commit `base` of the repository at `repo_path`
    /// holds and HEAD's model lacks, the commit that removed it (at most 2,000 ids are asked;
    /// the view model asks no more).
    ///
    /// # Errors
    ///
    /// The core's error (`UnknownRevision` for a baseline that does not resolve).
    pub async fn architecture_removals(
        &self,
        repo_path: &str,
        base: &str,
        ids: Vec<ElementId>,
        o: &CallOptions,
    ) -> BridgeResult<ArchRemovals> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        let found = self
            .client
            .call::<ArchitectureRemovals>(
                ArchitectureRemovalsParams {
                    repo_id,
                    base: base.to_owned(),
                    ids,
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(removals_of(found))
    }

    /// The one-line summaries of `roots`, asked in chunks of at most 64, in their order.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn architecture_summaries(
        &self,
        roots: &[String],
        o: &CallOptions,
    ) -> BridgeResult<Vec<ArchRootSummary>> {
        let s = self.scoped(None, o);
        let mut out = Vec::with_capacity(roots.len());
        for chunk in roots.chunks(MAX_SUMMARY_ROOTS) {
            let found = self
                .client
                .call::<ArchitectureSummary>(
                    ArchitectureSummaryParams {
                        roots: chunk.to_vec(),
                    },
                    &s.opts,
                )
                .await
                .map_err(|e| bridge_error(&e))?;
            out.extend(found.summaries.into_iter().map(summary_of));
        }
        Ok(out)
    }

    /// The `lines` cited lines from line `start` of `path` at the commit `rev` of the repository
    /// at `repo_path`, with context.
    ///
    /// # Errors
    ///
    /// The core's error (`NotFound` for a file the commit lacks, `UnknownRevision`).
    pub async fn architecture_excerpt_at(
        &self,
        repo_path: &str,
        rev: &str,
        path: &str,
        start: u32,
        lines: u32,
        o: &CallOptions,
    ) -> BridgeResult<Excerpt> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        let excerpt = self
            .client
            .call::<ArchitectureExcerptAt>(
                ArchitectureExcerptAtParams {
                    repo_id,
                    rev: rev.to_owned(),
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
