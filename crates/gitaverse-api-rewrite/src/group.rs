//! The rewrite method group (Registry of methods over Facade services, TS `methods.ts`):
//! `merge.*`, `rebase.*`, `cherryPick.*`, `operation.*` (the in-progress banner and Continue /
//! Skip / Abort) and `conflicts.*`, and the event `operation.changed`.
//!
//! Handlers only resolve the repository session, convert wire values to service requests and
//! map the results to DTOs; every mutation runs through the command pipeline (locking,
//! snapshots, journal and refresh are the pipeline's). The operation id of a request is its
//! correlation id, so a client can `commands.cancel` it (local group) before `op.started`
//! arrives.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_api::{MethodGroup, RepoIdParams, RequestContext};
use gitaverse_application::{
    CherryPickRequest, ConflictResolution, FromTodoOptions, MergeAnalyzeOptions, MergeRequest,
    RebasePlan, RebasePlanOptions, RebaseRunOptions, RepositorySession, RunOptions,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{AppError, ErrorCode, Message, Release, Result};
use gitaverse_ports::{MergeToolCommand, RebaseMerges};

use crate::bridge::BannerBridge;
use crate::dto;
use crate::dtos::{
    AbortResultDto, BannerDto, CherryPickResultDto, CommandResultDto, ConflictFileViewDto,
    ConflictStagesDto, ConflictsLaunchToolResult, ConflictsListResult, MergeAnalysisDto,
    MergeSquashMessageResult, PlanDto, ResolvedResultDto, RewriteOutcomeDto, SequenceResultDto,
};
use crate::events::OperationChanged;
use crate::methods::{
    CherryPickPlan, CherryPickRun, CherryPickRunPlan, ConflictsLaunchTool, ConflictsList,
    ConflictsMarkResolved, ConflictsParse, ConflictsResolve, ConflictsStages, ConflictsTakeSide,
    MergeAnalyze, MergeFastForward, MergeRun, MergeSquash, MergeSquashMessage, OperationAbort,
    OperationContinue, OperationSkip, OperationState, RebaseDrop, RebaseParseTodo,
    RebasePlan as RebasePlanMethod, RebaseReword, RebaseRun, RebaseTodo,
};
use crate::params::{
    CherryPickPlanParams, CherryPickRunParams, CherryPickRunPlanParams, ConflictsLaunchToolParams,
    ConflictsMarkResolvedParams, ConflictsParseParams, ConflictsResolveParams,
    ConflictsStagesParams, ConflictsTakeSideParams, MergeAnalyzeParams, MergeFastForwardParams,
    MergeRunParams, MergeSquashMessageParams, MergeSquashParams, PlanEntryDto, RebaseDropParams,
    RebaseMergesParam, RebaseParseTodoParams, RebasePlanParams, RebaseRewordParams,
    RebaseRunParams, RebaseTodoParams, ResolutionParam, SequencerParams,
};
use crate::services::{RewriteApiServices, RewriteSessions};

/// Names of the group's methods, in TS order (TS `rewriteMethodNames`).
pub const REWRITE_METHOD_NAMES: &[&str] = &[
    "merge.run",
    "merge.fastForward",
    "merge.squash",
    "merge.squashMessage",
    "merge.analyze",
    "rebase.plan",
    "rebase.todo",
    "rebase.parseTodo",
    "rebase.run",
    "rebase.reword",
    "rebase.drop",
    "cherryPick.run",
    "cherryPick.plan",
    "cherryPick.runPlan",
    "operation.state",
    "operation.continue",
    "operation.skip",
    "operation.abort",
    "conflicts.list",
    "conflicts.stages",
    "conflicts.parse",
    "conflicts.takeSide",
    "conflicts.resolve",
    "conflicts.markResolved",
    "conflicts.launchTool",
];

/// Names of the group's events (TS `rewriteEventNames`).
pub const REWRITE_EVENT_NAMES: &[&str] = &["operation.changed"];

/// Collaborators of [`rewrite_methods`] (TS `RewriteDeps`).
#[derive(Clone)]
pub struct RewriteDeps {
    /// The host's `create_rewrite_services(...)` (anything implementing the used members).
    pub services: Arc<dyn RewriteApiServices>,
    /// Where repository ids resolve to sessions (the host's `RepositoryRegistry`).
    pub sessions: Arc<dyn RewriteSessions>,
}

impl fmt::Debug for RewriteDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewriteDeps").finish_non_exhaustive()
    }
}

