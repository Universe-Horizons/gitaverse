//! The collaborators of the rewrite group (TS `RewriteApiServices` and the `Pick` of
//! `RepositoryRegistry`): traits the host's real services implement, so the unit tests can supply
//! small fakes.

use std::sync::Arc;

use gitaverse_api::ReadRegistry;
use gitaverse_application::{
    AbortResult, BannerListener, BannerWatch, CherryPickRequest, CherryPickResult, CommandResult,
    ConflictFileView, ConflictList, ConflictResolution, MergeAnalysis, MergeAnalyzeOptions,
    MergeRequest, OperationBanner, OperationKind, RebasePlan, RebasePlanOptions, RebaseRange,
    RebaseRunOptions, RegistryEvent, RepoSummary, RepositorySession, ResolvedResult,
    RewriteOutcome, RewriteServices, RunOptions, SequenceResult,
};
use gitaverse_domain::RepoId;
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, EventBus, Result};
use gitaverse_ports::{ConflictSide, ConflictStages, MergeToolCommand, MergeToolResult};

/// The future of a service call borrowing its arguments.
pub type ServiceFuture<'a, T> = BoxFuture<'a, Result<T>>;

/// The part of the rewrite services the group uses (TS `RewriteApiServices`, a `Pick` of
/// `MergeService`, `SquashMergeService`, `RebaseService`, `CherryPickService`,
/// `ConflictService` and `OperationStateService`), flattened into one trait. Implemented by
/// [`RewriteServices`] (the host's `create_rewrite_services(...)`).
pub trait RewriteApiServices: Send + Sync {
    /// `MergeService::merge`.
    fn merge<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a MergeRequest,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `MergeService::fast_forward`.
    fn fast_forward<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        target: &'a str,
        branch: Option<&'a str>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `MergeService::analyze`.
    fn analyze<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a MergeAnalyzeOptions,
    ) -> ServiceFuture<'a, MergeAnalysis>;

    /// `SquashMergeService::squash`.
    fn squash<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        allow_unrelated_histories: bool,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `SquashMergeService::suggested_message`.
    fn suggested_message<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, String>;

    /// `RebaseService::plan`.
    fn rebase_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        range: &'a RebaseRange,
        o: &'a RebasePlanOptions,
    ) -> ServiceFuture<'a, RebasePlan>;

    /// `RebaseService::run` (an interactive plan).
    fn rebase_run<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        plan: &'a RebasePlan,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `RebaseService::rebase` (a plain rebase of a range).
    fn rebase<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        range: &'a RebaseRange,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `RebaseService::reword`.
    fn reword<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oid: &'a str,
        message: &'a str,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `RebaseService::drop`.
    fn drop_commits<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `CherryPickService::pick`.
    fn cherry_pick<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a CherryPickRequest,
    ) -> ServiceFuture<'a, CommandResult<CherryPickResult>>;

    /// `CherryPickService::plan`.
    fn cherry_pick_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, RebasePlan>;

    /// `CherryPickService::run_plan`.
    fn cherry_pick_run_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        plan: &'a RebasePlan,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>>;

    /// `ConflictService::list`.
    fn conflicts_list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictList>;

    /// `ConflictService::stages`.
    fn conflict_stages<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        max_bytes: Option<u64>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictStages>;

    /// `ConflictService::parse`.
    fn conflict_parse<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictFileView>;

    /// `ConflictService::take_side`.
    fn take_side<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        paths: &'a [String],
        side: ConflictSide,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>>;

    /// `ConflictService::resolve`.
    fn resolve<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        resolution: &'a ConflictResolution,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>>;

    /// `ConflictService::mark_resolved`.
    fn mark_resolved<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        paths: &'a [String],
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>>;

    /// `ConflictService::launch_tool`.
    fn launch_tool<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        tool: &'a MergeToolCommand,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, MergeToolResult>;

    /// `OperationStateService::get`.
    fn operation_state<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, OperationBanner>;

    /// `OperationStateService::watch`: a watch that calls `listener` with the banner now and
    /// whenever it changes; the caller runs it ([`BannerWatchHandle::run`]).
    fn watch_banner(
        &self,
        session: &Arc<RepositorySession>,
        listener: BannerListener,
    ) -> Arc<dyn BannerWatchHandle>;

    /// `OperationStateService::continue_operation` (TS `continue`).
    fn continue_operation<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<SequenceResult>>;

    /// `OperationStateService::skip`.
    fn skip<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<SequenceResult>>;

    /// `OperationStateService::abort`.
    fn abort<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<AbortResult>>;
}

/// A banner watch (TS: the `Release` of `OperationStateService.watch`, which read in the
/// background): [`run`](Self::run) does the reading until released or cancelled (the group's
/// bridge runs it on the server's spawner), [`release`](Self::release) stops it. Implemented by
/// [`BannerWatch`].
pub trait BannerWatchHandle: Send + Sync {
    /// Reads the banner now and after every relevant change, calling the listener once per
    /// distinct banner, until released or `cancel` is cancelled.
    fn run(&self, cancel: CancellationToken) -> BoxFuture<'_, ()>;
    /// Stops watching (idempotent); [`run`](Self::run) returns.
    fn release(&self);
}

