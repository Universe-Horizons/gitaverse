//! Undo and redo of the rewrite commands (implementation-plan §5, "0.4 rewrite": journal +
//! `ORIG_HEAD` + abort-if-in-progress). Port of `rewrite/internal/undo.ts`. The rules, per
//! recorded [`RewriteOutcome`]:
//!
//! - **Finished in the command** (`completed`, `merged`, `fastForward`, `upToDate`): HEAD must
//!   still be exactly where the command left it and every other ref it moved must still hold
//!   the value it set (compare-and-swap; `UndoConflict` otherwise, nothing changes). The branch
//!   HEAD is on goes back with `reset --keep` (uncommitted work is kept; a conflicting local
//!   change refuses with `WouldOverwrite`), the other refs with compare-and-swap updates, then
//!   HEAD is checked out where it was (a range rebase switches branches) and a staged index of
//!   the time before is read back.
//! - **Only staged** (squash merge, cherry-pick without commit, also when they stopped on
//!   conflicts): see [`restore_staged`].
//! - **Stopped part-way** (conflicts, `edit`, ...), the operation no longer in progress:
//!   - HEAD is back where it was before (the operation was aborted): nothing to do;
//!   - otherwise the operation was concluded later (continue, or a commit): HEAD must be on the
//!     branch the operation moves and there must be evidence it is that conclusion
//!     ([`Evidence`]). Then the branch goes back as above.
//!
//!   While the operation is still in progress the pipeline refuses undo
//!   (`OperationInProgress`); `RewriteUndoService` aborts it first.
//! - **Redo** of a finished command moves back to the recorded result (HEAD must be at the
//!   state before, other refs at their old values); a stopped one cannot be redone
//!   (`PreconditionFailed`, run it again instead).

use gitaverse_app_commands::CommandContext;
use gitaverse_domain::{HeadKind, HeadState, Oid, RefName, Revspec, StatusCode, UntrackedMode};
use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::{
    CheckoutOptions, CheckoutTarget, CleanOptions, PathSides, Pathspec, ReadTreeOptions, ResetMode,
    ResetOptions, StatusOptions, WriteTreeOptions,
};

use super::history::range_commits;
use super::refs::{Direction, apply_ref_changes, local_refs, stored_oid, stored_ref};
use super::support::{read_head, rev, rewrite_error, undo_conflict};
use crate::types::{RewriteHead, RewriteOutcome, RewriteRefChange, RewriteStatus};

/// Evidence that a stopped operation was concluded (TS `ConclusionEvidence` functions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Evidence {
    /// A concluded merge: HEAD is a merge whose first parent is the old tip (TS
    /// `mergeConcluded`).
    Merge,
    /// `ORIG_HEAD` is still the old tip: the stopped rebase was continued to its end (TS
    /// `rebaseConcluded`).
    Rebase,
    /// A stopped `--update-refs` rebase continued later: git moved the stacked branches only
    /// when it finished, after the result was recorded, so their old values are unknown; the
    /// undo is refused (TS `updateRefsNotUndoable`).
    UpdateRefsNotUndoable,
    /// A stopped cherry-pick continued to its end: the old tip is an ancestor of HEAD, at most
    /// `picked` commits back (TS `cherryPickConcluded`).
    CherryPick {
        /// The number of commits asked for.
        picked: u32,
    },
    /// Fast-forwards and squash merges never stop part-way (TS `neverConcluded`).
    Never,
}

