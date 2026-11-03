//! The `analysis` method group over [`AnalysisService`].

use std::future::Future;
use std::sync::Arc;

use gitaverse_api::{
    EmptyParams, EventScope, Method, MethodGroup, MethodGroupBuilder, NoParams, RequestContext,
};
use gitaverse_application::SettingsEvent;
use gitaverse_application::analysis::{
    AnalysisPlan, AnalysisResult, AnalysisService, KeyStatus, Phase, PrepareRequest,
};
use gitaverse_application::settings::{SettingsReadOptions, SettingsService, setting};
use gitaverse_domain::{Oid, RepoId};
use gitaverse_kernel::{AppError, ErrorCode, Message, Release, Result};
use gitaverse_ports::BackendStatus;
use gitaverse_ports::DiffSpec;

use crate::events::{AnalysisCacheOffer, AnalysisProgress};
use crate::methods::{
    AnalysisCacheClear, AnalysisCacheCount, AnalysisCachedCommit, AnalysisCachedWip,
    AnalysisCliStatus, AnalysisKeyClear, AnalysisKeySet, AnalysisKeyStatus, AnalysisMarksGet,
    AnalysisMarksSet, AnalysisPrepare, AnalysisPreview, AnalysisRun,
};
use crate::schemas::{
    AnalysisCacheCountResult, AnalysisCacheOfferPayload, AnalysisCachedCommitParams,
    AnalysisCachedWipParams, AnalysisKeySetParams, AnalysisMarks, AnalysisMarksGetParams,
    AnalysisMarksSetParams, AnalysisPlanParams, AnalysisPrepareParams, AnalysisPreviewResult,
    AnalysisProgressPayload, AnalysisRunParams,
};

/// Every method name, in registration order.
pub const ANALYSIS_METHOD_NAMES: [&str; 13] = [
    "analysis.prepare",
    "analysis.preview",
    "analysis.run",
    "analysis.cached.commit",
    "analysis.cached.wip",
    "analysis.key.status",
    "analysis.key.set",
    "analysis.key.clear",
    "analysis.cli.status",
    "analysis.marks.set",
    "analysis.marks.get",
    "analysis.cache.count",
    "analysis.cache.clear",
];

/// Every event name.
pub const ANALYSIS_EVENT_NAMES: [&str; 2] = ["analysis.progress", "analysis.cacheOffer"];

/// What the group serves.
#[derive(Clone)]
pub struct AnalysisApiDeps {
    /// The service.
    pub service: Arc<AnalysisService>,
    /// Settings: a change that turns analysis off sends `analysis.cacheOffer`. `None` sends
    /// none.
    pub settings: Option<Arc<SettingsService>>,
}

impl std::fmt::Debug for AnalysisApiDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AnalysisApiDeps")
    }
}

fn repo(id: &str) -> Result<RepoId> {
    RepoId::parse(id)
}

/// The application's diff spec of a parameter: a commit against its first parent, the staged
/// or the unstaged changes. Other kinds are refused by the service.
fn spec_of(p: &gitaverse_api::DiffSpecParam) -> Result<DiffSpec> {
    use gitaverse_api::DiffSpecParam as P;
    match p {
        P::Worktree {} => Ok(DiffSpec::Worktree),
        P::Index {} => Ok(DiffSpec::Index),
        P::Commit { oid, parent: None } => Ok(DiffSpec::Commit {
            oid: Oid::parse(oid)?,
            parent: None,
        }),
        _ => Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "analysis.spec",
                "Only a commit, the staged changes or the unstaged changes can be analysed.",
            ),
        )
        .with_detail("analysis", "unsupported_spec")),
    }
}

fn on<M, F, Fut>(b: MethodGroupBuilder, s: &Arc<AnalysisService>, f: F) -> MethodGroupBuilder
where
    M: Method,
    F: Fn(Arc<AnalysisService>, RequestContext, M::Params) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<M::Result>> + Send + 'static,
{
    let s = Arc::clone(s);
    b.method::<M, _, _>(move |ctx, p| f(Arc::clone(&s), ctx, p))
}

async fn prepare(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    p: AnalysisPrepareParams,
) -> Result<AnalysisPlan> {
    let req = PrepareRequest {
        repo: repo(&p.repo_id)?,
        spec: spec_of(&p.spec)?,
        toggled: p.excluded,
        wip_probe: p.probe,
    };
    s.prepare(&req, ctx.options()).await
}

async fn preview(
    s: Arc<AnalysisService>,
    _ctx: RequestContext,
    p: AnalysisPlanParams,
) -> Result<AnalysisPreviewResult> {
    Ok(AnalysisPreviewResult {
        text: s.preview(&p.plan_id)?.to_string(),
    })
}