struct Shared {
    services: Arc<dyn RewriteApiServices>,
    sessions: Arc<dyn RewriteSessions>,
}

impl Shared {
    /// The open session of `repo_id`: `NotFound` (`error.api.repoNotOpen`) when it is not
    /// open.
    fn session(&self, repo_id: &str) -> Result<Arc<RepositorySession>> {
        let id = RepoId::parse(repo_id)?;
        self.sessions.get(&id).ok_or_else(|| {
            AppError::new(
                ErrorCode::NotFound,
                Message::new("error.api.repoNotOpen", "Repository {repoId} is not open.")
                    .with_param("repoId", repo_id),
            )
        })
    }
}

/// The run options of a command request: the request's correlation id is the operation id.
fn run_options(ctx: &RequestContext) -> RunOptions {
    RunOptions {
        op_id: Some(ctx.correlation_id().to_owned()),
        call: ctx.options().clone(),
    }
}

fn plan_of(
    entries: &[PlanEntryDto],
    range: Option<gitaverse_application::RebaseRange>,
) -> RebasePlan {
    let entries: Vec<_> = entries.iter().map(dto::to_plan_entry).collect();
    RebasePlan::of(&entries, range)
}

/// A handler of the group: `f` with the shared collaborators.
fn on<P, R, F, Fut>(
    shared: &Arc<Shared>,
    f: F,
) -> impl Fn(RequestContext, P) -> Fut + Send + Sync + 'static
where
    F: Fn(Arc<Shared>, RequestContext, P) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<R>> + Send + 'static,
{
    let shared = Arc::clone(shared);
    move |ctx, p| f(Arc::clone(&shared), ctx, p)
}

// --- merge ------------------------------------------------------------------------------------

async fn merge_run(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: MergeRunParams,
) -> Result<CommandResultDto<RewriteOutcomeDto>> {
    let session = s.session(&p.repo_id)?;
    let o = MergeRequest {
        ff: p.ff,
        message: p.message,
        allow_unrelated_histories: p.allow_unrelated_histories.unwrap_or(false),
        no_verify: p.no_verify.unwrap_or(false),
        run: run_options(&ctx),
    };
    let r = s.services.merge(&session, &p.source, &o).await?;
    Ok(dto::command_result(&r, dto::outcome))
}

async fn merge_fast_forward(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: MergeFastForwardParams,
) -> Result<CommandResultDto<RewriteOutcomeDto>> {
    let session = s.session(&p.repo_id)?;
    let r = s
        .services
        .fast_forward(&session, &p.target, p.branch.as_deref(), &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::outcome))
}

async fn merge_squash(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: MergeSquashParams,
) -> Result<CommandResultDto<RewriteOutcomeDto>> {
    let session = s.session(&p.repo_id)?;
    let r = s
        .services
        .squash(
            &session,
            &p.source,
            p.allow_unrelated_histories.unwrap_or(false),
            &run_options(&ctx),
        )
        .await?;
    Ok(dto::command_result(&r, dto::outcome))
}

async fn merge_squash_message(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: MergeSquashMessageParams,
) -> Result<MergeSquashMessageResult> {
    let session = s.session(&p.repo_id)?;
    let message = s
        .services
        .suggested_message(&session, &p.source, ctx.options())
        .await?;
    Ok(MergeSquashMessageResult { message })
}