async fn concluded(
    ctx: &CommandContext,
    head_oid: &Oid,
    r: &RewriteOutcome,
    evidence: Evidence,
) -> Result<bool> {
    let opts = ctx.call_options();
    match evidence {
        Evidence::Merge => {
            let c = ctx.engine.log.commit(ctx.info(), head_oid, &opts).await?;
            Ok(c.parents.len() >= 2
                && c.parents.first().map(Oid::as_str) == Some(r.target.before.as_str()))
        }
        Evidence::Rebase => {
            let orig = ctx
                .engine
                .log
                .rev_parse(ctx.info(), &rev("ORIG_HEAD")?, &opts)
                .await;
            match orig {
                Ok(o) => Ok(o.as_str() == r.target.before),
                Err(e) if e.code() == ErrorCode::UnknownRevision => Ok(false),
                Err(e) => Err(e),
            }
        }
        Evidence::UpdateRefsNotUndoable => Err(rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.undo.updateRefsContinued",
            "A rebase with update-refs that was continued after a stop cannot be undone here.",
        )),
        Evidence::CherryPick { picked } => {
            let ancestor = ctx
                .engine
                .log
                .is_ancestor(
                    ctx.info(),
                    &rev(&r.target.before)?,
                    &Revspec::from(head_oid.clone()),
                    &opts,
                )
                .await?;
            if !ancestor {
                return Ok(false);
            }
            let range = range_commits(
                &*ctx.engine.log,
                ctx.info(),
                &rev(&format!("{}..{}", r.target.before, head_oid))?,
                usize::try_from(picked).unwrap_or(usize::MAX),
                &opts,
            )
            .await?;
            Ok(!range.truncated)
        }
        Evidence::Never => Ok(false),
    }
}

fn invalid_record(what: &str) -> gitaverse_kernel::AppError {
    rewrite_error(
        ErrorCode::PreconditionFailed,
        "rewrite.undo.invalidRecord",
        "The recorded state is incomplete.",
    )
    .with_detail("what", what)
}

/// Which side of each change [`expect_refs`] checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

/// `UndoConflict` unless every ref of `changes` holds its `side` value now.
async fn expect_refs(ctx: &CommandContext, changes: &[RewriteRefChange], side: Side) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let current = local_refs(ctx).await?;
    for c in changes {
        let want = match side {
            Side::Before => c.before.as_ref(),
            Side::After => c.after.as_ref(),
        };
        let have = current.get(&c.ref_name);
        if have != want {
            return Err(undo_conflict("ref")
                .with_detail("ref", c.ref_name.as_str())
                .with_detail("expected", want.map_or("-", String::as_str))
                .with_detail("actual", have.map_or("-", String::as_str)));
        }
    }
    Ok(())
}

/// True when HEAD is on `ref_name` (`None`: detached).
pub(crate) fn on_ref(h: &HeadState, ref_name: Option<&str>) -> bool {
    match ref_name {
        None => h.kind == HeadKind::Detached,
        Some(r) => {
            h.kind == HeadKind::Branch && h.ref_name.as_ref().map(RefName::as_str) == Some(r)
        }
    }
}

/// True when HEAD is exactly the record.
pub(crate) fn is_at(h: &HeadState, rec: &RewriteHead) -> bool {
    on_ref(h, rec.ref_name.as_deref()) && h.oid.as_ref().map(Oid::as_str) == rec.oid.as_deref()
}

/// `git reset --keep <oid>`: moves HEAD's branch (or detached HEAD), keeping local changes.
async fn reset_keep(ctx: &CommandContext, oid: &str) -> Result<()> {
    let target = Revspec::parse(oid)?;
    ctx.engine
        .reset
        .reset(
            ctx.info(),
            &ResetOptions {
                target,
                mode: ResetMode::Keep,
                paths: Vec::new(),
            },
            &ctx.call_options(),
        )
        .await
}

/// Best-effort rollback of a [`reset_keep`] to `from` after a later step failed.
async fn reset_back(ctx: &CommandContext, from: Option<&str>, redo: bool) {
    let Some(from) = from else { return };
    if let Err(e) = reset_keep(ctx, from).await {
        if redo {
            tracing::warn!(code = e.code().as_str(), "redo: HEAD could not be put back");
        } else {
            tracing::warn!(code = e.code().as_str(), "undo: HEAD could not be put back");
        }
    }
}

