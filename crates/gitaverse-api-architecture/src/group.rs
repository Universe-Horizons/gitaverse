//! The `architecture` method group over [`ArchitectureService`].

use std::future::Future;
use std::sync::Arc;

use gitaverse_api::{
    EmptyParams, EventScope, Method, MethodGroup, MethodGroupBuilder, NoParams, RequestContext,
};
use gitaverse_application::analysis::Phase as RunPhase;
use gitaverse_application::architecture::model::{ArchDocument, ArchModel};
use gitaverse_application::architecture::{
    Ages, ArchitectureService, CachedFlows, Discovered, DiscoveredAt, Excerpt, ExportChanges,
    ExportPlan, ExportRequest, FlowsPlan, FlowsResult, Progress, Removals,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::Result;

use crate::events::{ArchitectureFlowsProgress, ArchitectureProgress};
use crate::methods::{
    ArchitectureAges, ArchitectureBaselines, ArchitectureCacheClear, ArchitectureDiscover,
    ArchitectureDiscoverAt, ArchitectureExcerpt, ArchitectureExcerptAt, ArchitectureExportPreview,
    ArchitectureExportWrite, ArchitectureFlowsCached, ArchitectureFlowsPrepare,
    ArchitectureFlowsPreview, ArchitectureFlowsRun, ArchitectureRemovals, ArchitectureSavedRead,
    ArchitectureSavedWrite, ArchitectureSummary,
};
use crate::schemas::{
    ArchitectureBaselineRevisions, ArchitectureDiscoverAtParams, ArchitectureDiscoverParams,
    ArchitectureExcerptAtParams, ArchitectureExcerptParams, ArchitectureExportParams,
    ArchitectureExportWritten, ArchitectureFlowsCachedParams, ArchitectureFlowsPrepareParams,
    ArchitectureFlowsPreviewParams, ArchitectureFlowsPreviewResult,
    ArchitectureFlowsProgressPayload, ArchitectureFlowsRunParams, ArchitectureProgressPayload,
    ArchitectureRemovalsParams, ArchitectureRepoParams, ArchitectureRootParams,
    ArchitectureSavedWriteParams, ArchitectureSummaries, ArchitectureSummaryParams,
};

/// Every method name, in registration order.
pub const ARCHITECTURE_METHOD_NAMES: [&str; 17] = [
    "architecture.discover",
    "architecture.saved.read",
    "architecture.saved.write",
    "architecture.export.preview",
    "architecture.export.write",
    "architecture.excerpt",
    "architecture.discoverAt",
    "architecture.baselines",
    "architecture.ages",
    "architecture.summary",
    "architecture.excerptAt",
    "architecture.cache.clear",
    "architecture.flows.prepare",
    "architecture.flows.preview",
    "architecture.flows.run",
    "architecture.flows.cached",
    "architecture.removals",
];

/// Every event name.
pub const ARCHITECTURE_EVENT_NAMES: [&str; 2] =
    ["architecture.progress", "architecture.flows.progress"];

/// What the group serves.
#[derive(Clone)]
pub struct ArchitectureApiDeps {
    /// The service.
    pub service: Arc<ArchitectureService>,
}

impl std::fmt::Debug for ArchitectureApiDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArchitectureApiDeps")
    }
}

fn on<M, F, Fut>(b: MethodGroupBuilder, s: &Arc<ArchitectureService>, f: F) -> MethodGroupBuilder
where
    M: Method,
    F: Fn(Arc<ArchitectureService>, RequestContext, M::Params) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<M::Result>> + Send + 'static,
{
    let s = Arc::clone(s);
    b.method::<M, _, _>(move |ctx, p| f(Arc::clone(&s), ctx, p))
}

async fn discover(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureDiscoverParams,
) -> Result<Discovered> {
    let repo = p.repo_id.as_deref().map(RepoId::parse).transpose()?;
    let emitter = ctx.clone();
    let root = p.root.clone();
    let progress = move |step: Progress| {
        emitter.emit::<ArchitectureProgress>(
            ArchitectureProgressPayload {
                root: root.clone(),
                phase: step.phase,
                files: step.files,
            },
            EventScope::all(),
        );
    };
    if p.fresh == Some(true) {
        s.rediscover(&p.root, repo.as_ref(), &progress, ctx.options())
            .await
    } else {
        s.discover(&p.root, repo.as_ref(), &progress, ctx.options())
            .await
    }
}

async fn saved_read(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureRootParams,
) -> Result<Option<ArchDocument>> {
    s.read_saved(&p.root, ctx.options()).await
}

async fn saved_write(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureSavedWriteParams,
) -> Result<EmptyParams> {
    s.write_saved(&p.root, &p.document, ctx.options())
        .await
        .map(|()| EmptyParams {})
}

fn request_of(p: ArchitectureExportParams) -> (String, ArchModel, ExportRequest) {
    let request = ExportRequest {
        choice: p.choice,
        sections: p.sections,
        changes: p.changes.map(|c| ExportChanges {
            since: c.since,
            base: c.base,
        }),
    };
    (p.root, p.model, request)
}

async fn export_preview(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureExportParams,
) -> Result<ExportPlan> {
    let (root, model, request) = request_of(p);
    s.export_preview(&root, &model, &request, ctx.options())
        .await
}