async fn merge_analyze(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: MergeAnalyzeParams,
) -> Result<MergeAnalysisDto> {
    let session = s.session(&p.repo_id)?;
    let o = MergeAnalyzeOptions {
        ours: p.ours,
        call: ctx.options().clone(),
    };
    let r = s.services.analyze(&session, &p.source, &o).await?;
    Ok(dto::merge_analysis(&r))
}

// --- rebase -----------------------------------------------------------------------------------

/// The options of a rebase run (TS `rebaseOptions`).
fn rebase_options(
    rebase_merges: Option<RebaseMerges>,
    autostash: Option<bool>,
    update_refs: Option<bool>,
    ctx: &RequestContext,
) -> RebaseRunOptions {
    RebaseRunOptions {
        range: None,
        rebase_merges: rebase_merges.unwrap_or_default(),
        autostash,
        update_refs: update_refs.unwrap_or(false),
        run: run_options(ctx),
    }
}

async fn rebase_plan(s: Arc<Shared>, ctx: RequestContext, p: RebasePlanParams) -> Result<PlanDto> {
    let session = s.session(&p.repo_id)?;
    let o = RebasePlanOptions {
        limit: p.limit.map(|n| n as usize),
        call: ctx.options().clone(),
    };
    let plan = s
        .services
        .rebase_plan(&session, &dto::to_range(&p.range), &o)
        .await?;
    Ok(dto::plan(&plan))
}

async fn rebase_todo(
    _s: Arc<Shared>,
    _ctx: RequestContext,
    p: RebaseTodoParams,
) -> Result<PlanDto> {
    let plan = plan_of(&p.entries, p.range.as_ref().map(dto::to_range));
    plan.validate().map(dto::plan)
}

async fn rebase_parse_todo(
    _s: Arc<Shared>,
    _ctx: RequestContext,
    p: RebaseParseTodoParams,
) -> Result<PlanDto> {
    let o = FromTodoOptions {
        expand: None,
        range: p.range.as_ref().map(dto::to_range),
    };
    RebasePlan::from_todo(&p.text, &o).map(|plan| dto::plan(&plan))
}

async fn rebase_run(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: RebaseRunParams,
) -> Result<CommandResultDto<RewriteOutcomeDto>> {
    let session = s.session(&p.repo_id)?;
    let range = p.range.as_ref().map(dto::to_range);
    let o = rebase_options(
        p.rebase_merges.map(RebaseMergesParam::to_option),
        p.autostash,
        p.update_refs,
        &ctx,
    );
    let r = if let Some(entries) = &p.plan {
        let plan = plan_of(entries, range);
        s.services.rebase_run(&session, &plan, &o).await?
    } else {
        let Some(range) = range else {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "error.api.rebaseNoRange",
                    "A rebase needs a range or a plan.",
                ),
            ));
        };
        s.services.rebase(&session, &range, &o).await?
    };
    Ok(dto::command_result(&r, dto::outcome))
}

async fn rebase_reword(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: RebaseRewordParams,
) -> Result<CommandResultDto<RewriteOutcomeDto>> {
    let session = s.session(&p.repo_id)?;
    let o = rebase_options(None, p.autostash, None, &ctx);
    let r = s.services.reword(&session, &p.oid, &p.message, &o).await?;
    Ok(dto::command_result(&r, dto::outcome))
}

async fn rebase_drop(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: RebaseDropParams,
) -> Result<CommandResultDto<RewriteOutcomeDto>> {
    let session = s.session(&p.repo_id)?;
    let o = rebase_options(None, p.autostash, None, &ctx);
    let r = s.services.drop_commits(&session, &p.oids, &o).await?;
    Ok(dto::command_result(&r, dto::outcome))
}

// --- cherry-pick ------------------------------------------------------------------------------

async fn cherry_pick_run(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: CherryPickRunParams,
) -> Result<CommandResultDto<CherryPickResultDto>> {
    let session = s.session(&p.repo_id)?;
    let o = CherryPickRequest {
        mainline: p.mainline,
        no_commit: p.no_commit.unwrap_or(false),
        record_origin: p.record_origin.unwrap_or(false),
        allow_empty: p.allow_empty.unwrap_or(false),
        keep_redundant: p.keep_redundant.unwrap_or(false),
        run: run_options(&ctx),
    };
    let r = s.services.cherry_pick(&session, &p.oids, &o).await?;
    Ok(dto::command_result(&r, dto::cherry_pick_result))
}