async fn run(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    p: AnalysisRunParams,
) -> Result<AnalysisResult> {
    let emitter = ctx.clone();
    let (repo_id, plan_id) = (p.repo_id.clone(), p.plan_id.clone());
    let progress = move |phase: Phase| {
        emitter.emit::<AnalysisProgress>(
            AnalysisProgressPayload {
                repo_id: repo_id.clone(),
                plan_id: plan_id.clone(),
                phase,
            },
            EventScope::repo(repo_id.clone()),
        );
    };
    s.run(&p.plan_id, p.accept_consent, &progress, ctx.options())
        .await
}

async fn cached_commit(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    p: AnalysisCachedCommitParams,
) -> Result<Option<AnalysisResult>> {
    s.cached_commit(&repo(&p.repo_id)?, &Oid::parse(&p.oid)?, ctx.options())
        .await
}

async fn cached_wip(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    p: AnalysisCachedWipParams,
) -> Result<Option<AnalysisResult>> {
    s.cached_wip(&repo(&p.repo_id)?, &p.area, &p.probe, ctx.options())
        .await
}

async fn key_status(
    s: Arc<AnalysisService>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<KeyStatus> {
    Ok(s.key_status().await)
}

async fn key_set(
    s: Arc<AnalysisService>,
    _ctx: RequestContext,
    p: AnalysisKeySetParams,
) -> Result<EmptyParams> {
    s.set_key(p.key.0).await.map(|()| EmptyParams {})
}

async fn key_clear(
    s: Arc<AnalysisService>,
    _ctx: RequestContext,
    _p: NoParams,
) -> Result<EmptyParams> {
    s.clear_key().await.map(|()| EmptyParams {})
}

async fn cli_status(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    _p: NoParams,
) -> Result<BackendStatus> {
    s.cli_status(ctx.options()).await
}

async fn marks_set(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    p: AnalysisMarksSetParams,
) -> Result<EmptyParams> {
    s.set_mark(
        &repo(&p.repo_id)?,
        &p.result_key,
        &p.claim_id,
        p.mark,
        ctx.options(),
    )
    .await
    .map(|()| EmptyParams {})
}

async fn marks_get(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    p: AnalysisMarksGetParams,
) -> Result<AnalysisMarks> {
    s.marks(&repo(&p.repo_id)?, &p.result_key, ctx.options())
        .await
}

async fn cache_count(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    _p: NoParams,
) -> Result<AnalysisCacheCountResult> {
    let count = s.cached_count(ctx.options()).await?;
    Ok(AnalysisCacheCountResult {
        count: u64::try_from(count).unwrap_or(u64::MAX),
    })
}

async fn cache_clear(
    s: Arc<AnalysisService>,
    ctx: RequestContext,
    _p: NoParams,
) -> Result<EmptyParams> {
    s.clear_cache(ctx.options()).await.map(|()| EmptyParams {})
}

/// Builds the `analysis` group.
pub fn analysis_methods(deps: AnalysisApiDeps) -> MethodGroup {
    let s = deps.service;
    let b = MethodGroup::builder("analysis");
    let b = on::<AnalysisPrepare, _, _>(b, &s, prepare);
    let b = on::<AnalysisPreview, _, _>(b, &s, preview);
    let b = on::<AnalysisRun, _, _>(b, &s, run);
    let b = on::<AnalysisCachedCommit, _, _>(b, &s, cached_commit);
    let b = on::<AnalysisCachedWip, _, _>(b, &s, cached_wip);
    let b = on::<AnalysisKeyStatus, _, _>(b, &s, key_status);
    let b = on::<AnalysisKeySet, _, _>(b, &s, key_set);
    let b = on::<AnalysisKeyClear, _, _>(b, &s, key_clear);
    let b = on::<AnalysisCliStatus, _, _>(b, &s, cli_status);
    let b = on::<AnalysisMarksSet, _, _>(b, &s, marks_set);
    let b = on::<AnalysisMarksGet, _, _>(b, &s, marks_get);
    let b = on::<AnalysisCacheCount, _, _>(b, &s, cache_count);
    let b = on::<AnalysisCacheClear, _, _>(b, &s, cache_clear);
    let b = b.event::<AnalysisProgress>().event::<AnalysisCacheOffer>();
    let b = match deps.settings {
        None => b,
        Some(settings) => b.on_start(move |sink| {
            let watched = Arc::clone(&settings);
            let listener = settings.events().on(move |event: &SettingsEvent| {
                let SettingsEvent::Changed { keys, repo, .. } = event;
                if !keys.iter().any(|k| k == "analysis.enabled") {
                    return;
                }
                let opts = repo
                    .as_ref()
                    .map_or_else(SettingsReadOptions::default, SettingsReadOptions::repo);
                if !watched.get(setting::ANALYSIS_ENABLED, &opts) {
                    sink.emit::<AnalysisCacheOffer>(
                        AnalysisCacheOfferPayload {
                            repo_path: repo.clone(),
                        },
                        EventScope::all(),
                    );
                }
            });
            Release::new(move || drop(listener))
        }),
    };
    b.build()
}