/// Checks HEAD out at the record: its branch, or detached at its commit.
pub(crate) async fn checkout_record(ctx: &CommandContext, rec: &RewriteHead) -> Result<()> {
    let h = read_head(ctx).await?;
    if is_at(&h, rec) {
        return Ok(());
    }
    let opts = ctx.call_options();
    if let Some(r) = &rec.ref_name {
        let Some(name) = stored_ref(r) else {
            return Err(invalid_record("head.ref"));
        };
        ctx.engine
            .branch
            .checkout(
                ctx.info(),
                &CheckoutOptions::new(CheckoutTarget::Ref(name)),
                &opts,
            )
            .await?;
        return Ok(());
    }
    let oid = stored_oid(rec.oid.as_deref(), "head.oid")?;
    ctx.engine
        .branch
        .checkout(
            ctx.info(),
            &CheckoutOptions {
                detach: true,
                ..CheckoutOptions::new(CheckoutTarget::Rev(Revspec::from(oid)))
            },
            &opts,
        )
        .await?;
    Ok(())
}

/// Reads back a staged index of the time before (an index tree that differs from its HEAD's).
async fn restore_staged_index(ctx: &CommandContext, r: &RewriteOutcome) -> Result<()> {
    let (Some(tree), Some(oid)) = (
        r.index_before.as_deref(),
        r.pre.oid.as_deref().and_then(|o| Oid::parse(o).ok()),
    ) else {
        return Ok(());
    };
    let opts = ctx.call_options();
    let commit = ctx.engine.log.commit(ctx.info(), &oid, &opts).await?;
    if commit.tree.as_str() == tree {
        return Ok(());
    }
    let treeish = Revspec::parse(tree)?;
    ctx.engine
        .ref_update
        .read_tree(ctx.info(), &treeish, &ReadTreeOptions::default(), &opts)
        .await
}

/// Moves the operation's target back and puts HEAD where it was.
async fn move_back(
    ctx: &CommandContext,
    r: &RewriteOutcome,
    head: &HeadState,
    others: &[RewriteRefChange],
) -> Result<()> {
    let target = r.target.ref_name.as_deref();
    let head_oid = head.oid.as_ref().map(|o| o.as_str().to_owned());
    if let Some(t) = target
        && r.pre.ref_name.as_deref() != Some(t)
        && on_ref(head, Some(t))
    {
        // HEAD leaves the target branch (a range rebase checked it out): check out where HEAD
        // was first, so a refused checkout changes nothing, then move the target as a plain
        // ref.
        checkout_record(ctx, &r.pre).await?;
        let mut changes = vec![RewriteRefChange {
            ref_name: t.to_owned(),
            before: Some(r.target.before.clone()),
            after: head_oid.clone(),
        }];
        changes.extend_from_slice(others);
        if let Err(e) = apply_ref_changes(ctx, &changes, Direction::Undo, "gitaverse: undo").await {
            let back = RewriteHead {
                ref_name: Some(t.to_owned()),
                oid: head_oid,
            };
            if let Err(again) = checkout_record(ctx, &back).await {
                tracing::warn!(
                    code = again.code().as_str(),
                    "undo: HEAD could not be put back"
                );
            }
            return Err(e);
        }
        return restore_staged_index(ctx, r).await;
    }
    let mut reset_from: Option<String> = None;
    if on_ref(head, target)
        && let Some(oid) = &head_oid
        && *oid != r.target.before
    {
        reset_keep(ctx, &r.target.before).await?;
        reset_from = Some(oid.clone());
    }
    if let Err(e) = apply_ref_changes(ctx, others, Direction::Undo, "gitaverse: undo").await {
        // The other refs were checked beforehand; a failure here (a race, an I/O error) must
        // not leave HEAD's branch moved back alone.
        reset_back(ctx, reset_from.as_deref(), false).await;
        return Err(e);
    }
    checkout_record(ctx, &r.pre).await?;
    restore_staged_index(ctx, r).await
}

