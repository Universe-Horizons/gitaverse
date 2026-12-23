//! Worktree commands (F-066): add, remove (optionally deleting the branch), lock, unlock, prune.
//! Undo is the inverse command; a removed worktree comes back as a fresh checkout of the same
//! branch or commit (its files, untracked ones included, are not restored). Neither undo nor
//! redo asks anything, so they keep a folder with anything in it that git could not bring back,
//! and say what that is. Port of `local/handlers/worktree.ts`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CommandContext, CommandHandler, ParamIssue,
    RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{
    ChangeArea, Oid, RefName, RepositoryOperationState, Worktree, WorktreeFlag,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{
    BranchDeleteOptions, ExpectedOld, FileSystemPort, Pathspec, UpdatableRef, WorktreeAddOptions,
    WorktreeRemoveOptions,
};

use crate::handlers::branch::set_upstream;
use crate::support::{
    Issues, branch_ref, find_ref, local_error, local_fail, must, repo_path, resolve_commit, rev,
    undo_conflict,
};
use crate::types::{
    DeletedBranch, WorktreeAddParams, WorktreeAddResult, WorktreeLockInfo, WorktreeLockParams,
    WorktreeLockResult, WorktreeLoss, WorktreePathParams, WorktreePruneParams,
    WorktreeRemoveParams, WorktreeRemoveResult,
};
use crate::undo::expect_ref;
use crate::worktree_loss::{WorktreeReader, worktrees_inside};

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

/// The name of the folder `path`, which is what the interface calls a worktree.
fn folder_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// What the history of changes says about the worktree at `path`: its name; the whole path is a
/// parameter.
fn described(key: &'static str, what: &str, path: &str) -> Message {
    Message::new(key, format!("{what} the worktree {}", folder_name(path))).with_param("path", path)
}

async fn list(ctx: &CommandContext) -> Result<Vec<Worktree>> {
    ctx.engine
        .worktree
        .list(ctx.info(), &ctx.call_options())
        .await
}

fn at<'a>(listed: &'a [Worktree], path: &str) -> Option<&'a Worktree> {
    listed.iter().find(|w| same_path(w.path.as_str(), path))
}

async fn find_worktree(ctx: &CommandContext, path: &str) -> Result<Option<Worktree>> {
    Ok(at(&list(ctx).await?, path).cloned())
}

fn linked<'a>(listed: &'a [Worktree], path: &str) -> Result<&'a Worktree> {
    let Some(wt) = at(listed, path) else {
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

async fn linked_worktree(ctx: &CommandContext, path: &str) -> Result<Worktree> {
    linked(&list(ctx).await?, path).cloned()
}

fn reader(ctx: &CommandContext) -> WorktreeReader<'_> {
    WorktreeReader {
        repo: ctx.info(),
        discovery: ctx.engine.discovery.as_ref(),
        status: ctx.engine.status.as_ref(),
        log: ctx.engine.log.as_ref(),
        diff: ctx.engine.diff.as_ref(),
    }
}

/// The refusal of an undo or redo (`who`) that would delete the worktree `path`, which `has`
/// something that would be lost; `what` is the kind of conflict.
fn kept(who: &str, path: &str, has: &str, what: &str) -> AppError {
    let name = folder_name(path);
    local_error(
        ErrorCode::UndoConflict,
        "local.worktree.kept",
        format!(
            "{name} {has}, so {who} keeps it. Choose “Remove…” in its menu to see what would be \
             lost."
        ),
    )
    .with_detail("what", what)
    .with_detail("path", path)
}

fn worktree_conflict(path: &str, why: &str) -> AppError {
    local_error(
        ErrorCode::UndoConflict,
        "local.worktree.conflict",
        format!("{why} {}.", folder_name(path)),
    )
    .with_detail("what", "worktree")
    .with_detail("path", path)
}

fn gone(path: &str) -> AppError {
    worktree_conflict(path, "There is no longer a worktree")
}

