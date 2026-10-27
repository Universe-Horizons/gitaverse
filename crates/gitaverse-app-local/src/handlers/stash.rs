//! Stash commands (F-058, F-059, F-060): push (partial, keep-index, staged, untracked), apply,
//! pop, drop (bulk), apply single paths and rename. Undo keeps stash entries' object ids and
//! positions: the list is rewritten (`drop` + `store`), never re-created from new commits. Port
//! of `local/handlers/stash.ts`.

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_app_commands::{
    AnyCommandHandler, CommandContext, CommandHandler, ParamIssue, RefsTouched, RepoSnapshot,
    Warning,
};
use gitaverse_domain::{
    ChangeArea, DiffOptions, RepoRelativePath, Revspec, StashRef, StatusCode, UntrackedMode,
};
use gitaverse_kernel::{BoxFuture, CancellationToken, ErrorCode, Message, Result};
use gitaverse_ports::{
    DiffSpec, PathSides, Pathspec, StashApplyOptions, StashApplyPathsOptions, StashPushOptions,
    StatusOptions,
};

use crate::handlers::staging::undo_in_place;
use crate::support::{
    Issues, js_trim, local_error, must, path_list, stash_at, stash_list, undo_conflict,
};
use crate::types::{
    StashApplyParams, StashApplyPathsParams, StashApplyResult, StashDropParams, StashDropResult,
    StashEntryRecord, StashPushParams, StashPushResult, StashRenameParams, StashRenameResult,
};
use crate::undo::{StashSlot, rewrite_stash_list};

fn record(s: &StashRef) -> StashEntryRecord {
    StashEntryRecord {
        index: s.index,
        oid: s.oid.as_str().to_owned(),
        message: s.message.clone(),
    }
}

fn slot(s: &StashEntryRecord) -> StashSlot {
    StashSlot {
        oid: s.oid.clone(),
        message: s.message.clone(),
    }
}

fn slots(list: &[StashRef]) -> Vec<StashSlot> {
    list.iter()
        .map(|s| StashSlot {
            oid: s.oid.as_str().to_owned(),
            message: s.message.clone(),
        })
        .collect()
}

const MAX_INDEX: u32 = 1_000_000;

fn check_index(i: &mut Issues, index: u32, path: &str) {
    i.check(index <= MAX_INDEX, path, "at most 1000000");
}

fn push_options(p: &StashPushParams) -> StashPushOptions {
    StashPushOptions {
        message: p.message.clone(),
        paths: p.paths.as_deref().map(path_list).unwrap_or_default(),
        include_untracked: p.include_untracked,
        keep_index: p.keep_index,
        staged: p.staged,
    }
}

fn no_entry() -> Vec<Pathspec> {
    vec![Pathspec::new(".")]
}

