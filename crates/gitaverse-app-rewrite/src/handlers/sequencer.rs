//! Continuing, skipping and aborting the operation in progress (F-087, F-090). These commands
//! are not journaled: the operation's own journal entry is what undo reverts (an abort restores
//! the state before the operation; a continued operation is undone through that entry). Port
//! of `rewrite/handlers/sequencer.ts`.

use gitaverse_app_commands::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    OperationKind, RefsTouched, Warning,
};
use gitaverse_domain::{ChangeArea, RepositoryOperationState};
use gitaverse_kernel::{BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{Pathspec, SequenceOutcome};

use super::common::{RewriteHandlerDeps, ports_for};
use crate::internal::support::{conflict_summary, need_worktree, read_head, rewrite_error};
use crate::types::{
    AbortResult, RewriteOperation, SequenceResult, SequenceStatus, SequencerParams,
};

const SEQUENCER_AREAS: [ChangeArea; 6] = [
    ChangeArea::Head,
    ChangeArea::Refs,
    ChangeArea::Index,
    ChangeArea::Worktree,
    ChangeArea::OpState,
    ChangeArea::Stash,
];

/// Every operation a sequencer command may run during.
fn during() -> AllowDuringOperation {
    AllowDuringOperation::Only(vec![
        OperationKind::Merge,
        OperationKind::Rebase,
        OperationKind::CherryPick,
        OperationKind::Revert,
    ])
}

fn no_operation() -> gitaverse_kernel::AppError {
    rewrite_error(
        ErrorCode::PreconditionFailed,
        "rewrite.sequencer.noOperation",
        "No operation is in progress.",
    )
}

/// The operation in progress, checked against `expect` (`Stale` when it changed).
async fn current(
    ctx: &CommandContext,
    p: &SequencerParams,
) -> Result<(OperationKind, RepositoryOperationState)> {
    let state = ctx
        .engine
        .discovery
        .operation_state(ctx.info(), &ctx.call_options())
        .await?;
    let Some(kind) = OperationKind::of(&state) else {
        return Err(no_operation());
    };
    if let Some(expect) = p.expect
        && expect != kind
    {
        return Err(rewrite_error(
            ErrorCode::Stale,
            "rewrite.sequencer.otherOperation",
            "Another operation is in progress than the one shown.",
        )
        .with_detail("expected", expect.as_str())
        .with_detail("actual", kind.as_str()));
    }
    Ok((kind, state))
}

async fn check(ctx: &CommandContext, p: &SequencerParams) -> Result<Vec<Warning>> {
    need_worktree(ctx.info())?;
    let (kind, _) = current(ctx, p).await?;
    if kind == OperationKind::Bisect {
        return Err(rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.sequencer.bisect",
            "A bisect cannot be continued, skipped or aborted here.",
        ));
    }
    Ok(Vec::new())
}

/// The JSON form of a sequence outcome (TS `sequenceResult`).
pub(crate) fn sequence_result(out: SequenceOutcome) -> SequenceResult {
    match out {
        SequenceOutcome::Completed { head, .. } => SequenceResult {
            status: SequenceStatus::Completed,
            reason: None,
            operation: None,
            conflicts: Vec::new(),
            head: head.map(gitaverse_domain::Oid::into_string),
        },
        SequenceOutcome::UpToDate { head } => SequenceResult {
            status: SequenceStatus::UpToDate,
            reason: None,
            operation: None,
            conflicts: Vec::new(),
            head: head.map(gitaverse_domain::Oid::into_string),
        },
        SequenceOutcome::Stopped(s) => SequenceResult {
            status: SequenceStatus::Stopped,
            reason: Some(s.reason),
            operation: Some(RewriteOperation::of(&s.operation)),
            conflicts: s.conflicts.iter().map(conflict_summary).collect(),
            head: s.head.map(gitaverse_domain::Oid::into_string),
        },
    }
}

/// `rewrite.continue` or `rewrite.skip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// `rewrite.continue`.
    Continue,
    /// `rewrite.skip`.
    Skip,
}

/// The `rewrite.continue` and `rewrite.skip` handlers.
#[derive(Debug, Clone)]
pub(crate) struct StepHandler {
    pub(crate) step: Step,
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for StepHandler {
    type Params = SequencerParams;
    type Output = SequenceResult;

    fn command_type(&self) -> &'static str {
        match self.step {
            Step::Continue => "rewrite.continue",
            Step::Skip => "rewrite.skip",
        }
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        during()
    }

    fn describe(&self, p: &SequencerParams) -> Message {
        let what = p.expect.map_or("the operation", OperationKind::as_str);
        let m = match self.step {
            Step::Continue => Message::new("rewrite.continue.describe", format!("Continue {what}")),
            Step::Skip => Message::new("rewrite.skip.describe", format!("Skip {what}")),
        };
        m.with_param("operation", p.expect.map_or("", OperationKind::as_str))
    }

    fn touches(&self, _p: &SequencerParams) -> Vec<ChangeArea> {
        SEQUENCER_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &SequencerParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SequencerParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SequencerParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(check(ctx, p))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SequencerParams,
    ) -> BoxFuture<'a, Result<SequenceResult>> {
        Box::pin(async move {
            let ports = ports_for(ctx, &self.deps)?;
            let opts = ctx.call_options();
            let r = match self.step {
                Step::Continue => {
                    ports
                        .sequencer
                        .continue_operation(ctx.info(), &opts)
                        .await?
                }
                Step::Skip => ports.sequencer.skip(ctx.info(), &opts).await?,
            };
            Ok(sequence_result(r))
        })
    }
}

/// The `rewrite.abort` handler: restores the state before the operation.
#[derive(Debug, Clone, Default)]
pub(crate) struct AbortHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for AbortHandler {
    type Params = SequencerParams;
    type Output = AbortResult;

    fn command_type(&self) -> &'static str {
        "rewrite.abort"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        during()
    }

    fn describe(&self, p: &SequencerParams) -> Message {
        let what = p.expect.map_or("the operation", OperationKind::as_str);
        Message::new("rewrite.abort.describe", format!("Abort {what}"))
            .with_param("operation", p.expect.map_or("", OperationKind::as_str))
    }

    fn touches(&self, _p: &SequencerParams) -> Vec<ChangeArea> {
        SEQUENCER_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &SequencerParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SequencerParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SequencerParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(check(ctx, p))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SequencerParams,
    ) -> BoxFuture<'a, Result<AbortResult>> {
        Box::pin(async move {
            let ports = ports_for(ctx, &self.deps)?;
            let (kind, _) = current(ctx, p).await?;
            ports
                .sequencer
                .abort(ctx.info(), &ctx.call_options())
                .await?;
            let head = read_head(ctx).await?;
            Ok(AbortResult {
                aborted: kind,
                head: head.oid.map(gitaverse_domain::Oid::into_string),
            })
        })
    }
}