/// What `loss` names first that would be lost with a folder nobody was asked about, in words,
/// and the kind of conflict. Build output is not lost: it is made again.
fn worth_keeping(loss: &WorktreeLoss) -> Option<(String, &'static str)> {
    let operation = match &loss.operation {
        RepositoryOperationState::None => None,
        RepositoryOperationState::Merge { .. } => Some("a merge"),
        RepositoryOperationState::Rebase { .. } => Some("a rebase"),
        RepositoryOperationState::CherryPick { .. } => Some("a cherry-pick"),
        RepositoryOperationState::Revert { .. } => Some("a revert"),
        RepositoryOperationState::Bisect => Some("a bisect"),
    };
    let ignored = |file: &str| format!("holds {file}, which Git ignores");
    if let Some(inner) = loss.worktrees.first() {
        return Some((format!("holds the worktree {inner}"), "worktree"));
    }
    if let Some(operation) = operation {
        return Some((format!("has {operation} in progress"), "worktreeDirty"));
    }
    if loss.files().next().is_some() || !loss.set_aside.is_empty() {
        return Some(("has changed files".to_owned(), "worktreeDirty"));
    }
    if loss.commits > 0 {
        return Some(("has commits that no branch has".to_owned(), "worktree"));
    }
    if let Some(inner) = loss.nested.first() {
        return Some((format!("holds the repository {inner}"), "worktreeSettings"));
    }
    if loss.submodule_data {
        return Some((
            "holds the repositories of its submodules".to_owned(),
            "worktreeSettings",
        ));
    }
    if loss.own_config {
        return Some(("has Git settings of its own".to_owned(), "worktreeSettings"));
    }
    loss.settings
        .first()
        .or(loss.ignored.first())
        .map(|file| (ignored(file), "worktreeSettings"))
}

/// Undo and redo (`who`) ask nothing, so they delete the folder of `wt` only when all that is in
/// it can be made again: git itself protects changed and new files, and nothing else.
async fn expect_nothing_lost(
    ctx: &CommandContext,
    fs: &dyn FileSystemPort,
    who: &str,
    listed: &[Worktree],
    wt: &Worktree,
) -> Result<()> {
    let read = reader(ctx).loss(fs, listed, wt, &ctx.call_options()).await;
    let loss = match read {
        Ok(loss) => loss,
        // An engine that can't tell: what git protects is protected.
        Err(e) if e.code() == ErrorCode::Unsupported => return Ok(()),
        Err(e) => return Err(e),
    };
    match worth_keeping(&loss) {
        None => Ok(()),
        Some((has, what)) => Err(kept(who, wt.path.as_str(), &has, what)),
    }
}

/// Git's refusal to remove a folder with changed files, in the words of `who`.
fn dirty(who: &str, path: &str) -> impl Fn(AppError) -> AppError {
    let refusal = kept(who, path, "has changed files", "worktreeDirty");
    move |e| {
        if e.code() == ErrorCode::UnstagedChanges {
            refusal.clone()
        } else {
            e
        }
    }
}

/// The last lines git and its hooks wrote, short enough for a message.
fn said(e: &AppError) -> String {
    const LONGEST: usize = 300;
    let text = e.details().stderr_tail().unwrap_or("").trim();
    let skip = text.chars().count().saturating_sub(LONGEST);
    text.chars().skip(skip).collect()
}

/// Adds a worktree, and the branch `add` asks for with it, or neither. Git makes the branch
/// first and leaves it behind when the folder can't be made; and it fails when a
/// `post-checkout` hook does, although the worktree is complete by then: that one is kept, and
/// the text is what git said.
async fn add_worktree(
    ctx: &CommandContext,
    fs: &dyn FileSystemPort,
    add: &WorktreeAddOptions,
) -> Result<(Worktree, Option<String>)> {
    let before = list(ctx).await?;
    let new_branch = match &add.new_branch {
        Some(name) if find_ref(ctx, name).await?.is_none() => Some(name),
        _ => None,
    };
    let failed = match ctx
        .engine
        .worktree
        .add(ctx.info(), add, &ctx.call_options())
        .await
    {
        Ok(wt) => return Ok((wt, None)),
        Err(e) => e,
    };
    // What is left is put right even when the caller no longer waits.
    let ctx = ctx.with_cancel(CancellationToken::new());
    if matches!(
        failed.code(),
        ErrorCode::GitFailed | ErrorCode::HookRejected
    ) {
        let asked = add.path.as_str();
        let real = fs.realpath(Path::new(asked), &ctx.call_options()).await;
        let real = real.map_or_else(|_| asked.to_owned(), |p| p.to_string_lossy().into_owned());
        let made = find_worktree(&ctx, &real).await.ok().flatten();
        // Git locks a worktree until its files are written.
        let made = made.filter(|w| w.prunable.is_none() && w.locked.is_none());
        if let Some(wt) = made
            && at(&before, &real).is_none()
        {
            return Ok((wt, Some(said(&failed))));
        }
    }
    if let Some(name) = new_branch {
        forget_new_branch(&ctx, name, add).await;
    }
    Err(failed)
}