async fn cherry_pick_plan(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: CherryPickPlanParams,
) -> Result<PlanDto> {
    let session = s.session(&p.repo_id)?;
    let plan = s
        .services
        .cherry_pick_plan(&session, &p.oids, ctx.options())
        .await?;
    Ok(dto::plan(&plan))
}

async fn cherry_pick_run_plan(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: CherryPickRunPlanParams,
) -> Result<CommandResultDto<RewriteOutcomeDto>> {
    let session = s.session(&p.repo_id)?;
    let plan = plan_of(&p.plan, None);
    let o = rebase_options(None, p.autostash, None, &ctx);
    let r = s.services.cherry_pick_run_plan(&session, &plan, &o).await?;
    Ok(dto::command_result(&r, dto::outcome))
}

// --- the banner and the sequencer -------------------------------------------------------------

async fn operation_state(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: RepoIdParams,
) -> Result<BannerDto> {
    let session = s.session(&p.repo_id)?;
    let banner = s.services.operation_state(&session, ctx.options()).await?;
    Ok(dto::banner(&banner))
}

async fn operation_continue(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: SequencerParams,
) -> Result<CommandResultDto<SequenceResultDto>> {
    let session = s.session(&p.repo_id)?;
    let r = s
        .services
        .continue_operation(&session, p.expect, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::sequence_result))
}

async fn operation_skip(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: SequencerParams,
) -> Result<CommandResultDto<SequenceResultDto>> {
    let session = s.session(&p.repo_id)?;
    let r = s
        .services
        .skip(&session, p.expect, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::sequence_result))
}

async fn operation_abort(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: SequencerParams,
) -> Result<CommandResultDto<AbortResultDto>> {
    let session = s.session(&p.repo_id)?;
    let r = s
        .services
        .abort(&session, p.expect, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::abort_result))
}

// --- conflicts --------------------------------------------------------------------------------

async fn conflicts_list(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: RepoIdParams,
) -> Result<ConflictsListResult> {
    let session = s.session(&p.repo_id)?;
    let list = s.services.conflicts_list(&session, ctx.options()).await?;
    Ok(dto::conflict_list(&list))
}

async fn conflicts_stages(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: ConflictsStagesParams,
) -> Result<ConflictStagesDto> {
    let session = s.session(&p.repo_id)?;
    let stages = s
        .services
        .conflict_stages(&session, &p.path, p.max_bytes, ctx.options())
        .await?;
    Ok(dto::conflict_stages(&stages))
}

async fn conflicts_parse(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: ConflictsParseParams,
) -> Result<ConflictFileViewDto> {
    let session = s.session(&p.repo_id)?;
    let view = s
        .services
        .conflict_parse(&session, &p.path, ctx.options())
        .await?;
    Ok(dto::conflict_file_view(&view))
}

async fn conflicts_take_side(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: ConflictsTakeSideParams,
) -> Result<CommandResultDto<ResolvedResultDto>> {
    let session = s.session(&p.repo_id)?;
    let r = s
        .services
        .take_side(&session, &p.paths, p.side, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::resolved_result))
}

async fn conflicts_resolve(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: ConflictsResolveParams,
) -> Result<CommandResultDto<ResolvedResultDto>> {
    let session = s.session(&p.repo_id)?;
    let resolution = match p.resolution {
        ResolutionParam::Ours {} => ConflictResolution::Ours,
        ResolutionParam::Theirs {} => ConflictResolution::Theirs,
        ResolutionParam::Delete {} => ConflictResolution::Delete,
        ResolutionParam::Text { text } => ConflictResolution::Text(text),
    };
    let r = s
        .services
        .resolve(&session, &p.path, &resolution, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::resolved_result))
}

