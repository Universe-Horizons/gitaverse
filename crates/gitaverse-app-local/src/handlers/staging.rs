//! Staging commands (F-040, F-041, F-042, F-045, F-046): stage/unstage files and hunks/lines,
//! raw patches, discard (incl. untracked and ignored files), clean, reverting part of a commit
//! and restoring files from a commit. Port of `local/handlers/staging.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CommandContext, CommandHandler, ParamIssue,
    RefsTouched, RepoSnapshot,
};
use gitaverse_domain::{ChangeArea, DiffOptions, Oid, StatusCode, UntrackedMode};
use gitaverse_kernel::{BoxFuture, ErrorCode, Message, Result};
use gitaverse_patch::{PatchAlgebra, PatchMode};
use gitaverse_ports::{
    ApplyPatchOptions, CleanOptions, DiffSpec, PathSelection, PathSides, Pathspec, StatusOptions,
};

use crate::support::{Issues, js_len, local_error, must, path_list, pathspecs, rev, to_selection};
use crate::types::{
    ApplyPatchParams, CleanParams, DiscardParams, DiscardTarget, HunkSelectionParams,
    LocalPathList, RestoreFromCommitParams, RevertHunkFromCommitParams, StageHunksParams,
    StagePathsParams,
};
use crate::undo::{check_backup, restore_index, restore_worktree};

/// The first seven characters of an object id (TS `oid.slice(0, 7)`).
pub(crate) fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

fn count_of(paths: &LocalPathList) -> String {
    match paths {
        LocalPathList::All => "all".to_owned(),
        LocalPathList::Paths(p) => p.len().to_string(),
    }
}

/// `stage` / `unstage`.
pub(crate) struct StagePathsHandler {
    stage: bool,
}

impl CommandHandler for StagePathsHandler {
    type Params = StagePathsParams;
    type Output = ();

    fn command_type(&self) -> &str {
        if self.stage { "stage" } else { "unstage" }
    }

    fn category(&self) -> gitaverse_app_commands::CommandCategory {
        gitaverse_app_commands::CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> gitaverse_app_commands::CancellationClass {
        gitaverse_app_commands::CancellationClass::QueuedOnly
    }

    // Staging may run while a merge or rebase waits for conflicts to be resolved.
    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &StagePathsParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.path_list(&p.paths, "paths");
        i.into_vec()
    }

    fn describe(&self, p: &StagePathsParams) -> Message {
        let count = count_of(&p.paths);
        let verb = if self.stage { "Stage" } else { "Unstage" };
        let what = match &p.paths {
            LocalPathList::All => "all changes".to_owned(),
            LocalPathList::Paths(_) => format!("{count} file(s)"),
        };
        let key = if self.stage {
            "local.stage.describe"
        } else {
            "local.unstage.describe"
        };
        Message::new(key, format!("{verb} {what}")).with_param("count", count)
    }

    fn touches(&self, _p: &StagePathsParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Index]
    }

    fn refs_touched(&self, _p: &StagePathsParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StagePathsParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StagePathsParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let sel = match &p.paths {
                LocalPathList::All => PathSelection::All,
                LocalPathList::Paths(v) => PathSelection::Paths(path_list(v)),
            };
            let o = ctx.call_options();
            if self.stage {
                ctx.engine.working_tree.stage(ctx.info(), &sel, &o).await
            } else {
                ctx.engine.working_tree.unstage(ctx.info(), &sel, &o).await
            }
        })
    }
}

/// The diff a selection of `mode` refers to.
fn diff_spec_of(mode: PatchMode, oid: Option<&str>) -> Result<DiffSpec> {
    Ok(match (mode, oid) {
        (PatchMode::Unstage, _) => DiffSpec::Index,
        (PatchMode::Revert, Some(oid)) => DiffSpec::Commit {
            oid: must(Oid::parse(oid))?,
            parent: None,
        },
        _ => DiffSpec::Worktree,
    })
}

fn stale(path: &str) -> gitaverse_kernel::AppError {
    local_error(
        ErrorCode::PreconditionFailed,
        "local.selection.stale",
        "The file has no such change any more.",
    )
    .with_detail("path", path)
}