/// Deletes the branch `name` that a failed `add` made, unless it is somewhere else than where
/// `add` started it.
async fn forget_new_branch(ctx: &CommandContext, name: &RefName, add: &WorktreeAddOptions) {
    let start = add
        .commitish
        .as_ref()
        .map_or_else(|| "HEAD".to_owned(), ToString::to_string);
    let Ok(start) = resolve_commit(ctx, &format!("{start}^{{commit}}")).await else {
        return;
    };
    let made = DeletedBranch {
        ref_name: ref_text(name),
        oid: start.as_str().to_owned(),
        upstream: None,
    };
    if let Err(e) = delete_branch(ctx, &made).await {
        tracing::debug!(code = e.code().as_str(), "local.worktree.branchLeft");
    }
}

/// Refuses a folder inside a worktree of this repository that nothing ignores: git would show
/// it there as a new file.
async fn expect_outside(ctx: &CommandContext, fs: &dyn FileSystemPort, path: &str) -> Result<()> {
    let o = ctx.call_options();
    let real = real_place(ctx, fs, Path::new(path)).await;
    let listed = list(ctx).await?;
    // The innermost one: a worktree can be inside another.
    let holder = listed
        .iter()
        .filter(|w| !w.is_bare && w.prunable.is_none())
        .filter_map(|w| {
            let rest = real.strip_prefix(w.path.as_str()).ok()?;
            let rest = rest.to_string_lossy().replace('\\', "/");
            (!rest.is_empty()).then_some((w, rest))
        })
        .min_by_key(|(_, rest)| rest.len());
    let Some((holder, rest)) = holder else {
        return Ok(());
    };
    let reader = reader(ctx);
    let own = reader.info(holder.path.as_str(), &o).await?;
    // With the slash git reads it as a folder, which `name/` in an ignore file asks for.
    let ignored = reader
        .status
        .ignored_paths(&own, &[format!("{rest}/")], &o)
        .await?;
    if !ignored.is_empty() {
        return Ok(());
    }
    let name = folder_name(holder.path.as_str());
    Err(local_error(
        ErrorCode::PreconditionFailed,
        "local.worktree.insideWorktree",
        format!(
            "This is inside {name}, so it would show up as a new file there. Choose a folder \
             beside it."
        ),
    )
    .with_detail("path", path))
}

/// `path` with the real names of the folders that exist already (`/private/tmp` for `/tmp`).
async fn real_place(ctx: &CommandContext, fs: &dyn FileSystemPort, path: &Path) -> PathBuf {
    let o = ctx.call_options();
    for there in path.ancestors() {
        if let (Ok(real), Ok(rest)) = (fs.realpath(there, &o).await, path.strip_prefix(there)) {
            return real.join(rest);
        }
    }
    path.to_owned()
}

fn branch_of(wt: &Worktree) -> Option<&str> {
    wt.branch.as_ref().map(RefName::as_str)
}

fn ref_text(r: &RefName) -> String {
    r.as_str().to_owned()
}

/// `worktree.add`. Undo removes it and a created branch, refusing when that would lose anything
/// ([`worth_keeping`]).
pub(crate) struct WorktreeAddHandler {
    /// Looks at the folders.
    pub(crate) fs: Arc<dyn FileSystemPort>,
}

impl CommandHandler for WorktreeAddHandler {
    type Params = WorktreeAddParams;
    type Output = WorktreeAddResult;

    local_meta!("worktree.add");