async fn export_write(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureExportParams,
) -> Result<ArchitectureExportWritten> {
    let (root, model, request) = request_of(p);
    let written = s
        .export_write(&root, &model, &request, ctx.options())
        .await?;
    Ok(ArchitectureExportWritten { written })
}

async fn excerpt(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureExcerptParams,
) -> Result<Excerpt> {
    s.excerpt(&p.root, &p.path, p.start, p.lines, ctx.options())
        .await
}

async fn discover_at(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureDiscoverAtParams,
) -> Result<DiscoveredAt> {
    let repo = RepoId::parse(&p.repo_id)?;
    s.discover_at(&repo, &p.rev, ctx.options()).await
}

async fn baselines(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureRepoParams,
) -> Result<ArchitectureBaselineRevisions> {
    let repo = RepoId::parse(&p.repo_id)?;
    s.baselines(&repo, ctx.options()).await.map(Into::into)
}

async fn ages(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureRepoParams,
) -> Result<Ages> {
    let repo = RepoId::parse(&p.repo_id)?;
    s.ages(&repo, ctx.options()).await
}

async fn summary(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureSummaryParams,
) -> Result<ArchitectureSummaries> {
    let summaries = s.summaries(&p.roots, ctx.options()).await?;
    Ok(ArchitectureSummaries { summaries })
}

async fn excerpt_at(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureExcerptAtParams,
) -> Result<Excerpt> {
    let repo = RepoId::parse(&p.repo_id)?;
    s.excerpt_at(&repo, &p.rev, &p.path, p.start, p.lines, ctx.options())
        .await
}

async fn cache_clear(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    _p: NoParams,
) -> Result<EmptyParams> {
    s.clear_cache(ctx.options()).await.map(|()| EmptyParams {})
}

async fn flows_prepare(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureFlowsPrepareParams,
) -> Result<FlowsPlan> {
    let repo = RepoId::parse(&p.repo_id)?;
    s.prepare_flows(&repo, &p.model, &p.excluded, ctx.options())
        .await
}

async fn flows_preview(
    s: Arc<ArchitectureService>,
    _ctx: RequestContext,
    p: ArchitectureFlowsPreviewParams,
) -> Result<ArchitectureFlowsPreviewResult> {
    Ok(ArchitectureFlowsPreviewResult {
        text: s.preview_flows(&p.plan_id)?.to_string(),
    })
}

async fn flows_run(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureFlowsRunParams,
) -> Result<FlowsResult> {
    let emitter = ctx.clone();
    let plan_id = p.plan_id.clone();
    let progress = move |phase: RunPhase| {
        emitter.emit::<ArchitectureFlowsProgress>(
            ArchitectureFlowsProgressPayload {
                plan_id: plan_id.clone(),
                phase,
            },
            EventScope::all(),
        );
    };
    s.run_flows(&p.plan_id, p.accept_consent, &progress, ctx.options())
        .await
}

async fn flows_cached(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureFlowsCachedParams,
) -> Result<Option<CachedFlows>> {
    let repo = RepoId::parse(&p.repo_id)?;
    s.cached_flows(&repo, &p.model, ctx.options()).await
}

async fn removals(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureRemovalsParams,
) -> Result<Removals> {
    let repo = RepoId::parse(&p.repo_id)?;
    s.removals(&repo, &p.base, &p.ids, ctx.options()).await
}

/// Builds the `architecture` group.
pub fn architecture_methods(deps: ArchitectureApiDeps) -> MethodGroup {
    let s = deps.service;
    let b = MethodGroup::builder("architecture");
    let b = on::<ArchitectureDiscover, _, _>(b, &s, discover);
    let b = on::<ArchitectureSavedRead, _, _>(b, &s, saved_read);
    let b = on::<ArchitectureSavedWrite, _, _>(b, &s, saved_write);
    let b = on::<ArchitectureExportPreview, _, _>(b, &s, export_preview);
    let b = on::<ArchitectureExportWrite, _, _>(b, &s, export_write);
    let b = on::<ArchitectureExcerpt, _, _>(b, &s, excerpt);
    let b = on::<ArchitectureDiscoverAt, _, _>(b, &s, discover_at);
    let b = on::<ArchitectureBaselines, _, _>(b, &s, baselines);
    let b = on::<ArchitectureAges, _, _>(b, &s, ages);
    let b = on::<ArchitectureSummary, _, _>(b, &s, summary);
    let b = on::<ArchitectureExcerptAt, _, _>(b, &s, excerpt_at);
    let b = on::<ArchitectureCacheClear, _, _>(b, &s, cache_clear);
    let b = on::<ArchitectureFlowsPrepare, _, _>(b, &s, flows_prepare);
    let b = on::<ArchitectureFlowsPreview, _, _>(b, &s, flows_preview);
    let b = on::<ArchitectureFlowsRun, _, _>(b, &s, flows_run);
    let b = on::<ArchitectureFlowsCached, _, _>(b, &s, flows_cached);
    let b = on::<ArchitectureRemovals, _, _>(b, &s, removals);
    b.event::<ArchitectureProgress>()
        .event::<ArchitectureFlowsProgress>()
        .build()
}