async fn conflicts_mark_resolved(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: ConflictsMarkResolvedParams,
) -> Result<CommandResultDto<ResolvedResultDto>> {
    let session = s.session(&p.repo_id)?;
    let r = s
        .services
        .mark_resolved(&session, &p.paths, &run_options(&ctx))
        .await?;
    Ok(dto::command_result(&r, dto::resolved_result))
}

async fn conflicts_launch_tool(
    s: Arc<Shared>,
    ctx: RequestContext,
    p: ConflictsLaunchToolParams,
) -> Result<ConflictsLaunchToolResult> {
    let session = s.session(&p.repo_id)?;
    let tool = MergeToolCommand {
        executable: PathBuf::from(p.tool.executable),
        args: p.tool.args,
        trust_exit_code: p.tool.trust_exit_code.unwrap_or(false),
    };
    let r = s
        .services
        .launch_tool(&session, &p.path, &tool, ctx.options())
        .await?;
    Ok(ConflictsLaunchToolResult {
        exit_code: r.exit_code,
        resolved: r.resolved,
    })
}

/// Builds the method group over the rewrite services (TS `rewriteMethods(deps)`).
///
/// Its start hook watches the banner of every open repository and emits `operation.changed`
/// to the connections watching it ([`BannerBridge`]); the watches run in a group task on the
/// server's spawner and stop when the server is disposed.
pub fn rewrite_methods(deps: RewriteDeps) -> MethodGroup {
    let shared = Arc::new(Shared {
        services: Arc::clone(&deps.services),
        sessions: Arc::clone(&deps.sessions),
    });
    let bridge = BannerBridge::new(deps.services, deps.sessions);
    let runner = bridge.clone();
    let s = &shared;
    MethodGroup::builder("rewrite")
        .method::<MergeRun, _, _>(on(s, merge_run))
        .method::<MergeFastForward, _, _>(on(s, merge_fast_forward))
        .method::<MergeSquash, _, _>(on(s, merge_squash))
        .method::<MergeSquashMessage, _, _>(on(s, merge_squash_message))
        .method::<MergeAnalyze, _, _>(on(s, merge_analyze))
        .method::<RebasePlanMethod, _, _>(on(s, rebase_plan))
        .method::<RebaseTodo, _, _>(on(s, rebase_todo))
        .method::<RebaseParseTodo, _, _>(on(s, rebase_parse_todo))
        .method::<RebaseRun, _, _>(on(s, rebase_run))
        .method::<RebaseReword, _, _>(on(s, rebase_reword))
        .method::<RebaseDrop, _, _>(on(s, rebase_drop))
        .method::<CherryPickRun, _, _>(on(s, cherry_pick_run))
        .method::<CherryPickPlan, _, _>(on(s, cherry_pick_plan))
        .method::<CherryPickRunPlan, _, _>(on(s, cherry_pick_run_plan))
        .method::<OperationState, _, _>(on(s, operation_state))
        .method::<OperationContinue, _, _>(on(s, operation_continue))
        .method::<OperationSkip, _, _>(on(s, operation_skip))
        .method::<OperationAbort, _, _>(on(s, operation_abort))
        .method::<ConflictsList, _, _>(on(s, conflicts_list))
        .method::<ConflictsStages, _, _>(on(s, conflicts_stages))
        .method::<ConflictsParse, _, _>(on(s, conflicts_parse))
        .method::<ConflictsTakeSide, _, _>(on(s, conflicts_take_side))
        .method::<ConflictsResolve, _, _>(on(s, conflicts_resolve))
        .method::<ConflictsMarkResolved, _, _>(on(s, conflicts_mark_resolved))
        .method::<ConflictsLaunchTool, _, _>(on(s, conflicts_launch_tool))
        .event::<OperationChanged>()
        .on_start(move |sink| {
            bridge.start(sink);
            Release::new(move || bridge.release())
        })
        .task(move |cancel| async move { runner.run(cancel).await })
        .build()
}