    // It is another folder: a merge here has nothing to do with it.
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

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
        described("local.worktree.add.describe", "Create", &p.path)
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

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeAddParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            if p.outside {
                expect_outside(ctx, self.fs.as_ref(), &p.path).await?;
            }
            Ok(Vec::new())
        })
    }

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
            let add = WorktreeAddOptions {
                branch: p
                    .branch
                    .as_deref()
                    .map(|b| must(branch_ref(b)))
                    .transpose()?,
                new_branch: created.clone(),
                commitish: p.commitish.as_deref().map(rev).transpose()?,
                track: p.track,
                detach: p.detach,
                force: p.force,
                ..WorktreeAddOptions::new(repo_path(&p.path)?)
            };
            let (wt, problem) = add_worktree(ctx, self.fs.as_ref(), &add).await?;
            Ok(WorktreeAddResult {
                path: wt.path.as_str().to_owned(),
                head: wt.head.as_ref().map(|h| h.as_str().to_owned()),
                branch: wt.branch.as_ref().map(ref_text),
                created_branch: created.as_ref().map(ref_text),
                problem,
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
            let listed = list(ctx).await?;
            let Some(wt) = at(&listed, &r.path) else {
                return Err(gone(&r.path));
            };
            if wt.locked.is_some() {
                return Err(kept("Undo", &r.path, "is locked", "worktreeLock"));
            }
            expect_nothing_lost(ctx, self.fs.as_ref(), "Undo", &listed, wt).await?;
            // New commits would go with the folder of a detached HEAD, and with the branch that
            // this command made.
            let own_branch = r.created_branch.is_some() && r.branch.as_deref() == branch_of(wt);
            if (wt.is_detached || own_branch)
                && let (Some(then), Some(now)) = (&r.head, &wt.head)
                && then != now.as_str()
            {
                return Err(kept("Undo", &r.path, "has new commits", "worktree"));
            }
            if let (Some(created), Some(head)) = (&r.created_branch, &r.head) {
                expect_ref(ctx, created, Some(head)).await?;
            }
            ctx.engine
                .worktree
                .remove(
                    ctx.info(),
                    &wt.path,
                    &WorktreeRemoveOptions { force: false },
                    &ctx.call_options(),
                )
                .await
                .map_err(dirty("Undo", &r.path))?;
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
            let (_, problem) = add_worktree(ctx, self.fs.as_ref(), &add).await?;
            Ok(WorktreeAddResult {
                problem,
                ..r.clone()
            })
        })
    }
}

/// `worktree.remove`. Undo re-adds it (fresh checkout) and re-creates a deleted branch.
pub(crate) struct WorktreeRemoveHandler {
    /// Looks for what git does not report.
    pub(crate) fs: Arc<dyn FileSystemPort>,
}

/// The branch that goes with `wt`, checked before its folder does: git would refuse to delete a
/// branch with commits of its own only after the folder is gone.
async fn doomed_branch(
    ctx: &CommandContext,
    p: &WorktreeRemoveParams,
    wt: &Worktree,
) -> Result<Option<DeletedBranch>> {
    let Some(branch) = wt.branch.as_ref().filter(|_| p.delete_branch) else {
        return Ok(None);
    };
    let Some(found) = find_ref(ctx, branch).await? else {
        return Ok(None);
    };
    if !p.force_delete_branch {
        let commits = reader(ctx)
            .lost_commits(&found.oid, Some(branch), &ctx.call_options())
            .await?;
        if commits > 0 {
            return Err(local_error(
                ErrorCode::PreconditionFailed,
                "local.worktree.branchNotMerged",
                "The branch has commits that no other branch, tag or remote holds.",
            )
            .with_detail("name", branch.as_str())
            .with_detail("commits", i64::from(commits)));
        }
    }
    Ok(Some(DeletedBranch {
        ref_name: ref_text(branch),
        oid: found.oid.as_str().to_owned(),
        upstream: found.upstream.as_ref().map(ref_text),
    }))
}

/// Deletes `d` when it still points where it was checked.
async fn delete_branch(ctx: &CommandContext, d: &DeletedBranch) -> Result<()> {
    let name = expect_ref(ctx, &d.ref_name, Some(&d.oid)).await?;
    ctx.engine
        .branch
        .delete(
            ctx.info(),
            &BranchDeleteOptions { name, force: true },
            &ctx.call_options(),
        )
        .await
}