/// Builds the patch of `sel` against the current diff (`mode` decides which one).
///
/// # Errors
///
/// `PreconditionFailed` when the file has no such change any more, the patch algebra's
/// `InvalidArgument`/`Unsupported` otherwise.
pub(crate) async fn build_selection_patch(
    ctx: &CommandContext,
    sel: &HunkSelectionParams,
    context: u32,
    mode: PatchMode,
    oid: Option<&str>,
) -> Result<String> {
    let selection = to_selection(sel)?;
    let spec = diff_spec_of(mode, oid)?;
    let file = ctx
        .engine
        .diff
        .file(
            ctx.info(),
            &spec,
            &selection.path,
            &DiffOptions {
                context: Some(context),
                ..DiffOptions::default()
            },
            &ctx.call_options(),
        )
        .await;
    let file = match file {
        Err(e) if e.code() == ErrorCode::NotFound => return Err(stale(&sel.path)),
        other => other?,
    };
    if file.hunks.is_empty() {
        return Err(stale(&sel.path));
    }
    PatchAlgebra::build(&file, &selection, mode)
}

/// `stageHunks` / `unstageHunks`.
pub(crate) struct StageHunksHandler {
    stage: bool,
}

impl CommandHandler for StageHunksHandler {
    type Params = StageHunksParams;
    type Output = ();

    fn command_type(&self) -> &str {
        if self.stage {
            "stageHunks"
        } else {
            "unstageHunks"
        }
    }

    fn category(&self) -> gitaverse_app_commands::CommandCategory {
        gitaverse_app_commands::CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> gitaverse_app_commands::CancellationClass {
        gitaverse_app_commands::CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &StageHunksParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.selection(&p.selection, "selection");
        i.context(p.context, "context");
        i.into_vec()
    }

    fn describe(&self, p: &StageHunksParams) -> Message {
        let (key, verb) = if self.stage {
            ("local.stageHunks.describe", "Stage")
        } else {
            ("local.unstageHunks.describe", "Unstage")
        };
        Message::new(key, format!("{verb} lines of {}", p.selection.path))
            .with_param("path", p.selection.path.as_str())
    }

    fn touches(&self, _p: &StageHunksParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Index]
    }

    fn refs_touched(&self, _p: &StageHunksParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &StageHunksParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a StageHunksParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mode = if self.stage {
                PatchMode::Stage
            } else {
                PatchMode::Unstage
            };
            let patch = build_selection_patch(ctx, &p.selection, p.context, mode, None).await?;
            ctx.engine
                .working_tree
                .apply_patch(
                    ctx.info(),
                    &patch,
                    &ApplyPatchOptions {
                        index: true,
                        worktree: false,
                        reverse: !self.stage,
                        check: false,
                    },
                    &ctx.call_options(),
                )
                .await
        })
    }
}

fn apply_options(p: &ApplyPatchParams, reverse: bool, check: bool) -> ApplyPatchOptions {
    ApplyPatchOptions {
        index: p.index,
        worktree: p.worktree,
        reverse,
        check,
    }
}

/// `git apply --index` compares the worktree with the index using stat data, so files rewritten
/// with the same content would read as "does not match index": refresh the index first.
async fn refresh_for(ctx: &CommandContext, index: bool, worktree: bool) -> Result<()> {
    if !(index && worktree) {
        return Ok(());
    }
    ctx.engine
        .ref_update
        .update_index_refresh(ctx.info(), &ctx.call_options())
        .await
}

/// Applies `p` (or its inverse), checking first so a stale patch changes nothing.
async fn apply_checked(ctx: &CommandContext, p: &ApplyPatchParams, reverse: bool) -> Result<()> {
    refresh_for(ctx, p.index, p.worktree).await?;
    let o = ctx.call_options();
    let check = ctx
        .engine
        .working_tree
        .apply_patch(ctx.info(), &p.patch, &apply_options(p, reverse, true), &o)
        .await;
    match check {
        Err(e) if e.code() == ErrorCode::Conflict => {
            return Err(local_error(
                ErrorCode::UndoConflict,
                "local.undo.patchConflict",
                "The files changed since the operation.",
            ));
        }
        other => other?,
    }
    ctx.engine
        .working_tree
        .apply_patch(ctx.info(), &p.patch, &apply_options(p, reverse, false), &o)
        .await
}

/// `applyPatch`: undo applies the inverse patch, redo the patch again (both checked first).
pub(crate) struct ApplyPatchHandler;

impl CommandHandler for ApplyPatchHandler {
    type Params = ApplyPatchParams;
    type Output = ();

