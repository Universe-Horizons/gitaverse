//! History safety commands (F-062, F-063): reset with the four modes (Strategy: soft / mixed /
//! hard / keep) and revert (merges with a mainline parent). Reset warns before dropping
//! published commits from a branch. Port of `local/handlers/history.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_app_commands::{
    CommandContext, CommandHandler, ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_app_queries::PublishedStateService;
use gitaverse_domain::{ChangeArea, HeadKind, Oid};
use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{CommitQuery, CommitRefs, Pathspec, ResetMode, ResetOptions, RevertOptions};

use crate::handlers::staging::short;
use crate::published::published_warnings;
use crate::support::{Issues, born_head, must, resolve_commit, rev, rev_of, undo_conflict};
use crate::types::{LocalResetMode, ResetParams, ResetResult, RevertParams, RevertResult};
use crate::undo::{
    ExpectedHead, check_backup, expect_head, expect_snapshot_head, move_head_commit, restore_index,
    restore_worktree,
};

/// Whether a reset mode changes worktree files.
fn changes_worktree(mode: LocalResetMode) -> bool {
    matches!(mode, LocalResetMode::Hard | LocalResetMode::Keep)
}

fn reset_mode(mode: LocalResetMode) -> ResetMode {
    match mode {
        LocalResetMode::Soft => ResetMode::Soft,
        LocalResetMode::Mixed => ResetMode::Mixed,
        LocalResetMode::Hard => ResetMode::Hard,
        LocalResetMode::Keep => ResetMode::Keep,
    }
}

/// Puts HEAD (branch or detached) back from `from` to the snapshot's commit, then the index
/// and, when `worktree`, the files (compare-and-swap on HEAD; nothing changes on a mismatch).
async fn undo_head_move(
    ctx: &CommandContext,
    snap: &RepoSnapshot,
    from: &str,
    worktree: bool,
) -> Result<()> {
    let Some(to) = snap.head.oid.as_ref() else {
        return Err(undo_conflict("head"));
    };
    if worktree {
        check_backup(snap)?;
    }
    let expected = ExpectedHead {
        ref_name: if snap.head.kind == HeadKind::Detached {
            None
        } else {
            snap.head.ref_name.as_ref().map(|r| r.as_str().to_owned())
        },
        oid: from.to_owned(),
    };
    let head = expect_head(ctx, &expected).await?;
    move_head_commit(ctx, &head, &must(Oid::parse(from))?, to, "gitaverse: undo").await?;
    restore_index(ctx, snap).await?;
    if worktree {
        restore_worktree(ctx, snap, &[Pathspec::new(".")]).await?;
    }
    Ok(())
}

/// Most dropped commits read to find the oldest ones (beyond it only the last read counts).
const DROPPED_SCAN_LIMIT: usize = 20_000;

/// The oldest commits a reset from `head` to `target` drops (`target..head` commits none of
/// whose parents is dropped). Published state is closed under ancestry, so checking these and
/// HEAD finds any published commit the reset drops, also below unpublished local commits. A
/// failing listing is not fatal (HEAD alone is checked); cancellation is returned.
async fn oldest_dropped(ctx: &CommandContext, target: &Oid, head: &Oid) -> Result<Vec<Oid>> {
    let limit = u32::try_from(DROPPED_SCAN_LIMIT + 1).unwrap_or(u32::MAX);
    let mut stream = ctx.engine.log.search(
        ctx.info(),
        &CommitQuery {
            refs: Some(CommitRefs::Revs(vec![rev(&format!("{target}..{head}"))?])),
            limit: Some(limit),
            ..CommitQuery::default()
        },
        &ctx.call_options(),
    );
    let mut order: Vec<(Oid, Vec<Oid>)> = Vec::new();
    let mut seen: HashSet<Oid> = HashSet::new();
    let mut last: Option<Oid> = None;
    while let Some(c) = stream.next().await {
        last = Some(c.oid.clone());
        if order.len() >= DROPPED_SCAN_LIMIT {
            stream.cancel();
            break;
        }
        seen.insert(c.oid.clone());
        order.push((c.oid, c.parents));
    }
    let done = stream.completion().await;
    if let Err(e) = done
        && order.len() < DROPPED_SCAN_LIMIT
    {
        if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) {
            return Err(e);
        }
        tracing::debug!(code = e.code().as_str(), "dropped-commit listing failed");
        return Ok(Vec::new());
    }
    if ctx.cancel.is_cancelled() {
        return Err(ctx.cancel.reason().unwrap_or_else(AppError::cancelled));
    }
    let mut oldest: Vec<Oid> = order
        .iter()
        .filter(|(_, ps)| ps.iter().all(|p| !seen.contains(p)))
        .map(|(oid, _)| oid.clone())
        .collect();
    if order.len() >= DROPPED_SCAN_LIMIT
        && let Some(last) = last
    {
        oldest.push(last);
    }
    Ok(oldest)
}

/// The `reset` handler.
pub(crate) struct ResetHandler {
    pub(crate) published: Arc<PublishedStateService>,
}

impl CommandHandler for ResetHandler {
    type Params = ResetParams;
    type Output = ResetResult;

    local_meta!("reset");

    fn validate(&self, p: &ResetParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.rev(&p.target, "target");
        i.into_vec()
    }

    fn describe(&self, p: &ResetParams) -> Message {
        Message::new(
            "local.reset.describe",
            format!("Reset ({}) to {}", p.mode.as_str(), p.target),
        )
        .with_param("mode", p.mode.as_str())
        .with_param("target", p.target.as_str())
    }