/// Undo of a command that only staged (squash merge, cherry-pick without commit): HEAD must not
/// have moved and the index must still be what the command left (when it had no unmerged
/// paths). The staged or conflicted paths go back to the snapshot's index and their files with
/// them (files the command added are deleted, changed ones restored). Refuses
/// (`UndoConflict`) when such a file was edited afterwards (its worktree differs from the index
/// and it is not conflicted).
pub(crate) async fn restore_staged(ctx: &CommandContext, r: &RewriteOutcome) -> Result<()> {
    let repo = ctx.info();
    let opts = ctx.call_options();
    let h = read_head(ctx).await?;
    if !is_at(&h, &r.pre) {
        return Err(undo_conflict("head")
            .with_detail("expected", r.pre.oid.as_deref().unwrap_or("-"))
            .with_detail("actual", h.oid.as_ref().map_or("-", Oid::as_str)));
    }
    if let Some(recorded) = r.staged.as_ref().and_then(|s| s.index.as_deref()) {
        let now = ctx
            .engine
            .ref_update
            .write_tree(repo, &WriteTreeOptions::default(), &opts)
            .await;
        if now.map_or(true, |t| t.as_str() != recorded) {
            return Err(undo_conflict("index"));
        }
    }
    let st = ctx
        .engine
        .status
        .status(
            repo,
            &StatusOptions {
                untracked: UntrackedMode::No,
                ignored: false,
                paths: Vec::new(),
            },
            &opts,
        )
        .await?;
    let touched: Vec<_> = st
        .entries
        .iter()
        .filter(|e| e.conflict.is_some() || e.index != StatusCode::Unmodified)
        .collect();
    if touched.is_empty() {
        return Ok(());
    }
    if let Some(edited) = touched.iter().find(|e| {
        e.conflict.is_none() && e.worktree != StatusCode::Unmodified && e.modes.worktree != "160000"
    }) {
        return Err(undo_conflict("worktree").with_detail("path", edited.path.as_str()));
    }
    let mut paths: Vec<Pathspec> = Vec::new();
    for e in &touched {
        paths.push(Pathspec::new(e.path.as_str()));
        if let Some(orig) = &e.orig_path {
            paths.push(Pathspec::new(orig.as_str()));
        }
    }
    let tree = r.index_before.as_deref().unwrap_or("HEAD");
    let treeish = Revspec::parse(tree)?;
    ctx.engine
        .ref_update
        .read_tree(
            repo,
            &treeish,
            &ReadTreeOptions {
                reset: true,
                index_file: None,
            },
            &opts,
        )
        .await?;
    let after = ctx
        .engine
        .status
        .status(
            repo,
            &StatusOptions {
                untracked: UntrackedMode::All,
                ignored: false,
                paths,
            },
            &opts,
        )
        .await?;
    let mut restore: Vec<Pathspec> = Vec::new();
    let mut remove: Vec<Pathspec> = Vec::new();
    for e in &after.entries {
        if e.modes.worktree == "160000" || e.modes.index == "160000" {
            continue;
        }
        if e.index == StatusCode::Untracked {
            remove.push(Pathspec::new(e.path.as_str()));
        } else if e.index != StatusCode::Ignored && e.worktree != StatusCode::Unmodified {
            restore.push(Pathspec::new(e.path.as_str()));
        }
    }
    if !restore.is_empty() {
        ctx.engine
            .working_tree
            .discard(
                repo,
                &restore,
                &PathSides {
                    staged: false,
                    worktree: true,
                },
                &opts,
            )
            .await?;
    }
    if !remove.is_empty() {
        ctx.engine
            .working_tree
            .clean(
                repo,
                Some(&remove),
                &CleanOptions {
                    directories: false,
                    ignored: false,
                    dry_run: false,
                },
                &opts,
            )
            .await?;
    }
    Ok(())
}

/// The refs a command moved besides the one `reset --keep` moves (HEAD's branch, when HEAD
/// ends on the target); `same_target` tells whether HEAD ends on the target.
fn others_of(r: &RewriteOutcome) -> (bool, Vec<RewriteRefChange>) {
    let same_target = r.post.ref_name == r.target.ref_name;
    let others = r
        .refs
        .iter()
        .filter(|c| !(same_target && r.target.ref_name.as_deref() == Some(c.ref_name.as_str())))
        .cloned()
        .collect();
    (same_target, others)
}