    local_meta!("applyPatch");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &ApplyPatchParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.check(
            !p.patch.is_empty() && js_len(&p.patch) <= 64 * 1024 * 1024,
            "patch",
            "a patch of a valid length",
        );
        i.check(
            p.index || p.worktree,
            "",
            "apply to the index, the worktree or both",
        );
        i.into_vec()
    }

    fn describe(&self, _p: &ApplyPatchParams) -> Message {
        Message::new("local.applyPatch.describe", "Apply patch")
    }

    fn touches(&self, p: &ApplyPatchParams) -> Vec<ChangeArea> {
        match (p.worktree, p.index) {
            (true, true) => vec![ChangeArea::Index, ChangeArea::Worktree],
            (true, false) => vec![ChangeArea::Worktree],
            (false, _) => vec![ChangeArea::Index],
        }
    }

    fn refs_touched(&self, _p: &ApplyPatchParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &ApplyPatchParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a ApplyPatchParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            refresh_for(ctx, p.index, p.worktree).await?;
            ctx.engine
                .working_tree
                .apply_patch(
                    ctx.info(),
                    &p.patch,
                    &apply_options(p, p.reverse, false),
                    &ctx.call_options(),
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
        p: &'a ApplyPatchParams,
        _snap: &'a RepoSnapshot,
        _r: &'a (),
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(apply_checked(ctx, p, !p.reverse))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a ApplyPatchParams,
        _snap: &'a RepoSnapshot,
        _r: &'a (),
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(apply_checked(ctx, p, p.reverse))
    }
}

fn discard_scope(p: &DiscardParams) -> Vec<Pathspec> {
    match &p.target {
        DiscardTarget::Paths { paths } => pathspecs(Some(paths)),
        DiscardTarget::Hunks { selection, .. } => vec![Pathspec::new(selection.path.as_str())],
    }
}

/// `discard`: drops unstaged changes of paths (with `staged`, staged ones too), deletes
/// untracked (and with `ignored`, ignored) files under them, or reverse-applies a hunk/line
/// selection to the worktree. The dirty files are backed up first, so undo restores them
/// (F-042).
pub(crate) struct DiscardHandler;

impl CommandHandler for DiscardHandler {
    type Params = DiscardParams;
    type Output = ();