    fn touches(&self, p: &ResetParams) -> Vec<ChangeArea> {
        match p.mode {
            LocalResetMode::Soft => vec![ChangeArea::Head, ChangeArea::Refs],
            LocalResetMode::Mixed => vec![ChangeArea::Head, ChangeArea::Refs, ChangeArea::Index],
            LocalResetMode::Hard | LocalResetMode::Keep => vec![
                ChangeArea::Head,
                ChangeArea::Refs,
                ChangeArea::Index,
                ChangeArea::Worktree,
            ],
        }
    }

    fn refs_touched(&self, _p: &ResetParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, p: &ResetParams) -> Option<Vec<Pathspec>> {
        changes_worktree(p.mode).then(|| vec![Pathspec::new(".")])
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a ResetParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let (_, head) = born_head(ctx).await?;
            let target = resolve_commit(ctx, &p.target).await?;
            if target == head {
                return Ok(Vec::new());
            }
            let forward = ctx
                .engine
                .log
                .is_ancestor(
                    ctx.info(),
                    &rev_of(&head)?,
                    &rev_of(&target)?,
                    &ctx.call_options(),
                )
                .await?;
            if forward {
                return Ok(Vec::new());
            }
            let mut oids = vec![head.clone()];
            oids.extend(oldest_dropped(ctx, &target, &head).await?);
            published_warnings(
                ctx,
                &self.published,
                &oids,
                "reset.dropsPublished",
                "The reset drops commits that were already pushed; others may have them.",
            )
            .await
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a ResetParams,
    ) -> BoxFuture<'a, Result<ResetResult>> {
        Box::pin(async move {
            let (_, head) = born_head(ctx).await?;
            let target = resolve_commit(ctx, &p.target).await?;
            ctx.engine
                .reset
                .reset(
                    ctx.info(),
                    &ResetOptions {
                        target: rev_of(&target)?,
                        mode: reset_mode(p.mode),
                        paths: Vec::new(),
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(ResetResult {
                from: head.into_string(),
                to: target.into_string(),
            })
        })
    }

    // Redo is the pipeline's: soft/mixed restore the recorded state, hard/keep run again.
    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a ResetParams,
        snap: &'a RepoSnapshot,
        r: &'a ResetResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(undo_head_move(ctx, snap, &r.to, changes_worktree(p.mode)))
    }
}

fn revert_options(p: &RevertParams) -> Result<RevertOptions> {
    Ok(RevertOptions {
        oids: p
            .oids
            .iter()
            .map(|o| must(Oid::parse(o)))
            .collect::<Result<_>>()?,
        no_commit: p.no_commit,
        mainline: p.mainline,
    })
}

/// `revert` (F-063): one commit or several; merges need `mainline`. Undo puts HEAD back and
/// restores index and worktree; redo reverts again and keeps the original revert commits.
pub(crate) struct RevertHandler;

impl CommandHandler for RevertHandler {
    type Params = RevertParams;
    type Output = RevertResult;

    local_meta!("revert");

    fn validate(&self, p: &RevertParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.check(
            !p.oids.is_empty() && p.oids.len() <= 10_000,
            "oids",
            "1 to 10000 commits",
        );
        for (n, o) in p.oids.iter().enumerate() {
            i.oid(o, &format!("oids.{n}"));
        }
        if let Some(m) = p.mainline {
            i.check(
                (1..=64).contains(&m),
                "mainline",
                "a parent number from 1 to 64",
            );
        }
        i.into_vec()
    }

    fn describe(&self, p: &RevertParams) -> Message {
        match p.oids.as_slice() {
            [one] => Message::new("local.revert.describe", format!("Revert {}", short(one)))
                .with_param("oid", one.as_str()),
            _ => Message::new(
                "local.revert.describeMany",
                format!("Revert {} commits", p.oids.len()),
            )
            .with_param("count", p.oids.len()),
        }
    }

    fn touches(&self, _p: &RevertParams) -> Vec<ChangeArea> {
        vec![
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Index,
            ChangeArea::Worktree,
            ChangeArea::OpState,
        ]
    }

    fn refs_touched(&self, _p: &RevertParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &RevertParams) -> Option<Vec<Pathspec>> {
        Some(vec![Pathspec::new(".")])
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a RevertParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            born_head(ctx).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RevertParams,
    ) -> BoxFuture<'a, Result<RevertResult>> {
        Box::pin(async move {
            ctx.engine
                .revert
                .revert(ctx.info(), &revert_options(p)?, &ctx.call_options())
                .await?;
            let (_, head) = born_head(ctx).await?;
            Ok(RevertResult {
                head: head.into_string(),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a RevertParams,
        snap: &'a RepoSnapshot,
        r: &'a RevertResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(undo_head_move(ctx, snap, &r.head, true))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RevertParams,
        snap: &'a RepoSnapshot,
        r: &'a RevertResult,
    ) -> BoxFuture<'a, Result<RevertResult>> {
        Box::pin(async move {
            expect_snapshot_head(ctx, snap).await?;
            ctx.engine
                .revert
                .revert(ctx.info(), &revert_options(p)?, &ctx.call_options())
                .await?;
            if p.no_commit {
                return Ok(r.clone());
            }
            let (now, now_oid) = born_head(ctx).await?;
            if now_oid.as_str() == r.head {
                return Ok(r.clone());
            }
            // Same parent and changes, other timestamps: keep the commit the journal recorded.
            let recorded = must(Oid::parse(&r.head))?;
            move_head_commit(ctx, &now, &now_oid, &recorded, "gitaverse: redo revert").await?;
            Ok(r.clone())
        })
    }
}