fn expect_unlocked(wt: &Worktree) -> Result<()> {
    if wt.locked.is_none() {
        return Ok(());
    }
    Err(local_error(
        ErrorCode::PreconditionFailed,
        "local.worktree.locked",
        "The worktree is locked.",
    )
    .with_detail("path", wt.path.as_str()))
}

/// Git deletes a worktree inside the folder of `wt` with it, without a word and with whatever is
/// in it.
fn expect_holds_none(listed: &[Worktree], wt: &Worktree) -> Result<()> {
    let Some(inner) = worktrees_inside(listed, wt).into_iter().next() else {
        return Ok(());
    };
    Err(local_error(
        ErrorCode::PreconditionFailed,
        "local.worktree.holdsAnother",
        format!(
            "The worktree {} is inside {}. Remove that one first.",
            folder_name(&inner),
            folder_name(wt.path.as_str())
        ),
    )
    .with_detail("path", wt.path.as_str())
    .with_detail("inner", inner))
}

/// Makes git forget `wt`, whose folder isn't there, in the way that can't delete a file when it
/// comes back in the last moment (a disk that is connected again).
async fn forget_missing(
    ctx: &CommandContext,
    fs: &dyn FileSystemPort,
    wt: &Worktree,
) -> Result<()> {
    let o = ctx.call_options();
    let Err(e) = ctx.engine.worktree.forget(ctx.info(), &wt.path, &o).await else {
        return Ok(());
    };
    let path = wt.path.as_str();
    let there = fs.stat(Path::new(path), &o).await?.is_some();
    Err(if there { back_again(path) } else { e })
}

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

fn lock_info(lock: &WorktreeFlag) -> WorktreeLockInfo {
    WorktreeLockInfo {
        reason: lock.reason.clone(),
    }
}