    local_meta!("discard");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &DiscardParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        match &p.target {
            DiscardTarget::Paths { paths } => i.path_list(paths, "target.paths"),
            DiscardTarget::Hunks { selection, context } => {
                i.selection(selection, "target.selection");
                i.context(*context, "target.context");
            }
        }
        i.into_vec()
    }

    fn describe(&self, p: &DiscardParams) -> Message {
        match &p.target {
            DiscardTarget::Hunks { selection, .. } => Message::new(
                "local.discard.describeLines",
                format!("Discard lines of {}", selection.path),
            )
            .with_param("path", selection.path.as_str()),
            DiscardTarget::Paths { .. } => {
                Message::new("local.discard.describe", "Discard changes")
            }
        }
    }

    fn touches(&self, p: &DiscardParams) -> Vec<ChangeArea> {
        if p.staged {
            vec![ChangeArea::Index, ChangeArea::Worktree]
        } else {
            vec![ChangeArea::Worktree]
        }
    }

    fn refs_touched(&self, _p: &DiscardParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, p: &DiscardParams) -> Option<Vec<Pathspec>> {
        Some(discard_scope(p))
    }

    fn discards_ignored(&self, p: &DiscardParams) -> bool {
        p.untracked && p.ignored
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a DiscardParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let repo = ctx.info();
            let o = ctx.call_options();
            if repo.worktree.is_none() {
                return Err(local_error(
                    ErrorCode::PreconditionFailed,
                    "local.bareRepository",
                    "The repository has no worktree.",
                ));
            }
            if let DiscardTarget::Hunks { selection, context } = &p.target {
                let patch =
                    build_selection_patch(ctx, selection, *context, PatchMode::Discard, None)
                        .await?;
                return ctx
                    .engine
                    .working_tree
                    .apply_patch(
                        repo,
                        &patch,
                        &ApplyPatchOptions {
                            index: false,
                            worktree: true,
                            reverse: true,
                            check: false,
                        },
                        &o,
                    )
                    .await;
            }
            let scope = discard_scope(p);
            let st = ctx
                .engine
                .status
                .status(
                    repo,
                    &StatusOptions {
                        untracked: UntrackedMode::All,
                        ignored: p.untracked && p.ignored,
                        paths: scope,
                    },
                    &o,
                )
                .await?;
            let tracked: Vec<Pathspec> = st
                .entries
                .iter()
                .filter(|e| e.index != StatusCode::Untracked && e.index != StatusCode::Ignored)
                .filter(|e| {
                    e.worktree != StatusCode::Unmodified
                        || (p.staged && e.index != StatusCode::Unmodified)
                })
                .map(|e| Pathspec::new(e.path.as_str()))
                .collect();
            // Staged additions (index `A`) have nothing to go back to: unstage, then delete as
            // untracked.
            let added: Vec<Pathspec> = st
                .entries
                .iter()
                .filter(|e| p.staged && e.index == StatusCode::Added)
                .map(|e| Pathspec::new(e.path.as_str()))
                .collect();
            if !added.is_empty() {
                ctx.engine
                    .working_tree
                    .unstage(repo, &PathSelection::Paths(added.clone()), &o)
                    .await?;
            }
            let added_paths: HashSet<&str> = added.iter().map(|a| a.path.as_str()).collect();
            let restorable: Vec<Pathspec> = tracked
                .iter()
                .filter(|t| !added_paths.contains(t.path.as_str()))
                .cloned()
                .collect();
            if !restorable.is_empty() {
                ctx.engine
                    .working_tree
                    .discard(
                        repo,
                        &restorable,
                        &PathSides {
                            staged: p.staged,
                            worktree: true,
                        },
                        &o,
                    )
                    .await?;
            }
            if p.untracked || !added.is_empty() {
                let mut victims: Vec<Pathspec> = if p.untracked {
                    st.entries
                        .iter()
                        .filter(|e| {
                            e.index == StatusCode::Untracked
                                || (p.ignored && e.index == StatusCode::Ignored)
                        })
                        .map(|e| Pathspec::new(e.path.as_str()))
                        .collect()
                } else {
                    Vec::new()
                };
                victims.extend(added);
                if !victims.is_empty() {
                    ctx.engine
                        .working_tree
                        .clean(
                            repo,
                            Some(&victims),
                            &CleanOptions {
                                directories: true,
                                ignored: p.untracked && p.ignored,
                                dry_run: false,
                            },
                            &o,
                        )
                        .await?;
                }
            }
            Ok(())
        })
    }
}

/// `clean`: deletes untracked (and with `ignored`, ignored) files, backed up first.
pub(crate) struct CleanHandler;

impl CommandHandler for CleanHandler {
    type Params = CleanParams;
    type Output = Vec<String>;

