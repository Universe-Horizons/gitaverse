//! Worktree commands (F-066): add, remove (optionally deleting the branch), lock, unlock, prune.
//! Undo is the inverse command; a removed worktree comes back as a fresh checkout of the same
//! branch or commit (its files, untracked ones included, are not restored). Port of
//! `local/handlers/worktree.ts`.

use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CommandContext, CommandHandler, ParamIssue,
    RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, Oid, RefName, Worktree};
use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{
    BranchDeleteOptions, ExpectedOld, Pathspec, UpdatableRef, WorktreeAddOptions,
    WorktreeRemoveOptions,
};

use crate::support::{
    Issues, branch_ref, local_error, local_fail, must, repo_path, rev, undo_conflict,
};
use crate::types::{
    DeletedBranch, WorktreeAddParams, WorktreeAddResult, WorktreeLockInfo, WorktreeLockParams,
    WorktreeLockResult, WorktreePathParams, WorktreePruneParams, WorktreeRemoveParams,
    WorktreeRemoveResult,
};
use crate::undo::expect_ref;

/// Normalises a native path for comparison (separators, trailing slash, Windows case).
pub(crate) fn same_path(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        let slashed = s.replace('\\', "/");
        let slashed = slashed.trim_end_matches('/');
        let b = slashed.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/' {
            slashed.to_lowercase()
        } else {
            slashed.to_owned()
        }
    }
    norm(a) == norm(b)
}

async fn find_worktree(ctx: &CommandContext, path: &str) -> Result<Option<Worktree>> {
    let listed = ctx
        .engine
        .worktree
        .list(ctx.info(), &ctx.call_options())
        .await?;
    Ok(listed
        .into_iter()
        .find(|w| same_path(w.path.as_str(), path)))
}

async fn linked_worktree(ctx: &CommandContext, path: &str) -> Result<Worktree> {
    let Some(wt) = find_worktree(ctx, path).await? else {
        return Err(local_error(
            ErrorCode::NotFound,
            "local.worktree.missing",
            "No such worktree.",
        )
        .with_detail("path", path));
    };
    if wt.is_main {
        return Err(local_error(
            ErrorCode::PreconditionFailed,
            "local.worktree.main",
            "The main worktree cannot be changed this way.",
        )
        .with_detail("path", path));
    }
    Ok(wt)
}

fn worktree_conflict(path: &str) -> AppError {
    undo_conflict("worktree").with_detail("path", path)
}

fn ref_text(r: &RefName) -> String {
    r.as_str().to_owned()
}

/// `worktree.add`. Undo removes it (refusing when it has local changes) and a created branch.
pub(crate) struct WorktreeAddHandler;

impl CommandHandler for WorktreeAddHandler {
    type Params = WorktreeAddParams;
    type Output = WorktreeAddResult;

    local_meta!("worktree.add");

    fn validate(&self, p: &WorktreeAddParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.abs_path(&p.path, "path");
        if let Some(b) = &p.branch {
            i.ref_name(b, branch_ref, "branch");
        }
        if let Some(b) = &p.new_branch {
            i.ref_name(b, branch_ref, "newBranch");
        }
        if let Some(c) = &p.commitish {
            i.rev(c, "commitish");
        }
        i.check(
            !(p.branch.is_some() && (p.new_branch.is_some() || p.detach)),
            "",
            "branch excludes newBranch and detach",
        );
        i.into_vec()
    }

    fn describe(&self, p: &WorktreeAddParams) -> Message {
        Message::new(
            "local.worktree.add.describe",
            format!("Add worktree {}", p.path),
        )
        .with_param("path", p.path.as_str())
    }

    fn touches(&self, _p: &WorktreeAddParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, p: &WorktreeAddParams) -> RefsTouched {
        RefsTouched::Names(
            p.new_branch
                .as_deref()
                .and_then(|b| branch_ref(b).ok())
                .into_iter()
                .collect(),
        )
    }