impl WorktreeRemoveHandler {
    /// Removes `wt` when what is lost is still what was agreed to, and it was not locked since.
    async fn remove_agreed(
        &self,
        ctx: &CommandContext,
        listed: &[Worktree],
        wt: &Worktree,
        force: bool,
        agreed: &str,
    ) -> Result<()> {
        expect_unlocked(wt)?;
        let loss = reader(ctx)
            .loss(self.fs.as_ref(), listed, wt, &ctx.call_options())
            .await?;
        if loss.fingerprint != agreed {
            return Err(changed_since(
                "The folder changed after you were asked, so it was not removed.",
                wt.path.as_str(),
            ));
        }
        if loss.missing {
            return forget_missing(ctx, self.fs.as_ref(), wt).await;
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
}

impl CommandHandler for WorktreeRemoveHandler {
    type Params = WorktreeRemoveParams;
    type Output = WorktreeRemoveResult;

    local_meta!("worktree.remove");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &WorktreeRemoveParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.abs_path(&p.path, "path");
        i.into_vec()
    }

    fn describe(&self, p: &WorktreeRemoveParams) -> Message {
        described("local.worktree.remove.describe", "Remove", &p.path)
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
            let listed = list(ctx).await?;
            let wt = linked(&listed, &p.path)?;
            if let Some(own) = &ctx.info().worktree
                && same_path(own.as_str(), wt.path.as_str())
            {
                return local_fail(
                    ErrorCode::PreconditionFailed,
                    "local.worktree.current",
                    "A worktree cannot remove itself.",
                );
            }
            if !p.force || p.agreed.is_some() {
                expect_unlocked(wt)?;
            }
            expect_holds_none(&listed, wt)?;
            doomed_branch(ctx, p, wt).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a WorktreeRemoveParams,
    ) -> BoxFuture<'a, Result<WorktreeRemoveResult>> {
        Box::pin(async move {
            let listed = list(ctx).await?;
            let wt = linked(&listed, &p.path)?;
            let doomed = doomed_branch(ctx, p, wt).await?;
            expect_holds_none(&listed, wt)?;
            match &p.agreed {
                // The command may have waited for another one, and its question was asked before
                // that: this is the last look before the folder is deleted.
                Some(agreed) => {
                    self.remove_agreed(ctx, &listed, wt, p.force, agreed)
                        .await?;
                }
                None => unlock_and_remove(ctx, wt, p.force).await?,
            }
            // The folder is gone: from here on a failure must not fail the command, or it
            // could not be undone.
            let (deleted, kept) = match doomed {
                None => (None, None),
                Some(d) if delete_branch(ctx, &d).await.is_ok() => (Some(d), None),
                Some(d) => (None, Some(d.ref_name)),
            };
            Ok(WorktreeRemoveResult {
                path: wt.path.as_str().to_owned(),
                head: wt.head.as_ref().map(|h| h.as_str().to_owned()),
                branch: wt.branch.as_ref().map(ref_text),
                locked: wt.locked.as_ref().map(lock_info),
                deleted_branch: deleted,
                kept_branch: kept,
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
                return Err(worktree_conflict(&r.path, "There is already a worktree"));
            }
            let mut add = WorktreeAddOptions::new(repo_path(&r.path)?);
            if let Some(branch) = &r.branch {
                add.branch = Some(must(RefName::parse(branch))?);
            } else {
                add.detach = true;
                add.commitish = r.head.as_deref().map(rev).transpose()?;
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
                if d.upstream.is_some() {
                    set_upstream(ctx, &d.ref_name, d.upstream.as_deref()).await?;
                }
            }
            let added = match add_worktree(ctx, self.fs.as_ref(), &add).await {
                Ok((added, _)) => added,
                Err(e) => {
                    // As before the undo, so that it can be tried again once what stopped it
                    // is out of the way.
                    if let Some(d) = &r.deleted_branch {
                        let ctx = ctx.with_cancel(CancellationToken::new());
                        delete_branch(&ctx, d).await?;
                    }
                    return Err(e);
                }
            };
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
        _p: &'a WorktreeRemoveParams,
        _snap: &'a RepoSnapshot,
        r: &'a WorktreeRemoveResult,
    ) -> BoxFuture<'a, Result<WorktreeRemoveResult>> {
        Box::pin(async move {
            let listed = list(ctx).await?;
            let wt = match linked(&listed, &r.path) {
                Err(e) if e.code() == ErrorCode::NotFound => return Err(gone(&r.path)),
                other => other?,
            };
            if let Some(head) = r.head.as_deref()
                && wt.head.as_ref().is_some_and(|now| now.as_str() != head)
            {
                return Err(kept("Redo", &r.path, "has new commits", "worktree"));
            }
            // Undo put the old lock back. Another one means that somebody uses the folder.
            if wt.locked.is_some() && wt.locked.as_ref().map(lock_info) != r.locked {
                return Err(kept("Redo", &r.path, "is locked", "worktreeLock"));
            }
            // Never with force: undo made a fresh checkout, so whatever is in it now is new work
            // that nobody agreed to lose.
            expect_nothing_lost(ctx, self.fs.as_ref(), "Redo", &listed, wt).await?;
            unlock_and_remove(ctx, wt, false)
                .await
                .map_err(dirty("Redo", &r.path))?;
            if let Some(d) = &r.deleted_branch {
                delete_branch(ctx, d).await?;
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
        described("local.worktree.lock.describe", "Lock", &p.path)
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
        described("local.worktree.unlock.describe", "Unlock", &p.path)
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

fn changed_since(what: &'static str, path: &str) -> AppError {
    local_error(ErrorCode::Stale, "local.worktree.changedSince", what).with_detail("path", path)
}

fn back_again(path: &str) -> AppError {
    changed_since(
        "A worktree is no longer missing, so it was not forgotten.",
        path,
    )
}

/// A worktree that git may forget: it can't be used and nobody keeps it.
fn is_forgettable(wt: &Worktree) -> bool {
    !wt.is_main && wt.prunable.is_some() && wt.locked.is_none()
}

/// What is at the place of a worktree that git calls missing.
enum Folder {
    /// Nothing.
    Gone,
    /// The folder, without its `.git` file.
    Unlinked,
    /// The folder with its `.git` file: it came back.
    Linked,
    /// The folder, and it can't be read. Git takes that for a missing one.
    Unreadable,
}

async fn folder_state(fs: &dyn FileSystemPort, path: &str, o: &CallOptions) -> Result<Folder> {
    let path = Path::new(path);
    if fs.stat(path, o).await?.is_none() {
        return Ok(Folder::Gone);
    }
    match fs.stat(&path.join(".git"), o).await {
        Ok(None) => Ok(Folder::Unlinked),
        Ok(Some(_)) => Ok(Folder::Linked),
        Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => Err(e),
        Err(_) => Ok(Folder::Unreadable),
    }
}

fn unreadable(path: &str) -> AppError {
    local_error(
        ErrorCode::PreconditionFailed,
        "local.worktree.unreadable",
        format!(
            "The folder of {} can't be read, so nothing was forgotten. Git would forget that \
             worktree too, with what is staged in it.",
            folder_name(path)
        ),
    )
    .with_detail("path", path)
}

/// `worktree.prune`: not undoable (the administrative data of missing worktrees is gone).
pub(crate) struct WorktreePruneHandler {
    /// Looks at the folders.
    pub(crate) fs: Arc<dyn FileSystemPort>,
}

impl WorktreePruneHandler {
    /// Refuses while a worktree that `agreed` does not name could be forgotten too.
    async fn expect_no_others(
        &self,
        listed: &[Worktree],
        agreed: &[String],
        o: &CallOptions,
    ) -> Result<()> {
        let named = |wt: &Worktree| agreed.iter().any(|p| same_path(wt.path.as_str(), p));
        let Some(other) = listed.iter().find(|wt| is_forgettable(wt) && !named(wt)) else {
            return Ok(());
        };
        let path = other.path.as_str();
        if matches!(
            folder_state(self.fs.as_ref(), path, o).await,
            Ok(Folder::Unreadable) | Err(_)
        ) {
            return Err(unreadable(path));
        }
        Err(changed_since(
            "Another worktree went missing after you were asked, so none was forgotten.",
            path,
        ))
    }
}

impl CommandHandler for WorktreePruneHandler {
    type Params = WorktreePruneParams;
    type Output = ();

    local_meta!("worktree.prune", false, QueuedOnly);

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &WorktreePruneParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.check(!p.paths.is_empty(), "paths", "a list of a valid length");
        for (n, path) in p.paths.iter().enumerate() {
            i.abs_path(path, &format!("paths.{n}"));
        }
        i.into_vec()
    }

    fn describe(&self, _p: &WorktreePruneParams) -> Message {
        Message::new(
            "local.worktree.prune.describe",
            "Clean up missing worktrees",
        )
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
        p: &'a WorktreePruneParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let o = ctx.call_options();
            let listed = list(ctx).await?;
            let mut gone = Vec::new();
            let mut unlinked = false;
            // One that git does not know any more is forgotten already.
            for wt in p.paths.iter().filter_map(|path| at(&listed, path)) {
                let path = wt.path.as_str();
                if !is_forgettable(wt) {
                    return Err(back_again(path));
                }
                match folder_state(self.fs.as_ref(), path, &o).await? {
                    Folder::Gone => gone.push(wt),
                    Folder::Unlinked => unlinked = true,
                    Folder::Linked => return Err(back_again(path)),
                    Folder::Unreadable => return Err(unreadable(path)),
                }
            }
            if unlinked {
                self.expect_no_others(&listed, &p.paths, &o).await?;
            }
            for wt in gone {
                forget_missing(ctx, self.fs.as_ref(), wt).await?;
            }
            if unlinked {
                // Git forgets one by one only when the folder isn't there; for a folder without
                // its `.git` file there is only the command that forgets all of them. This is
                // the last look before it.
                self.expect_no_others(&list(ctx).await?, &p.paths, &o)
                    .await?;
                ctx.engine.worktree.prune(ctx.info(), &o).await?;
            }
            Ok(())
        })
    }
}

/// The worktree handlers.
pub(crate) fn handlers(fs: &Arc<dyn FileSystemPort>) -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(WorktreeAddHandler { fs: Arc::clone(fs) }),
        Arc::new(WorktreeRemoveHandler { fs: Arc::clone(fs) }),
        Arc::new(WorktreeLockHandler),
        Arc::new(WorktreeUnlockHandler),
        Arc::new(WorktreePruneHandler { fs: Arc::clone(fs) }),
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
