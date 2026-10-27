//! Merging (F-085, F-086, F-099): `merge` (fast-forward policy, message, unrelated histories),
//! `merge.fastForward` (any local branch, checked out or not) and `merge.squash` (stage only).
//! Port of `rewrite/handlers/merge.ts`.

use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandContext, CommandHandler, ParamIssue, RefsTouched,
    RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, HeadKind, RefName};
use gitaverse_kernel::{BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{FastForwardMode, MergeOptions, Pathspec, RefListOptions};

use super::common::{
    Issues, MOVING_AREAS, PortOutcome, RewriteHandlerDeps, before, index_tree_or_null, outcome,
    ports_for,
};
use crate::internal::refs::{Direction, apply_ref_changes};
use crate::internal::support::{
    born_head, branch_ref, head_record, is_message, is_ref_name_param, is_rev, need_worktree,
    read_head, resolve_commit, rev, rewrite_error, short_ref, undo_conflict,
};
use crate::internal::undo::{Evidence, redo_outcome, undo_outcome};
use crate::types::{
    FastForwardParams, MergeParams, RewriteOutcome, RewriteRefChange, RewriteStatus, RewriteTarget,
    SquashMergeParams,
};

/// Checks of a merge source and the shared preconditions of `merge` and `merge.squash`.
async fn merge_preconditions(ctx: &CommandContext, source: &str) -> Result<Vec<Warning>> {
    need_worktree(ctx.info())?;
    born_head(ctx).await?;
    resolve_commit(ctx, source).await?;
    Ok(Vec::new())
}

async fn redo_moving(ctx: &CommandContext, r: &RewriteOutcome) -> Result<RewriteOutcome> {
    redo_outcome(ctx, r).await?;
    Ok(r.clone())
}

/// The `merge` handler (F-085).
#[derive(Debug, Clone, Default)]
pub(crate) struct MergeHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for MergeHandler {
    type Params = MergeParams;
    type Output = RewriteOutcome;

    fn command_type(&self) -> &'static str {
        "merge"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn validate(&self, p: &MergeParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        i.check(is_rev(&p.source), "source", "a revision");
        if let Some(m) = &p.message {
            i.check(
                is_message(m),
                "message",
                "a non-empty message without control characters",
            );
        }
        i.0
    }

    fn describe(&self, p: &MergeParams) -> Message {
        Message::new("rewrite.merge.describe", format!("Merge {}", p.source))
            .with_param("source", p.source.clone())
    }

    fn touches(&self, _p: &MergeParams) -> Vec<ChangeArea> {
        MOVING_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &MergeParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &MergeParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a MergeParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(merge_preconditions(ctx, &p.source))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a MergeParams,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(async move {
            let ports = ports_for(ctx, &self.deps)?;
            let b = before(ctx).await?;
            let merge = MergeOptions {
                source: rev(&p.source)?,
                ff: p.ff,
                squash: false,
                message: p.message.clone(),
                allow_unrelated_histories: p.allow_unrelated_histories,
                no_verify: p.no_verify,
            };
            let r = ports
                .merge
                .merge(ctx.info(), &merge, &ctx.call_options())
                .await?;
            outcome(ctx, &b, r.into(), None, None).await
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a MergeParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(undo_outcome(ctx, r, Evidence::Merge))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a MergeParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(redo_moving(ctx, r))
    }
}

/// The branch a fast-forward moves: the given one, else the checked-out one.
async fn fast_forward_branch(ctx: &CommandContext, p: &FastForwardParams) -> Result<RefName> {
    if let Some(b) = &p.branch {
        return branch_ref(b);
    }
    let head = read_head(ctx).await?;
    match (head.kind, head.ref_name) {
        (HeadKind::Branch, Some(r)) => Ok(r),
        _ => Err(rewrite_error(
            ErrorCode::DetachedHead,
            "rewrite.fastForward.detached",
            "HEAD is not on a branch.",
        )),
    }
}

fn no_branch(branch: &RefName) -> gitaverse_kernel::AppError {
    rewrite_error(
        ErrorCode::NotFound,
        "rewrite.fastForward.noBranch",
        "The branch does not exist.",
    )
    .with_detail("branch", branch.as_str())
}

/// The `merge.fastForward` handler (F-086): moves a local branch to a descendant. The
/// checked-out branch moves with `merge --ff-only` (index and worktree follow); another branch
/// moves with a compare-and-swap ref update, refused while it is checked out in another
/// worktree.
#[derive(Debug, Clone, Default)]
pub(crate) struct FastForwardHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for FastForwardHandler {
    type Params = FastForwardParams;
    type Output = RewriteOutcome;

    fn command_type(&self) -> &'static str {
        "merge.fastForward"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn validate(&self, p: &FastForwardParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        if let Some(b) = &p.branch {
            i.check(
                is_ref_name_param(b, branch_ref),
                "branch",
                "a valid ref name",
            );
        }
        i.check(is_rev(&p.target), "target", "a revision");
        i.0
    }

    fn describe(&self, p: &FastForwardParams) -> Message {
        let shown = p.branch.as_deref().map_or("HEAD", short_ref);
        Message::new(
            "rewrite.fastForward.describe",
            format!("Fast-forward {shown} to {}", p.target),
        )
        .with_param(
            "branch",
            p.branch.clone().unwrap_or_else(|| "HEAD".to_owned()),
        )
        .with_param("target", p.target.clone())
    }

    fn touches(&self, _p: &FastForwardParams) -> Vec<ChangeArea> {
        MOVING_AREAS.to_vec()
    }

    fn refs_touched(&self, p: &FastForwardParams) -> RefsTouched {
        match p.branch.as_deref().map(branch_ref) {
            None => RefsTouched::Head,
            Some(Ok(r)) => RefsTouched::Names(vec![r]),
            // Validated parameters always complete into a branch; never reached.
            Some(Err(_)) => RefsTouched::Names(Vec::new()),
        }
    }

    fn discards_worktree(&self, _p: &FastForwardParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a FastForwardParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let branch = fast_forward_branch(ctx, p).await?;
            let head = read_head(ctx).await?;
            let on_head = head.kind == HeadKind::Branch && head.ref_name.as_ref() == Some(&branch);
            if on_head {
                need_worktree(ctx.info())?;
            }
            let opts = ctx.call_options();
            let listed = ctx
                .engine
                .refs
                .list(
                    ctx.info(),
                    &RefListOptions {
                        patterns: vec![branch.as_str().to_owned()],
                    },
                    &opts,
                )
                .await?;
            let Some(r) = listed.into_iter().find(|r| r.name == branch) else {
                return Err(no_branch(&branch));
            };
            if !on_head && let Some(wt) = &r.worktree_path {
                return Err(rewrite_error(
                    ErrorCode::PreconditionFailed,
                    "rewrite.fastForward.checkedOutElsewhere",
                    "The branch is checked out in another worktree; fast-forward it there.",
                )
                .with_detail("branch", branch.as_str())
                .with_detail("worktree", wt.as_str()));
            }
            let target = resolve_commit(ctx, &p.target).await?;
            let ancestor = ctx
                .engine
                .log
                .is_ancestor(ctx.info(), &r.oid.clone().into(), &target.into(), &opts)
                .await?;
            if !ancestor {
                return Err(rewrite_error(
                    ErrorCode::NonFastForward,
                    "rewrite.fastForward.diverged",
                    "The branch is not an ancestor of the target; merge or rebase instead.",
                )
                .with_detail("branch", branch.as_str())
                .with_detail("target", p.target.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a FastForwardParams,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(async move {
            let branch = fast_forward_branch(ctx, p).await?;
            let target = resolve_commit(ctx, &p.target).await?;
            let b = before(ctx).await?;
            let head = &b.head.head;
            if head.kind == HeadKind::Branch && head.ref_name.as_ref() == Some(&branch) {
                let ports = ports_for(ctx, &self.deps)?;
                let merge = MergeOptions::new(target.into(), FastForwardMode::Only);
                let r = ports
                    .merge
                    .merge(ctx.info(), &merge, &ctx.call_options())
                    .await?;
                return outcome(ctx, &b, r.into(), None, None).await;
            }
            let Some(old) = b.refs.get(branch.as_str()).cloned() else {
                return Err(no_branch(&branch));
            };
            if old != target.as_str() {
                let moved = apply_ref_changes(
                    ctx,
                    &[RewriteRefChange {
                        ref_name: branch.as_str().to_owned(),
                        before: Some(old.clone()),
                        after: Some(target.as_str().to_owned()),
                    }],
                    Direction::Redo,
                    &format!("gitaverse: fast-forward {}", short_ref(branch.as_str())),
                )
                .await;
                if let Err(e) = moved {
                    return Err(if e.code() == ErrorCode::UndoConflict {
                        rewrite_error(
                            ErrorCode::Stale,
                            "rewrite.fastForward.moved",
                            "The branch moved meanwhile.",
                        )
                    } else {
                        e
                    });
                }
            }
            let status = if old == target.as_str() {
                RewriteStatus::UpToDate
            } else {
                RewriteStatus::FastForward
            };
            outcome(
                ctx,
                &b,
                PortOutcome::finished(status),
                Some(RewriteTarget {
                    ref_name: Some(branch.as_str().to_owned()),
                    before: old,
                }),
                None,
            )
            .await
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a FastForwardParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(undo_outcome(ctx, r, Evidence::Never))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a FastForwardParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(redo_moving(ctx, r))
    }
}

async fn squash(
    ctx: &CommandContext,
    deps: &RewriteHandlerDeps,
    p: &SquashMergeParams,
) -> Result<RewriteOutcome> {
    let ports = ports_for(ctx, deps)?;
    let b = before(ctx).await?;
    let merge = MergeOptions {
        squash: true,
        allow_unrelated_histories: p.allow_unrelated_histories,
        ..MergeOptions::new(rev(&p.source)?, FastForwardMode::Auto)
    };
    let r = ports
        .merge
        .merge(ctx.info(), &merge, &ctx.call_options())
        .await?;
    let index = index_tree_or_null(ctx).await?;
    outcome(
        ctx,
        &b,
        r.into(),
        None,
        Some(crate::types::StagedIndex { index }),
    )
    .await
}

/// `UndoConflict` unless HEAD and the index are where a staging command started (the redo of
/// squash merges and `noCommit` cherry-picks).
pub(crate) async fn expect_start_state(ctx: &CommandContext, r: &RewriteOutcome) -> Result<()> {
    let head = read_head(ctx).await?;
    let at = head_record(&head);
    if at.ref_name != r.pre.ref_name || at.oid != r.pre.oid {
        return Err(undo_conflict("head"));
    }
    if let Some(before) = &r.index_before {
        let now = index_tree_or_null(ctx).await?;
        if now.as_ref() != Some(before) {
            return Err(undo_conflict("index"));
        }
    }
    Ok(())
}

/// The `merge.squash` handler (F-099): stages the changes of the source without committing
/// (the user writes one commit). Undo puts the index and the changed files back; redo stages
/// again.
#[derive(Debug, Clone, Default)]
pub(crate) struct SquashMergeHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for SquashMergeHandler {
    type Params = SquashMergeParams;
    type Output = RewriteOutcome;

    fn command_type(&self) -> &'static str {
        "merge.squash"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn validate(&self, p: &SquashMergeParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        i.check(is_rev(&p.source), "source", "a revision");
        i.0
    }

    fn describe(&self, p: &SquashMergeParams) -> Message {
        Message::new(
            "rewrite.squash.describe",
            format!("Squash merge {}", p.source),
        )
        .with_param("source", p.source.clone())
    }

    fn touches(&self, _p: &SquashMergeParams) -> Vec<ChangeArea> {
        MOVING_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &SquashMergeParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &SquashMergeParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SquashMergeParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(merge_preconditions(ctx, &p.source))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SquashMergeParams,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(squash(ctx, &self.deps, p))
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SquashMergeParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(undo_outcome(ctx, r, Evidence::Never))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SquashMergeParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(async move {
            expect_start_state(ctx, r).await?;
            squash(ctx, &self.deps, p).await
        })
    }
}