/// The paths the kept index of `entry` changed (renames: both sides), with the entry's base and
/// index commits, after checking each one is still exactly as `stash push --keep-index` left
/// it: no unstaged or untracked change (status) and worktree content equal to the entry's index
/// commit. `None` when the kept index changed nothing.
///
/// # Errors
///
/// `UndoConflict` (`what: worktree`, `details.path`) when a kept path changed since the push;
/// engine errors.
async fn kept_index_paths(
    ctx: &CommandContext,
    entry: &StashRef,
) -> Result<Option<(Revspec, Vec<Pathspec>, Revspec)>> {
    let repo = ctx.info();
    let o = ctx.call_options();
    let base = must(Revspec::parse(entry.base_oid.as_str()))?;
    let index = must(Revspec::parse(entry.index_oid.as_str()))?;
    let changed = ctx
        .engine
        .diff
        .summary(
            repo,
            &DiffSpec::Range {
                from: base.clone(),
                to: index.clone(),
            },
            &DiffOptions::default(),
            &o,
        )
        .await?;
    let names: BTreeSet<String> = changed
        .files
        .iter()
        .flat_map(|f| {
            std::iter::once(f.path.as_str().to_owned())
                .chain(f.orig_path.iter().map(|p| p.as_str().to_owned()))
        })
        .collect();
    if names.is_empty() {
        return Ok(None);
    }
    let paths: Vec<Pathspec> = names.iter().map(|n| Pathspec::new(n.as_str())).collect();
    let kept = |path: &str, orig: Option<&str>| {
        names.contains(path) || orig.is_some_and(|o| names.contains(o))
    };
    let changed_since = |path: &str| undo_conflict("worktree").with_detail("path", path);
    let st = ctx
        .engine
        .status
        .status(
            repo,
            &StatusOptions {
                untracked: UntrackedMode::All,
                ignored: false,
                paths: paths.clone(),
            },
            &o,
        )
        .await?;
    if let Some(e) = st.entries.iter().find(|e| {
        kept(
            e.path.as_str(),
            e.orig_path.as_ref().map(RepoRelativePath::as_str),
        ) && (e.index == StatusCode::Untracked
            || e.worktree != StatusCode::Unmodified
            || e.conflict.is_some())
    }) {
        return Err(changed_since(e.path.as_str()));
    }
    let vs_index = ctx
        .engine
        .diff
        .summary(
            repo,
            &DiffSpec::CommitVsWorktree {
                oid: entry.index_oid.clone(),
            },
            &DiffOptions::default(),
            &o,
        )
        .await?;
    if let Some(f) = vs_index.files.iter().find(|f| {
        kept(
            f.path.as_str(),
            f.orig_path.as_ref().map(RepoRelativePath::as_str),
        )
    }) {
        return Err(changed_since(f.path.as_str()));
    }
    Ok(Some((base, paths, index)))
}

/// Restores `paths` (index and worktree) from `source`.
async fn restore_paths(ctx: &CommandContext, source: &Revspec, paths: &[Pathspec]) -> Result<()> {
    ctx.engine
        .working_tree
        .restore(
            ctx.info(),
            source,
            paths,
            &PathSides {
                staged: true,
                worktree: true,
            },
            &ctx.call_options(),
        )
        .await
}

/// `stash.push`. Undo re-applies the entry (index included) and drops it.
pub(crate) struct StashPushHandler;

impl CommandHandler for StashPushHandler {
    type Params = StashPushParams;
    type Output = StashPushResult;

    local_meta!("stash.push");

    fn validate(&self, p: &StashPushParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        if let Some(m) = &p.message {
            i.short_text(m, "message");
        }
        if let Some(paths) = &p.paths {
            i.rel_paths(paths, 1, usize::MAX, "paths");
        }
        i.check(
            !(p.staged && (p.keep_index || p.include_untracked)),
            "",
            "staged excludes keepIndex and includeUntracked",
        );
        i.into_vec()
    }

    fn describe(&self, p: &StashPushParams) -> Message {
        match &p.message {
            None => Message::new("local.stash.push.describe", "Stash changes"),
            Some(m) => Message::new(
                "local.stash.push.describeNamed",
                format!("Stash changes: {m}"),
            )
            .with_param("message", m.as_str()),
        }
    }

