//! The method markers of the rewrite group (rust-coding-standards.md §14.2): one per TS method,
//! with the TS name. Calls are typed by marker: `client.call::<MergeRun>(params, &opts)`.

use gitaverse_api::api_method;

use crate::dtos::{
    AbortResultDto, BannerDto, CherryPickResultDto, CommandResultDto, ConflictFileViewDto,
    ConflictStagesDto, ConflictsLaunchToolResult, ConflictsListResult, MergeAnalysisDto,
    MergeSquashMessageResult, PlanDto, ResolvedResultDto, RewriteOutcomeDto, SequenceResultDto,
};
use crate::params::{
    CherryPickPlanParams, CherryPickRunParams, CherryPickRunPlanParams, ConflictsLaunchToolParams,
    ConflictsListParams, ConflictsMarkResolvedParams, ConflictsParseParams, ConflictsResolveParams,
    ConflictsStagesParams, ConflictsTakeSideParams, MergeAnalyzeParams, MergeFastForwardParams,
    MergeRunParams, MergeSquashMessageParams, MergeSquashParams, OperationAbortParams,
    OperationContinueParams, OperationSkipParams, OperationStateParams, RebaseDropParams,
    RebaseParseTodoParams, RebasePlanParams, RebaseRewordParams, RebaseRunParams, RebaseTodoParams,
};

api_method! {
    /// `merge.run`: merges a branch, ref or commit into HEAD (F-085).
    pub MergeRun = "merge.run" (MergeRunParams) -> CommandResultDto<RewriteOutcomeDto>;
    /// `merge.fastForward`: fast-forwards a local branch (F-086).
    pub MergeFastForward = "merge.fastForward" (MergeFastForwardParams)
        -> CommandResultDto<RewriteOutcomeDto>;
    /// `merge.squash`: stages the changes of a source without committing (F-099).
    pub MergeSquash = "merge.squash" (MergeSquashParams) -> CommandResultDto<RewriteOutcomeDto>;
    /// `merge.squashMessage`: a suggested message for a squash commit.
    pub MergeSquashMessage = "merge.squashMessage" (MergeSquashMessageParams)
        -> MergeSquashMessageResult;
    /// `merge.analyze`: what a merge would do, without touching the worktree.
    pub MergeAnalyze = "merge.analyze" (MergeAnalyzeParams) -> MergeAnalysisDto;
    /// `rebase.plan`: the plan of a plain rebase of a range.
    pub RebasePlan = "rebase.plan" (RebasePlanParams) -> PlanDto;
    /// `rebase.todo`: validates entries and renders the git todo.
    pub RebaseTodo = "rebase.todo" (RebaseTodoParams) -> PlanDto;
    /// `rebase.parseTodo`: reads a git todo.
    pub RebaseParseTodo = "rebase.parseTodo" (RebaseParseTodoParams) -> PlanDto;
    /// `rebase.run`: a plain rebase of a range, or an interactive plan (F-087, F-088).
    pub RebaseRun = "rebase.run" (RebaseRunParams) -> CommandResultDto<RewriteOutcomeDto>;
    /// `rebase.reword`: rewords a commit from the graph.
    pub RebaseReword = "rebase.reword" (RebaseRewordParams) -> CommandResultDto<RewriteOutcomeDto>;
    /// `rebase.drop`: drops commits from the graph.
    pub RebaseDrop = "rebase.drop" (RebaseDropParams) -> CommandResultDto<RewriteOutcomeDto>;
    /// `cherryPick.run`: applies commits onto HEAD (F-089).
    pub CherryPickRun = "cherryPick.run" (CherryPickRunParams)
        -> CommandResultDto<CherryPickResultDto>;
    /// `cherryPick.plan`: the plan of a multi-commit pick.
    pub CherryPickPlan = "cherryPick.plan" (CherryPickPlanParams) -> PlanDto;
    /// `cherryPick.runPlan`: runs an edited pick plan (F-096).
    pub CherryPickRunPlan = "cherryPick.runPlan" (CherryPickRunPlanParams)
        -> CommandResultDto<RewriteOutcomeDto>;
    /// `operation.state`: the in-progress banner (F-090).
    pub OperationState = "operation.state" (OperationStateParams) -> BannerDto;
    /// `operation.continue`: continues the operation in progress.
    pub OperationContinue = "operation.continue" (OperationContinueParams)
        -> CommandResultDto<SequenceResultDto>;
    /// `operation.skip`: skips the commit the operation stopped at.
    pub OperationSkip = "operation.skip" (OperationSkipParams)
        -> CommandResultDto<SequenceResultDto>;
    /// `operation.abort`: aborts the operation in progress.
    pub OperationAbort = "operation.abort" (OperationAbortParams)
        -> CommandResultDto<AbortResultDto>;
    /// `conflicts.list`: the conflicted paths and the side names.
    pub ConflictsList = "conflicts.list" (ConflictsListParams) -> ConflictsListResult;
    /// `conflicts.stages`: the stages of a conflicted path with their contents.
    pub ConflictsStages = "conflicts.stages" (ConflictsStagesParams) -> ConflictStagesDto;
    /// `conflicts.parse`: a conflicted text file parsed into regions (F-092).
    pub ConflictsParse = "conflicts.parse" (ConflictsParseParams) -> ConflictFileViewDto;
    /// `conflicts.takeSide`: resolves paths with one side (F-091).
    pub ConflictsTakeSide = "conflicts.takeSide" (ConflictsTakeSideParams)
        -> CommandResultDto<ResolvedResultDto>;
    /// `conflicts.resolve`: writes a resolution and marks the path resolved (F-092, F-093).
    pub ConflictsResolve = "conflicts.resolve" (ConflictsResolveParams)
        -> CommandResultDto<ResolvedResultDto>;
    /// `conflicts.markResolved`: marks paths resolved as they are.
    pub ConflictsMarkResolved = "conflicts.markResolved" (ConflictsMarkResolvedParams)
        -> CommandResultDto<ResolvedResultDto>;
    /// `conflicts.launchTool`: runs an external merge tool on a path.
    pub ConflictsLaunchTool = "conflicts.launchTool" (ConflictsLaunchToolParams)
        -> ConflictsLaunchToolResult;
}