impl BannerWatchHandle for BannerWatch {
    fn run(&self, cancel: CancellationToken) -> BoxFuture<'_, ()> {
        Box::pin(BannerWatch::run(self, cancel))
    }

    fn release(&self) {
        BannerWatch::release(self);
    }
}

/// Where repository ids resolve to sessions (TS `Pick<RepositoryRegistry, 'get' | 'list' |
/// 'events'>`); implemented by everything that implements the read group's [`ReadRegistry`],
/// the host's `RepositoryRegistry` included.
pub trait RewriteSessions: Send + Sync {
    /// The open session with `id`.
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>>;
    /// Summaries of the open sessions, in opening order.
    fn list(&self) -> Vec<RepoSummary>;
    /// `repo.opened` and `repo.closed`.
    fn events(&self) -> &EventBus<RegistryEvent>;
}

impl<T: ReadRegistry + ?Sized> RewriteSessions for T {
    fn get(&self, id: &RepoId) -> Option<Arc<RepositorySession>> {
        ReadRegistry::get(self, id)
    }

    fn list(&self) -> Vec<RepoSummary> {
        ReadRegistry::list(self)
    }

    fn events(&self) -> &EventBus<RegistryEvent> {
        ReadRegistry::events(self)
    }
}

impl RewriteApiServices for RewriteServices {
    fn merge<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a MergeRequest,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(self.merge.merge(session, source, o))
    }

    fn fast_forward<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        target: &'a str,
        branch: Option<&'a str>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(self.merge.fast_forward(session, target, branch, o))
    }

    fn analyze<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a MergeAnalyzeOptions,
    ) -> ServiceFuture<'a, MergeAnalysis> {
        Box::pin(self.merge.analyze(session, source, o))
    }

    fn squash<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        allow_unrelated_histories: bool,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(
            self.squash_merge
                .squash(session, source, allow_unrelated_histories, o),
        )
    }

    fn suggested_message<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, String> {
        Box::pin(self.squash_merge.suggested_message(session, source, o))
    }

    fn rebase_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        range: &'a RebaseRange,
        o: &'a RebasePlanOptions,
    ) -> ServiceFuture<'a, RebasePlan> {
        Box::pin(self.rebase.plan(session, range, o))
    }

    fn rebase_run<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        plan: &'a RebasePlan,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(self.rebase.run(session, plan, o))
    }

    fn rebase<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        range: &'a RebaseRange,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(self.rebase.rebase(session, range, o))
    }

    fn reword<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oid: &'a str,
        message: &'a str,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(self.rebase.reword(session, oid, message, o))
    }

    fn drop_commits<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(self.rebase.drop(session, oids, o))
    }

    fn cherry_pick<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a CherryPickRequest,
    ) -> ServiceFuture<'a, CommandResult<CherryPickResult>> {
        Box::pin(self.cherry_pick.pick(session, oids, o))
    }

    fn cherry_pick_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, RebasePlan> {
        Box::pin(self.cherry_pick.plan(session, oids, o))
    }

    fn cherry_pick_run_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        plan: &'a RebasePlan,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        Box::pin(self.cherry_pick.run_plan(session, plan, o))
    }

    fn conflicts_list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictList> {
        Box::pin(self.conflicts.list(session, o))
    }

    fn conflict_stages<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        max_bytes: Option<u64>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictStages> {
        Box::pin(self.conflicts.stages(session, path, max_bytes, o))
    }

    fn conflict_parse<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictFileView> {
        Box::pin(self.conflicts.parse(session, path, o))
    }

    fn take_side<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        paths: &'a [String],
        side: ConflictSide,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>> {
        Box::pin(self.conflicts.take_side(session, paths, side, o))
    }

    fn resolve<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        resolution: &'a ConflictResolution,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>> {
        Box::pin(self.conflicts.resolve(session, path, resolution, o))
    }

    fn mark_resolved<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        paths: &'a [String],
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>> {
        Box::pin(self.conflicts.mark_resolved(session, paths, o))
    }

    fn launch_tool<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        tool: &'a MergeToolCommand,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, MergeToolResult> {
        Box::pin(self.conflicts.launch_tool(session, path, tool, o))
    }

    fn operation_state<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, OperationBanner> {
        Box::pin(self.operation_state.get(session, o))
    }

    fn watch_banner(
        &self,
        session: &Arc<RepositorySession>,
        listener: BannerListener,
    ) -> Arc<dyn BannerWatchHandle> {
        Arc::new(
            self.operation_state
                .watch(session, move |banner| listener(banner)),
        )
    }

    fn continue_operation<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<SequenceResult>> {
        Box::pin(self.operation_state.continue_operation(session, expect, o))
    }

    fn skip<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<SequenceResult>> {
        Box::pin(self.operation_state.skip(session, expect, o))
    }

    fn abort<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<AbortResult>> {
        Box::pin(self.operation_state.abort(session, expect, o))
    }
}