    fn touches(&self, _p: &StashPushParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Stash, ChangeArea::Index, ChangeArea::Worktree]
    }

    fn refs_touched(&self, _p: &StashPushParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StashPushParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashPushParams,
    ) -> BoxFuture<'a, Result<StashPushResult>> {
        Box::pin(async move {
            let r = ctx
                .engine
                .stash
                .push(ctx.info(), &push_options(p), &ctx.call_options())
                .await?;
            Ok(match r {
                None => StashPushResult {
                    oid: None,
                    message: None,
                },
                Some(s) => StashPushResult {
                    oid: Some(s.oid.as_str().to_owned()),
                    message: Some(s.message),
                },
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashPushParams,
        _snap: &'a RepoSnapshot,
        r: &'a StashPushResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let Some(oid) = &r.oid else {
                return Ok(());
            };
            let repo = ctx.info();
            let o = ctx.call_options();
            let top = stash_list(ctx).await?;
            let Some(entry) = top.first().filter(|e| e.oid.as_str() == oid) else {
                return Err(undo_conflict("stash").with_detail("expected", oid.as_str()));
            };
            // With `keep_index` the kept index is part of the entry: those paths go back to
            // the base so `apply --index` fits. They must still be exactly as the push left
            // them (index = worktree = the entry's index), or the reset would overwrite a later
            // edit that nothing backed up; and they are put back if `apply` then fails, so a
            // refusal changes nothing (PARITY.md, a fix shared with TS).
            let kept = if p.keep_index {
                kept_index_paths(ctx, entry).await?
            } else {
                None
            };
            if let Some((base, paths, _)) = &kept {
                restore_paths(ctx, base, paths).await?;
            }
            let applied = ctx
                .engine
                .stash
                .apply(
                    repo,
                    0,
                    &StashApplyOptions {
                        reinstate_index: true,
                    },
                    &o,
                )
                .await;
            if let Err(e) = applied {
                if let Some((_, paths, index)) = &kept {
                    restore_paths(ctx, index, paths).await?;
                }
                // TS maps only `Conflict`; local changes made since (which git refuses to
                // overwrite) are the same refusal (PARITY.md, found by the undo model test).
                return Err(
                    if matches!(e.code(), ErrorCode::Conflict | ErrorCode::WouldOverwrite) {
                        undo_conflict("worktree")
                    } else {
                        e
                    },
                );
            }
            gitaverse_ports::StashPort::drop(&*ctx.engine.stash, repo, 0, &o).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashPushParams,
        _snap: &'a RepoSnapshot,
        r: &'a StashPushResult,
    ) -> BoxFuture<'a, Result<StashPushResult>> {
        Box::pin(async move {
            let Some(oid) = &r.oid else {
                return Ok(r.clone());
            };
            let listed = stash_list(ctx).await?;
            if listed.iter().any(|s| s.oid.as_str() == oid) {
                return Err(undo_conflict("stash").with_detail("present", oid.as_str()));
            }
            let again = ctx
                .engine
                .stash
                .push(ctx.info(), &push_options(p), &ctx.call_options())
                .await?;
            let Some(again) = again else {
                return Err(undo_conflict("worktree"));
            };
            // Same changes, new commit (timestamps): put the original entry back in its place.
            let now = stash_list(ctx).await?;
            let mut desired = slots(&now);
            let original = StashSlot {
                oid: oid.clone(),
                message: r.message.clone().unwrap_or(again.message),
            };
            if let Some(first) = desired.first_mut() {
                *first = original;
            } else {
                desired.push(original);
            }
            rewrite_stash_list(ctx, &desired).await?;
            Ok(r.clone())
        })
    }
}

/// `stash.apply`. Undo restores index and worktree from the snapshot and backup.
pub(crate) struct StashApplyHandler;

impl CommandHandler for StashApplyHandler {
    type Params = StashApplyParams;
    type Output = StashApplyResult;

    local_meta!("stash.apply");

    fn validate(&self, p: &StashApplyParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        check_index(&mut i, p.index, "index");
        i.into_vec()
    }

    fn describe(&self, p: &StashApplyParams) -> Message {
        Message::new(
            "local.stash.apply.describe",
            format!("Apply stash@{{{}}}", p.index),
        )
        .with_param("index", p.index)
    }