    local_meta!("clean");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &CleanParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        if let Some(paths) = &p.paths {
            i.rel_paths(paths, 1, usize::MAX, "paths");
        }
        i.into_vec()
    }

    fn describe(&self, p: &CleanParams) -> Message {
        if p.ignored {
            Message::new(
                "local.clean.describeIgnored",
                "Delete untracked and ignored files",
            )
        } else {
            Message::new("local.clean.describe", "Delete untracked files")
        }
    }

    fn touches(&self, _p: &CleanParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Worktree]
    }

    fn refs_touched(&self, _p: &CleanParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, p: &CleanParams) -> Option<Vec<Pathspec>> {
        Some(match &p.paths {
            None => vec![Pathspec::new(".")],
            Some(paths) => path_list(paths),
        })
    }

    fn discards_ignored(&self, p: &CleanParams) -> bool {
        p.ignored
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CleanParams,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(async move {
            let paths = p.paths.as_deref().map(path_list);
            let removed = ctx
                .engine
                .working_tree
                .clean(
                    ctx.info(),
                    paths.as_deref(),
                    &CleanOptions {
                        directories: p.directories,
                        ignored: p.ignored,
                        dry_run: false,
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(removed.iter().map(|r| r.as_str().to_owned()).collect())
        })
    }
}

/// Undo of commands that changed index and worktree files under `scope` without moving HEAD.
///
/// # Errors
///
/// `PreconditionFailed` when the backup was skipped; engine errors.
pub(crate) async fn undo_in_place(
    ctx: &CommandContext,
    snap: &RepoSnapshot,
    scope: &[Pathspec],
) -> Result<()> {
    check_backup(snap)?;
    restore_index(ctx, snap).await?;
    restore_worktree(ctx, snap, scope).await
}

/// `revertHunkFromCommit`: reverse-applies a selection of a commit's diff (F-045).
pub(crate) struct RevertHunkFromCommitHandler;

impl CommandHandler for RevertHunkFromCommitHandler {
    type Params = RevertHunkFromCommitParams;
    type Output = ();

    local_meta!("revertHunkFromCommit");

    fn validate(&self, p: &RevertHunkFromCommitParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.oid(&p.oid, "oid");
        i.selection(&p.selection, "selection");
        i.context(p.context, "context");
        i.into_vec()
    }

    fn describe(&self, p: &RevertHunkFromCommitParams) -> Message {
        Message::new(
            "local.revertHunk.describe",
            format!(
                "Revert lines of {} from {}",
                p.selection.path,
                short(&p.oid)
            ),
        )
        .with_param("path", p.selection.path.as_str())
        .with_param("oid", p.oid.as_str())
    }

    fn touches(&self, p: &RevertHunkFromCommitParams) -> Vec<ChangeArea> {
        if p.to_index {
            vec![ChangeArea::Index, ChangeArea::Worktree]
        } else {
            vec![ChangeArea::Worktree]
        }
    }

    fn refs_touched(&self, _p: &RevertHunkFromCommitParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, p: &RevertHunkFromCommitParams) -> Option<Vec<Pathspec>> {
        Some(vec![Pathspec::new(p.selection.path.as_str())])
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RevertHunkFromCommitParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let patch = build_selection_patch(
                ctx,
                &p.selection,
                p.context,
                PatchMode::Revert,
                Some(&p.oid),
            )
            .await?;
            refresh_for(ctx, p.to_index, true).await?;
            ctx.engine
                .working_tree
                .apply_patch(
                    ctx.info(),
                    &patch,
                    &ApplyPatchOptions {
                        index: p.to_index,
                        worktree: true,
                        reverse: true,
                        check: false,
                    },
                    &ctx.call_options(),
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
        p: &'a RevertHunkFromCommitParams,
        snap: &'a RepoSnapshot,
        _r: &'a (),
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            undo_in_place(ctx, snap, &[Pathspec::new(p.selection.path.as_str())]).await
        })
    }
}

/// `restoreFromCommit`: files as they were in a commit (F-046).
pub(crate) struct RestoreFromCommitHandler;

impl CommandHandler for RestoreFromCommitHandler {
    type Params = RestoreFromCommitParams;
    type Output = ();

    local_meta!("restoreFromCommit");

    fn validate(&self, p: &RestoreFromCommitParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.oid(&p.oid, "oid");
        i.rel_paths(&p.paths, 1, usize::MAX, "paths");
        i.into_vec()
    }

    fn describe(&self, p: &RestoreFromCommitParams) -> Message {
        Message::new(
            "local.restoreFromCommit.describe",
            format!("Restore {} file(s) from {}", p.paths.len(), short(&p.oid)),
        )
        .with_param("count", p.paths.len())
        .with_param("oid", p.oid.as_str())
    }

    fn touches(&self, p: &RestoreFromCommitParams) -> Vec<ChangeArea> {
        if p.staged {
            vec![ChangeArea::Index, ChangeArea::Worktree]
        } else {
            vec![ChangeArea::Worktree]
        }
    }

    fn refs_touched(&self, _p: &RestoreFromCommitParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, p: &RestoreFromCommitParams) -> Option<Vec<Pathspec>> {
        Some(path_list(&p.paths))
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RestoreFromCommitParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            ctx.engine
                .working_tree
                .restore(
                    ctx.info(),
                    &rev(&p.oid)?,
                    &path_list(&p.paths),
                    &PathSides {
                        staged: p.staged,
                        worktree: true,
                    },
                    &ctx.call_options(),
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
        p: &'a RestoreFromCommitParams,
        snap: &'a RepoSnapshot,
        _r: &'a (),
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { undo_in_place(ctx, snap, &path_list(&p.paths)).await })
    }
}

/// The staging handlers.
pub(crate) fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(StagePathsHandler { stage: true }),
        Arc::new(StagePathsHandler { stage: false }),
        Arc::new(StageHunksHandler { stage: true }),
        Arc::new(StageHunksHandler { stage: false }),
        Arc::new(ApplyPatchHandler),
        Arc::new(DiscardHandler),
        Arc::new(CleanHandler),
        Arc::new(RevertHunkFromCommitHandler),
        Arc::new(RestoreFromCommitHandler),
    ]
}
