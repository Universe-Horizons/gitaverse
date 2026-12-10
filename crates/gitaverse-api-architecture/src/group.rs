//! The `architecture` method group over [`ArchitectureService`].

use std::future::Future;
use std::sync::Arc;

use gitaverse_api::{
    EmptyParams, EventScope, Method, MethodGroup, MethodGroupBuilder, RequestContext,
};
use gitaverse_application::architecture::model::ArchDocument;
use gitaverse_application::architecture::{
    ArchitectureService, Discovered, Excerpt, ExportPlan, ExportRequest, Progress,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::Result;

use crate::events::ArchitectureProgress;
use crate::methods::{
    ArchitectureDiscover, ArchitectureExcerpt, ArchitectureExportPreview, ArchitectureExportWrite,
    ArchitectureSavedRead, ArchitectureSavedWrite,
};
use crate::schemas::{
    ArchitectureDiscoverParams, ArchitectureExcerptParams, ArchitectureExportParams,
    ArchitectureExportWritten, ArchitectureProgressPayload, ArchitectureRootParams,
    ArchitectureSavedWriteParams,
};

/// Every method name, in registration order.
pub const ARCHITECTURE_METHOD_NAMES: [&str; 6] = [
    "architecture.discover",
    "architecture.saved.read",
    "architecture.saved.write",
    "architecture.export.preview",
    "architecture.export.write",
    "architecture.excerpt",
];

/// Every event name.
pub const ARCHITECTURE_EVENT_NAMES: [&str; 1] = ["architecture.progress"];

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
    s.discover(&p.root, repo.as_ref(), &progress, ctx.options())
        .await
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

fn request_of(p: &ArchitectureExportParams) -> ExportRequest {
    ExportRequest {
        choice: p.choice.clone(),
        sections: p.sections,
    }
}

async fn export_preview(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureExportParams,
) -> Result<ExportPlan> {
    s.export_preview(&p.root, &p.model, &request_of(&p), ctx.options())
        .await
}

async fn export_write(
    s: Arc<ArchitectureService>,
    ctx: RequestContext,
    p: ArchitectureExportParams,
) -> Result<ArchitectureExportWritten> {
    let written = s
        .export_write(&p.root, &p.model, &request_of(&p), ctx.options())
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
    b.event::<ArchitectureProgress>().build()
}