    fn touches(&self, _p: &StashApplyParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Index, ChangeArea::Worktree]
    }

    fn refs_touched(&self, _p: &StashApplyParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StashApplyParams) -> Option<Vec<Pathspec>> {
        Some(no_entry())
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            stash_at(ctx, p.index).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyParams,
    ) -> BoxFuture<'a, Result<StashApplyResult>> {
        Box::pin(async move {
            let entry = stash_at(ctx, p.index).await?;
            ctx.engine
                .stash
                .apply(
                    ctx.info(),
                    p.index,
                    &StashApplyOptions {
                        reinstate_index: p.reinstate_index,
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(StashApplyResult {
                entry: record(&entry),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a StashApplyParams,
        snap: &'a RepoSnapshot,
        _r: &'a StashApplyResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { undo_in_place(ctx, snap, &no_entry()).await })
    }
}

/// Inserts `entry` at its recorded position (or at the end of a shorter list).
fn insert_at(desired: &mut Vec<StashSlot>, entry: &StashEntryRecord) {
    let at = usize::try_from(entry.index)
        .unwrap_or(usize::MAX)
        .min(desired.len());
    desired.insert(at, slot(entry));
}

/// `stash.pop`. Undo restores index and worktree and puts the entry back at its position.
pub(crate) struct StashPopHandler;

impl CommandHandler for StashPopHandler {
    type Params = StashApplyParams;
    type Output = StashApplyResult;

    local_meta!("stash.pop");

    fn validate(&self, p: &StashApplyParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        check_index(&mut i, p.index, "index");
        i.into_vec()
    }

    fn describe(&self, p: &StashApplyParams) -> Message {
        Message::new(
            "local.stash.pop.describe",
            format!("Pop stash@{{{}}}", p.index),
        )
        .with_param("index", p.index)
    }

    fn touches(&self, _p: &StashApplyParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Stash, ChangeArea::Index, ChangeArea::Worktree]
    }

    fn refs_touched(&self, _p: &StashApplyParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StashApplyParams) -> Option<Vec<Pathspec>> {
        Some(no_entry())
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            stash_at(ctx, p.index).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyParams,
    ) -> BoxFuture<'a, Result<StashApplyResult>> {
        Box::pin(async move {
            let entry = stash_at(ctx, p.index).await?;
            ctx.engine
                .stash
                .pop(
                    ctx.info(),
                    p.index,
                    &StashApplyOptions {
                        reinstate_index: p.reinstate_index,
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(StashApplyResult {
                entry: record(&entry),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a StashApplyParams,
        snap: &'a RepoSnapshot,
        r: &'a StashApplyResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let listed = stash_list(ctx).await?;
            if listed.iter().any(|s| s.oid.as_str() == r.entry.oid) {
                return Err(undo_conflict("stash").with_detail("present", r.entry.oid.as_str()));
            }
            undo_in_place(ctx, snap, &no_entry()).await?;
            let mut desired = slots(&listed);
            insert_at(&mut desired, &r.entry);
            rewrite_stash_list(ctx, &desired).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyParams,
        _snap: &'a RepoSnapshot,
        r: &'a StashApplyResult,
    ) -> BoxFuture<'a, Result<StashApplyResult>> {
        Box::pin(async move {
            let listed = stash_list(ctx).await?;
            let Some(at) = listed.iter().find(|s| s.oid.as_str() == r.entry.oid) else {
                return Err(undo_conflict("stash").with_detail("missing", r.entry.oid.as_str()));
            };
            ctx.engine
                .stash
                .pop(
                    ctx.info(),
                    at.index,
                    &StashApplyOptions {
                        reinstate_index: p.reinstate_index,
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(r.clone())
        })
    }
}

fn stash_missing(index: u32) -> gitaverse_kernel::AppError {
    local_error(
        ErrorCode::NotFound,
        "local.stashMissing",
        "No such stash entry.",
    )
    .with_detail("index", index)
}

/// `stash.drop` of one or several entries (bulk). Undo stores them back at their positions.
pub(crate) struct StashDropHandler;

impl CommandHandler for StashDropHandler {
    type Params = StashDropParams;
    type Output = StashDropResult;

    local_meta!("stash.drop");

    fn validate(&self, p: &StashDropParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.check(
            !p.indices.is_empty() && p.indices.len() <= 10_000,
            "indices",
            "a list of a valid length",
        );
        for (n, index) in p.indices.iter().enumerate() {
            check_index(&mut i, *index, &format!("indices.{n}"));
        }
        i.into_vec()
    }

    fn describe(&self, p: &StashDropParams) -> Message {
        if let [one] = p.indices.as_slice() {
            Message::new(
                "local.stash.drop.describe",
                format!("Delete stash@{{{one}}}"),
            )
            .with_param("index", *one)
        } else {
            Message::new(
                "local.stash.drop.describeMany",
                format!("Delete {} stashes", p.indices.len()),
            )
            .with_param("count", p.indices.len())
        }
    }

    fn touches(&self, _p: &StashDropParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Stash]
    }

    fn refs_touched(&self, _p: &StashDropParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StashDropParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashDropParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let listed = stash_list(ctx).await?;
            if let Some(missing) = p
                .indices
                .iter()
                .find(|i| !listed.iter().any(|s| s.index == **i))
            {
                return Err(stash_missing(*missing));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashDropParams,
    ) -> BoxFuture<'a, Result<StashDropResult>> {
        Box::pin(async move {
            let listed = stash_list(ctx).await?;
            let wanted: BTreeSet<u32> = p.indices.iter().copied().collect();
            let mut dropped: Vec<StashEntryRecord> = Vec::new();
            for i in wanted.into_iter().rev() {
                let Some(entry) = listed.iter().find(|s| s.index == i) else {
                    return Err(stash_missing(i));
                };
                let r = gitaverse_ports::StashPort::drop(
                    &*ctx.engine.stash,
                    ctx.info(),
                    i,
                    &ctx.call_options(),
                )
                .await;
                if let Err(e) = r {
                    // A failed command is not journaled: store back what this run already
                    // dropped (without cancellation: the rollback must run to the end).
                    if !dropped.is_empty() {
                        let rollback = ctx.with_cancel(CancellationToken::new());
                        let _restored = rewrite_stash_list(&rollback, &slots(&listed)).await;
                    }
                    return Err(e);
                }
                dropped.push(record(entry));
            }
            dropped.reverse();
            Ok(StashDropResult { dropped })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a StashDropParams,
        _snap: &'a RepoSnapshot,
        r: &'a StashDropResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let listed = stash_list(ctx).await?;
            if let Some(present) = r
                .dropped
                .iter()
                .find(|d| listed.iter().any(|s| s.oid.as_str() == d.oid))
            {
                return Err(undo_conflict("stash").with_detail("present", present.oid.as_str()));
            }
            let mut desired = slots(&listed);
            for d in &r.dropped {
                insert_at(&mut desired, d);
            }
            rewrite_stash_list(ctx, &desired).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a StashDropParams,
        _snap: &'a RepoSnapshot,
        r: &'a StashDropResult,
    ) -> BoxFuture<'a, Result<StashDropResult>> {
        Box::pin(async move {
            let listed = stash_list(ctx).await?;
            let mut indices = Vec::new();
            for d in &r.dropped {
                let Some(at) = listed.iter().find(|s| s.oid.as_str() == d.oid) else {
                    return Err(undo_conflict("stash").with_detail("missing", d.oid.as_str()));
                };
                indices.push(at.index);
            }
            indices.sort_unstable_by(|a, b| b.cmp(a));
            for i in indices {
                gitaverse_ports::StashPort::drop(
                    &*ctx.engine.stash,
                    ctx.info(),
                    i,
                    &ctx.call_options(),
                )
                .await?;
            }
            Ok(r.clone())
        })
    }
}

/// `stash.applyPaths`: restores single files from an entry (F-060).
pub(crate) struct StashApplyPathsHandler;

impl CommandHandler for StashApplyPathsHandler {
    type Params = StashApplyPathsParams;
    type Output = StashApplyResult;

    local_meta!("stash.applyPaths");

    fn validate(&self, p: &StashApplyPathsParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        check_index(&mut i, p.index, "index");
        i.rel_paths(&p.paths, 1, usize::MAX, "paths");
        i.into_vec()
    }

    fn describe(&self, p: &StashApplyPathsParams) -> Message {
        Message::new(
            "local.stash.applyPaths.describe",
            format!("Apply {} file(s) from stash@{{{}}}", p.paths.len(), p.index),
        )
        .with_param("count", p.paths.len())
        .with_param("index", p.index)
    }

    fn touches(&self, p: &StashApplyPathsParams) -> Vec<ChangeArea> {
        if p.staged {
            vec![ChangeArea::Index, ChangeArea::Worktree]
        } else {
            vec![ChangeArea::Worktree]
        }
    }

    fn refs_touched(&self, _p: &StashApplyPathsParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, p: &StashApplyPathsParams) -> Option<Vec<Pathspec>> {
        Some(path_list(&p.paths))
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyPathsParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            stash_at(ctx, p.index).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyPathsParams,
    ) -> BoxFuture<'a, Result<StashApplyResult>> {
        Box::pin(async move {
            let entry = stash_at(ctx, p.index).await?;
            ctx.engine
                .stash
                .apply_paths(
                    ctx.info(),
                    p.index,
                    &path_list(&p.paths),
                    &StashApplyPathsOptions { staged: p.staged },
                    &ctx.call_options(),
                )
                .await?;
            Ok(StashApplyResult {
                entry: record(&entry),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashApplyPathsParams,
        snap: &'a RepoSnapshot,
        _r: &'a StashApplyResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { undo_in_place(ctx, snap, &path_list(&p.paths)).await })
    }
}

/// Replaces the entry `from` (at its position) by `to`.
async fn replace_entry(
    ctx: &CommandContext,
    from: &StashEntryRecord,
    to: &StashEntryRecord,
) -> Result<()> {
    let listed = stash_list(ctx).await?;
    let Some(at) = listed.iter().position(|s| s.oid.as_str() == from.oid) else {
        return Err(undo_conflict("stash").with_detail("missing", from.oid.as_str()));
    };
    let mut desired = slots(&listed);
    desired[at] = slot(to);
    rewrite_stash_list(ctx, &desired).await
}

/// `stash.rename`: changes an entry's message in place; undo puts the original entry back.
pub(crate) struct StashRenameHandler;

impl CommandHandler for StashRenameHandler {
    type Params = StashRenameParams;
    type Output = StashRenameResult;

    local_meta!("stash.rename");

    fn validate(&self, p: &StashRenameParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        check_index(&mut i, p.index, "index");
        if i.short_text(&p.message, "message") {
            i.check(!js_trim(&p.message).is_empty(), "message", "a message");
        }
        i.into_vec()
    }

    fn describe(&self, p: &StashRenameParams) -> Message {
        Message::new(
            "local.stash.rename.describe",
            format!("Rename stash@{{{}}}", p.index),
        )
        .with_param("index", p.index)
        .with_param("message", p.message.as_str())
    }

    fn touches(&self, _p: &StashRenameParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Stash]
    }

    fn refs_touched(&self, _p: &StashRenameParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StashRenameParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashRenameParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            stash_at(ctx, p.index).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StashRenameParams,
    ) -> BoxFuture<'a, Result<StashRenameResult>> {
        Box::pin(async move {
            let entry = stash_at(ctx, p.index).await?;
            let renamed = ctx
                .engine
                .stash
                .rename(ctx.info(), p.index, &p.message, &ctx.call_options())
                .await?;
            Ok(StashRenameResult {
                previous: record(&entry),
                renamed: record(&renamed),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a StashRenameParams,
        _snap: &'a RepoSnapshot,
        r: &'a StashRenameResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { replace_entry(ctx, &r.renamed, &r.previous).await })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a StashRenameParams,
        _snap: &'a RepoSnapshot,
        r: &'a StashRenameResult,
    ) -> BoxFuture<'a, Result<StashRenameResult>> {
        Box::pin(async move {
            replace_entry(ctx, &r.previous, &r.renamed).await?;
            Ok(r.clone())
        })
    }
}

/// The stash handlers.
pub(crate) fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(StashPushHandler),
        Arc::new(StashApplyHandler),
        Arc::new(StashPopHandler),
        Arc::new(StashDropHandler),
        Arc::new(StashApplyPathsHandler),
        Arc::new(StashRenameHandler),
    ]
}