/// Undo of a command that moves HEAD's branch (see the module comment).
pub(crate) async fn undo_outcome(
    ctx: &CommandContext,
    r: &RewriteOutcome,
    evidence: Evidence,
) -> Result<()> {
    let head = read_head(ctx).await?;
    if r.staged.is_some() {
        return restore_staged(ctx, r).await;
    }
    if r.status == RewriteStatus::Stopped {
        // Aborted (or concluded and that conclusion undone): nothing of the operation is left
        // in the refs; staged leftovers are not touched, as they may be the user's work by now.
        if is_at(&head, &r.pre) {
            return Ok(());
        }
        let target = r.target.ref_name.as_deref();
        let Some(head_oid) = head.oid.clone().filter(|_| on_ref(&head, target)) else {
            return Err(undo_conflict("head")
                .with_detail("expected", target.unwrap_or("HEAD"))
                .with_detail(
                    "actual",
                    head.ref_name.as_ref().map_or("HEAD", |r| r.as_str()),
                ));
        };
        if !concluded(ctx, &head_oid, r, evidence).await? {
            return Err(undo_conflict("head").with_detail("reason", "notConcluded"));
        }
        return move_back(ctx, r, &head, &[]).await;
    }
    if !is_at(&head, &r.post) {
        return Err(undo_conflict("head")
            .with_detail("expected", r.post.oid.as_deref().unwrap_or("-"))
            .with_detail("actual", head.oid.as_ref().map_or("-", Oid::as_str)));
    }
    let (_, others) = others_of(r);
    // Check the other refs before anything moves, so a mismatch changes nothing.
    expect_refs(ctx, &others, Side::After).await?;
    move_back(ctx, r, &head, &others).await
}

/// Redo of a command that finished (see the module comment).
pub(crate) async fn redo_outcome(ctx: &CommandContext, r: &RewriteOutcome) -> Result<()> {
    if r.status == RewriteStatus::Stopped {
        return Err(rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.redo.stopped",
            "An operation that stopped part-way cannot be redone; run it again.",
        ));
    }
    let h = read_head(ctx).await?;
    if !is_at(&h, &r.pre) {
        return Err(undo_conflict("head")
            .with_detail("expected", r.pre.oid.as_deref().unwrap_or("-"))
            .with_detail("actual", h.oid.as_ref().map_or("-", Oid::as_str)));
    }
    let (same_target, others) = others_of(r);
    expect_refs(ctx, &others, Side::Before).await?;
    if let Some(t) = r.target.ref_name.as_deref()
        && r.pre.ref_name.as_deref() != Some(t)
        && r.post.ref_name.as_deref() == Some(t)
    {
        // HEAD ends on the target branch (a range rebase): move it as a plain ref while it is
        // not checked out, then check it out; a refused checkout moves the refs back.
        let mut changes = vec![RewriteRefChange {
            ref_name: t.to_owned(),
            before: Some(r.target.before.clone()),
            after: r.post.oid.clone(),
        }];
        changes.extend(others);
        apply_ref_changes(ctx, &changes, Direction::Redo, "gitaverse: redo").await?;
        if let Err(e) = checkout_record(ctx, &r.post).await {
            if let Err(back) =
                apply_ref_changes(ctx, &changes, Direction::Undo, "gitaverse: redo").await
            {
                tracing::warn!(
                    code = back.code().as_str(),
                    "redo: refs could not be put back"
                );
            }
            return Err(e);
        }
        return Ok(());
    }
    let mut reset_from: Option<String> = None;
    if same_target
        && let Some(post) = &r.post.oid
        && *post != r.target.before
    {
        reset_keep(ctx, post).await?;
        reset_from = h.oid.as_ref().map(|o| o.as_str().to_owned());
    }
    if let Err(e) = apply_ref_changes(ctx, &others, Direction::Redo, "gitaverse: redo").await {
        reset_back(ctx, reset_from.as_deref(), true).await;
        return Err(e);
    }
    checkout_record(ctx, &r.post).await
}