    fn discards_worktree(&self, _p: &WorktreeAddParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeAddParams,
    ) -> BoxFuture<'a, Result<WorktreeAddResult>> {
        Box::pin(async move {
            let created = p
                .new_branch
                .as_deref()
                .map(|b| must(branch_ref(b)))
                .transpose()?;
            let wt = ctx
                .engine
                .worktree
                .add(
                    ctx.info(),
                    &WorktreeAddOptions {
                        branch: p
                            .branch
                            .as_deref()
                            .map(|b| must(branch_ref(b)))
                            .transpose()?,
                        new_branch: created.clone(),
                        commitish: p.commitish.as_deref().map(rev).transpose()?,
                        detach: p.detach,
                        force: p.force,
                        ..WorktreeAddOptions::new(repo_path(&p.path)?)
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(WorktreeAddResult {
                path: wt.path.as_str().to_owned(),
                head: wt.head.as_ref().map(|h| h.as_str().to_owned()),
                branch: wt.branch.as_ref().map(ref_text),
                created_branch: created.as_ref().map(ref_text),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a WorktreeAddParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeAddResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if find_worktree(ctx, &r.path).await?.is_none() {
                return Err(worktree_conflict(&r.path));
            }
            if let (Some(created), Some(head)) = (&r.created_branch, &r.head) {
                expect_ref(ctx, created, Some(head)).await?;
            }
            let removed = ctx
                .engine
                .worktree
                .remove(
                    ctx.info(),
                    &repo_path(&r.path)?,
                    &WorktreeRemoveOptions { force: false },
                    &ctx.call_options(),
                )
                .await;
            match removed {
                Err(e) if e.code() == ErrorCode::UnstagedChanges => {
                    return Err(undo_conflict("worktreeDirty").with_detail("path", r.path.as_str()));
                }
                other => other?,
            }
            let Some(created) = &r.created_branch else {
                return Ok(());
            };
            ctx.engine
                .branch
                .delete(
                    ctx.info(),
                    &BranchDeleteOptions {
                        name: must(RefName::parse(created))?,
                        force: true,
                    },
                    &ctx.call_options(),
                )
                .await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a WorktreeAddParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeAddResult,
    ) -> BoxFuture<'a, Result<WorktreeAddResult>> {
        Box::pin(async move {
            if let Some(created) = &r.created_branch {
                expect_ref(ctx, created, None).await?;
            }
            let mut add = WorktreeAddOptions::new(repo_path(&r.path)?);
            let head = r.head.as_deref().map(rev).transpose()?;
            if let Some(created) = &r.created_branch {
                add.new_branch = Some(must(RefName::parse(created))?);
                add.commitish = head;
            } else if let Some(branch) = &r.branch {
                add.branch = Some(must(RefName::parse(branch))?);
            } else {
                add.detach = true;
                add.commitish = head;
            }
            ctx.engine
                .worktree
                .add(ctx.info(), &add, &ctx.call_options())
                .await?;
            Ok(r.clone())
        })
    }
}

/// `worktree.remove`. Undo re-adds it (fresh checkout) and re-creates a deleted branch.
pub(crate) struct WorktreeRemoveHandler;

async fn unlock_and_remove(ctx: &CommandContext, wt: &Worktree, force: bool) -> Result<()> {
    if wt.locked.is_some() {
        ctx.engine
            .worktree
            .unlock(ctx.info(), &wt.path, &ctx.call_options())
            .await?;
    }
    ctx.engine
        .worktree
        .remove(
            ctx.info(),
            &wt.path,
            &WorktreeRemoveOptions { force },
            &ctx.call_options(),
        )
        .await
}

impl CommandHandler for WorktreeRemoveHandler {
    type Params = WorktreeRemoveParams;
    type Output = WorktreeRemoveResult;

    local_meta!("worktree.remove");

    fn validate(&self, p: &WorktreeRemoveParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.abs_path(&p.path, "path");
        i.into_vec()
    }

    fn describe(&self, p: &WorktreeRemoveParams) -> Message {
        Message::new(
            "local.worktree.remove.describe",
            format!("Remove worktree {}", p.path),
        )
        .with_param("path", p.path.as_str())
    }

    fn touches(&self, _p: &WorktreeRemoveParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs, ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &WorktreeRemoveParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &WorktreeRemoveParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeRemoveParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let wt = linked_worktree(ctx, &p.path).await?;
            if let Some(own) = &ctx.info().worktree
                && same_path(own.as_str(), wt.path.as_str())
            {
                return local_fail(
                    ErrorCode::PreconditionFailed,
                    "local.worktree.current",
                    "A worktree cannot remove itself.",
                );
            }
            if wt.locked.is_some() && !p.force {
                return Err(local_error(
                    ErrorCode::PreconditionFailed,
                    "local.worktree.locked",
                    "The worktree is locked.",
                )
                .with_detail("path", p.path.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeRemoveParams,
    ) -> BoxFuture<'a, Result<WorktreeRemoveResult>> {
        Box::pin(async move {
            let wt = linked_worktree(ctx, &p.path).await?;
            unlock_and_remove(ctx, &wt, p.force).await?;
            let mut deleted = None;
            if p.delete_branch
                && let (Some(branch), Some(head)) = (&wt.branch, &wt.head)
            {
                ctx.engine
                    .branch
                    .delete(
                        ctx.info(),
                        &BranchDeleteOptions {
                            name: branch.clone(),
                            force: p.force,
                        },
                        &ctx.call_options(),
                    )
                    .await?;
                deleted = Some(DeletedBranch {
                    ref_name: ref_text(branch),
                    oid: head.as_str().to_owned(),
                    upstream: None,
                });
            }
            Ok(WorktreeRemoveResult {
                path: wt.path.as_str().to_owned(),
                head: wt.head.as_ref().map(|h| h.as_str().to_owned()),
                branch: wt.branch.as_ref().map(ref_text),
                locked: wt.locked.map(|l| WorktreeLockInfo { reason: l.reason }),
                deleted_branch: deleted,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a WorktreeRemoveParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeRemoveResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if find_worktree(ctx, &r.path).await?.is_some() {
                return Err(worktree_conflict(&r.path));
            }
            if let Some(d) = &r.deleted_branch {
                let name = expect_ref(ctx, &d.ref_name, None).await?;
                let oid = must(Oid::parse(&d.oid))?;
                ctx.engine
                    .ref_update
                    .update(
                        ctx.info(),
                        &UpdatableRef::Ref(name),
                        &oid,
                        &ExpectedOld::MustNotExist,
                        "gitaverse: undo worktree.remove",
                        &ctx.call_options(),
                    )
                    .await?;
            }
            let mut add = WorktreeAddOptions::new(repo_path(&r.path)?);
            if let Some(branch) = &r.branch {
                add.branch = Some(must(RefName::parse(branch))?);
            } else {
                add.detach = true;
                add.commitish = r.head.as_deref().map(rev).transpose()?;
            }
            let added = ctx
                .engine
                .worktree
                .add(ctx.info(), &add, &ctx.call_options())
                .await?;
            let Some(locked) = &r.locked else {
                return Ok(());
            };
            ctx.engine
                .worktree
                .lock(
                    ctx.info(),
                    &added.path,
                    locked.reason.as_deref(),
                    &ctx.call_options(),
                )
                .await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeRemoveParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeRemoveResult,
    ) -> BoxFuture<'a, Result<WorktreeRemoveResult>> {
        Box::pin(async move {
            let wt = match linked_worktree(ctx, &r.path).await {
                Err(e) if e.code() == ErrorCode::NotFound => {
                    return Err(worktree_conflict(&r.path));
                }
                other => other?,
            };
            unlock_and_remove(ctx, &wt, p.force).await?;
            if let Some(d) = &r.deleted_branch {
                ctx.engine
                    .branch
                    .delete(
                        ctx.info(),
                        &BranchDeleteOptions {
                            name: must(RefName::parse(&d.ref_name))?,
                            force: true,
                        },
                        &ctx.call_options(),
                    )
                    .await?;
            }
            Ok(r.clone())
        })
    }
}

async fn set_lock(
    ctx: &CommandContext,
    path: &str,
    locked: bool,
    reason: Option<&str>,
) -> Result<()> {
    let p = repo_path(path)?;
    if locked {
        ctx.engine
            .worktree
            .lock(ctx.info(), &p, reason, &ctx.call_options())
            .await
    } else {
        ctx.engine
            .worktree
            .unlock(ctx.info(), &p, &ctx.call_options())
            .await
    }
}

async fn expect_lock(ctx: &CommandContext, path: &str, locked: bool) -> Result<Worktree> {
    match find_worktree(ctx, path).await? {
        Some(wt) if wt.locked.is_some() == locked => Ok(wt),
        _ => Err(undo_conflict("worktreeLock").with_detail("path", path)),
    }
}

fn lock_result(wt: &Worktree) -> WorktreeLockResult {
    WorktreeLockResult {
        path: wt.path.as_str().to_owned(),
        was_locked: wt.locked.is_some(),
        previous_reason: wt.locked.as_ref().and_then(|l| l.reason.clone()),
    }
}

/// `worktree.lock` (protects it from `prune`).
pub(crate) struct WorktreeLockHandler;

impl CommandHandler for WorktreeLockHandler {
    type Params = WorktreeLockParams;
    type Output = WorktreeLockResult;

    local_meta!("worktree.lock");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &WorktreeLockParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.abs_path(&p.path, "path");
        if let Some(r) = &p.reason {
            i.short_text(r, "reason");
        }
        i.into_vec()
    }

    fn describe(&self, p: &WorktreeLockParams) -> Message {
        Message::new(
            "local.worktree.lock.describe",
            format!("Lock worktree {}", p.path),
        )
        .with_param("path", p.path.as_str())
    }

    fn touches(&self, _p: &WorktreeLockParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &WorktreeLockParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &WorktreeLockParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeLockParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let wt = linked_worktree(ctx, &p.path).await?;
            if wt.locked.is_some() {
                return Err(local_error(
                    ErrorCode::PreconditionFailed,
                    "local.worktree.alreadyLocked",
                    "The worktree is already locked.",
                )
                .with_detail("path", p.path.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeLockParams,
    ) -> BoxFuture<'a, Result<WorktreeLockResult>> {
        Box::pin(async move {
            let wt = linked_worktree(ctx, &p.path).await?;
            set_lock(ctx, wt.path.as_str(), true, p.reason.as_deref()).await?;
            Ok(lock_result(&wt))
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a WorktreeLockParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeLockResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            expect_lock(ctx, &r.path, true).await?;
            set_lock(ctx, &r.path, false, None).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeLockParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeLockResult,
    ) -> BoxFuture<'a, Result<WorktreeLockResult>> {
        Box::pin(async move {
            expect_lock(ctx, &r.path, false).await?;
            set_lock(ctx, &r.path, true, p.reason.as_deref()).await?;
            Ok(r.clone())
        })
    }
}

/// `worktree.unlock`. Undo locks it again with the old reason.
pub(crate) struct WorktreeUnlockHandler;

impl CommandHandler for WorktreeUnlockHandler {
    type Params = WorktreePathParams;
    type Output = WorktreeLockResult;

    local_meta!("worktree.unlock");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &WorktreePathParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.abs_path(&p.path, "path");
        i.into_vec()
    }

    fn describe(&self, p: &WorktreePathParams) -> Message {
        Message::new(
            "local.worktree.unlock.describe",
            format!("Unlock worktree {}", p.path),
        )
        .with_param("path", p.path.as_str())
    }

    fn touches(&self, _p: &WorktreePathParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &WorktreePathParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &WorktreePathParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreePathParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let wt = linked_worktree(ctx, &p.path).await?;
            if wt.locked.is_none() {
                return Err(local_error(
                    ErrorCode::PreconditionFailed,
                    "local.worktree.notLocked",
                    "The worktree is not locked.",
                )
                .with_detail("path", p.path.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreePathParams,
    ) -> BoxFuture<'a, Result<WorktreeLockResult>> {
        Box::pin(async move {
            let wt = linked_worktree(ctx, &p.path).await?;
            set_lock(ctx, wt.path.as_str(), false, None).await?;
            Ok(lock_result(&wt))
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a WorktreePathParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeLockResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            expect_lock(ctx, &r.path, false).await?;
            set_lock(ctx, &r.path, true, r.previous_reason.as_deref()).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a WorktreePathParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeLockResult,
    ) -> BoxFuture<'a, Result<WorktreeLockResult>> {
        Box::pin(async move {
            expect_lock(ctx, &r.path, true).await?;
            set_lock(ctx, &r.path, false, None).await?;
            Ok(r.clone())
        })
    }
}

/// `worktree.prune`: not undoable (the administrative data of missing worktrees is gone).
pub(crate) struct WorktreePruneHandler;

impl CommandHandler for WorktreePruneHandler {
    type Params = WorktreePruneParams;
    type Output = ();

    local_meta!("worktree.prune", false, QueuedOnly);

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn describe(&self, _p: &WorktreePruneParams) -> Message {
        Message::new("local.worktree.prune.describe", "Prune missing worktrees")
    }

    fn touches(&self, _p: &WorktreePruneParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &WorktreePruneParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &WorktreePruneParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a WorktreePruneParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            ctx.engine
                .worktree
                .prune(ctx.info(), &ctx.call_options())
                .await
        })
    }
}

/// The worktree handlers.
pub(crate) fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(WorktreeAddHandler),
        Arc::new(WorktreeRemoveHandler),
        Arc::new(WorktreeLockHandler),
        Arc::new(WorktreeUnlockHandler),
        Arc::new(WorktreePruneHandler),
    ]
}

#[cfg(test)]
mod tests {
    use super::same_path;

    #[test]
    fn same_path_ignores_separators_trailing_slashes_and_windows_case() {
        assert!(same_path("/a/b/", "/a/b"));
        assert!(!same_path("/a/B", "/a/b"));
        assert!(same_path("C:\\Work\\Repo", "c:/work/repo/"));
    }
}
