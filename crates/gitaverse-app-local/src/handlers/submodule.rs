//! Submodule commands (F-067): add, init, update, remove. Undo restores `.gitmodules`, the index
//! and the submodule configuration; submodule working directories are not restored (a removed
//! submodule comes back as a fresh clone checked out at the recorded commit). Port of
//! `local/handlers/submodule.ts`.

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_app_commands::{
    AnyCommandHandler, CommandContext, CommandHandler, ParamIssue, RefsTouched, RepoSnapshot,
    Warning,
};
use gitaverse_domain::{ChangeArea, RepoRelativePath, Submodule, SubmoduleState};
use gitaverse_kernel::{BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{Pathspec, SubmoduleAddOptions, SubmoduleUpdateOptions};

use crate::support::{Issues, js_trim, local_error, local_fail, must, undo_conflict};
use crate::types::{
    InitializedSubmodule, SubmoduleAddParams, SubmoduleInitParams, SubmoduleInitResult,
    SubmoduleRemoveParams, SubmoduleResult, SubmoduleUpdateParams,
};
use crate::undo::{check_backup, restore_index, restore_worktree};

fn gitmodules() -> Vec<Pathspec> {
    vec![Pathspec::new(".gitmodules")]
}

fn rel(path: &str) -> Result<RepoRelativePath> {
    must(RepoRelativePath::parse(path.trim_end_matches('/')))
}

async fn list_submodules(ctx: &CommandContext) -> Result<Vec<Submodule>> {
    ctx.engine
        .submodule
        .list(ctx.info(), &ctx.call_options())
        .await
}

async fn submodule_at(ctx: &CommandContext, path: &str) -> Result<Submodule> {
    let want = path.trim_end_matches('/');
    list_submodules(ctx)
        .await?
        .into_iter()
        .find(|s| s.path.as_str() == want)
        .ok_or_else(|| {
            local_error(
                ErrorCode::NotFound,
                "local.submodule.missing",
                "No such submodule.",
            )
            .with_detail("path", path)
        })
}

fn submodule_conflict(path: &str) -> gitaverse_kernel::AppError {
    undo_conflict("submodule").with_detail("path", path)
}

/// The clone URL git uses for `sub`: the local config, else `.gitmodules`.
async fn url_of(ctx: &CommandContext, sub: &Submodule) -> Result<Option<String>> {
    let configured = ctx
        .engine
        .config
        .get(
            ctx.info(),
            &format!("submodule.{}.url", sub.name),
            &ctx.call_options(),
        )
        .await?;
    Ok(configured.or_else(|| sub.url.clone()))
}

/// After removing or re-adding: the index and `.gitmodules` as in the snapshot.
async fn restore_modules(ctx: &CommandContext, snap: &RepoSnapshot) -> Result<()> {
    restore_index(ctx, snap).await?;
    restore_worktree(ctx, snap, &gitmodules()).await
}

fn check_url(i: &mut Issues, url: &str) {
    if i.length(url, 1, 4096, "url") {
        i.check(
            !url.starts_with('-') && js_trim(url) == url && !url.contains('\0'),
            "url",
            "a URL or path",
        );
    }
}

fn check_option_text(i: &mut Issues, s: &str, path: &str, what: &str) {
    if i.short_text(s, path) {
        i.check(!s.is_empty() && !s.starts_with('-'), path, what);
    }
}

/// `submodule.add`. Undo removes it again and restores `.gitmodules` and the index.
pub(crate) struct SubmoduleAddHandler;

impl CommandHandler for SubmoduleAddHandler {
    type Params = SubmoduleAddParams;
    type Output = SubmoduleResult;

    local_meta!("submodule.add");

    fn validate(&self, p: &SubmoduleAddParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        check_url(&mut i, &p.url);
        i.rel_path(&p.path, "path");
        if let Some(n) = &p.name {
            check_option_text(&mut i, n, "name", "a name");
        }
        if let Some(b) = &p.branch {
            check_option_text(&mut i, b, "branch", "a branch");
        }
        i.into_vec()
    }

    fn describe(&self, p: &SubmoduleAddParams) -> Message {
        Message::new(
            "local.submodule.add.describe",
            format!("Add submodule {}", p.path),
        )
        .with_param("path", p.path.as_str())
    }

    fn touches(&self, _p: &SubmoduleAddParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Index, ChangeArea::Worktree, ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &SubmoduleAddParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SubmoduleAddParams) -> Option<Vec<Pathspec>> {
        Some(gitmodules())
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SubmoduleAddParams,
    ) -> BoxFuture<'a, Result<SubmoduleResult>> {
        Box::pin(async move {
            let added = ctx
                .engine
                .submodule
                .add(
                    ctx.info(),
                    &SubmoduleAddOptions {
                        url: p.url.clone(),
                        path: rel(&p.path)?,
                        name: p.name.clone(),
                        branch: p.branch.clone(),
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(SubmoduleResult {
                name: added.name,
                path: added.path.as_str().to_owned(),
                url: Some(p.url.clone()),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SubmoduleAddParams,
        snap: &'a RepoSnapshot,
        r: &'a SubmoduleResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            check_backup(snap)?;
            match submodule_at(ctx, &r.path).await {
                Err(e) if e.code() == ErrorCode::NotFound => {
                    return Err(submodule_conflict(&r.path));
                }
                other => other?,
            };
            ctx.engine
                .submodule
                .remove(ctx.info(), &rel(&r.path)?, &ctx.call_options())
                .await?;
            restore_modules(ctx, snap).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SubmoduleAddParams,
        _snap: &'a RepoSnapshot,
        r: &'a SubmoduleResult,
    ) -> BoxFuture<'a, Result<SubmoduleResult>> {
        Box::pin(async move {
            if list_submodules(ctx)
                .await?
                .iter()
                .any(|s| s.path.as_str() == r.path)
            {
                return Err(submodule_conflict(&r.path));
            }
            self.execute(ctx, p).await?;
            Ok(r.clone())
        })
    }
}

fn selected(subs: Vec<Submodule>, paths: Option<&[String]>) -> Vec<Submodule> {
    let Some(paths) = paths else {
        return subs;
    };
    let want: HashSet<&str> = paths.iter().map(|p| p.trim_end_matches('/')).collect();
    subs.into_iter()
        .filter(|s| want.contains(s.path.as_str()))
        .collect()
}

async fn unset_if_set(ctx: &CommandContext, key: &str) -> Result<()> {
    let o = ctx.call_options();
    if ctx.engine.config.get(ctx.info(), key, &o).await?.is_none() {
        return Ok(());
    }
    ctx.engine
        .config
        .unset(ctx.info(), key, gitaverse_ports::ConfigScope::Local, &o)
        .await
}

fn rel_paths(paths: &[String]) -> Result<Vec<RepoRelativePath>> {
    paths.iter().map(|p| rel(p)).collect()
}

/// `submodule.init`: registers URLs in the local config; undo unregisters what it added.
pub(crate) struct SubmoduleInitHandler;

impl CommandHandler for SubmoduleInitHandler {
    type Params = SubmoduleInitParams;
    type Output = SubmoduleInitResult;

    local_meta!("submodule.init");

    fn validate(&self, p: &SubmoduleInitParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        if let Some(paths) = &p.paths {
            i.rel_paths(paths, 1, usize::MAX, "paths");
        }
        i.into_vec()
    }

    fn describe(&self, _p: &SubmoduleInitParams) -> Message {
        Message::new("local.submodule.init.describe", "Initialise submodules")
    }

    fn touches(&self, _p: &SubmoduleInitParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &SubmoduleInitParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SubmoduleInitParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SubmoduleInitParams,
    ) -> BoxFuture<'a, Result<SubmoduleInitResult>> {
        Box::pin(async move {
            let before = list_submodules(ctx).await?;
            let fresh: Vec<InitializedSubmodule> = selected(before, p.paths.as_deref())
                .into_iter()
                .filter(|s| s.state == SubmoduleState::Uninitialized)
                .map(|s| InitializedSubmodule {
                    name: s.name,
                    path: s.path.as_str().to_owned(),
                })
                .collect();
            let paths = p.paths.as_deref().map(rel_paths).transpose()?;
            ctx.engine
                .submodule
                .init(ctx.info(), paths.as_deref(), &ctx.call_options())
                .await?;
            Ok(SubmoduleInitResult { initialized: fresh })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SubmoduleInitParams,
        _snap: &'a RepoSnapshot,
        r: &'a SubmoduleInitResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            for s in &r.initialized {
                for key in [
                    format!("submodule.{}.url", s.name),
                    format!("submodule.{}.active", s.name),
                ] {
                    unset_if_set(ctx, &key).await?;
                }
            }
            Ok(())
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SubmoduleInitParams,
        _snap: &'a RepoSnapshot,
        r: &'a SubmoduleInitResult,
    ) -> BoxFuture<'a, Result<SubmoduleInitResult>> {
        Box::pin(async move {
            if r.initialized.is_empty() {
                return Ok(r.clone());
            }
            let paths = r
                .initialized
                .iter()
                .map(|s| rel(&s.path))
                .collect::<Result<Vec<_>>>()?;
            ctx.engine
                .submodule
                .init(ctx.info(), Some(&paths), &ctx.call_options())
                .await?;
            Ok(r.clone())
        })
    }
}

/// `submodule.update`: not undoable (submodule checkouts are not snapshotted).
pub(crate) struct SubmoduleUpdateHandler;

impl CommandHandler for SubmoduleUpdateHandler {
    type Params = SubmoduleUpdateParams;
    type Output = ();

    local_meta!("submodule.update", false, Cooperative);

    fn validate(&self, p: &SubmoduleUpdateParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        if let Some(paths) = &p.paths {
            i.rel_paths(paths, 1, usize::MAX, "paths");
        }
        i.into_vec()
    }

    fn describe(&self, _p: &SubmoduleUpdateParams) -> Message {
        Message::new("local.submodule.update.describe", "Update submodules")
    }

    fn touches(&self, _p: &SubmoduleUpdateParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Worktree, ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &SubmoduleUpdateParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SubmoduleUpdateParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SubmoduleUpdateParams,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            ctx.engine
                .submodule
                .update(
                    ctx.info(),
                    &SubmoduleUpdateOptions {
                        paths: p
                            .paths
                            .as_deref()
                            .map(rel_paths)
                            .transpose()?
                            .unwrap_or_default(),
                        init: p.init,
                        recursive: p.recursive,
                    },
                    &ctx.call_options(),
                )
                .await
        })
    }
}

/// `submodule.remove`: deinit, remove the files and clean `.gitmodules`/config. Undo clones it
/// again, restores index and `.gitmodules` and checks the recorded commit out.
pub(crate) struct SubmoduleRemoveHandler;

impl CommandHandler for SubmoduleRemoveHandler {
    type Params = SubmoduleRemoveParams;
    type Output = SubmoduleResult;

    local_meta!("submodule.remove");

    fn validate(&self, p: &SubmoduleRemoveParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        i.rel_path(&p.path, "path");
        i.into_vec()
    }

    fn describe(&self, p: &SubmoduleRemoveParams) -> Message {
        Message::new(
            "local.submodule.remove.describe",
            format!("Remove submodule {}", p.path),
        )
        .with_param("path", p.path.as_str())
    }

    fn touches(&self, _p: &SubmoduleRemoveParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Index, ChangeArea::Worktree, ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &SubmoduleRemoveParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &SubmoduleRemoveParams) -> Option<Vec<Pathspec>> {
        Some(gitmodules())
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SubmoduleRemoveParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            submodule_at(ctx, &p.path).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a SubmoduleRemoveParams,
    ) -> BoxFuture<'a, Result<SubmoduleResult>> {
        Box::pin(async move {
            let sub = submodule_at(ctx, &p.path).await?;
            let url = url_of(ctx, &sub).await?;
            ctx.engine
                .submodule
                .remove(ctx.info(), &rel(&p.path)?, &ctx.call_options())
                .await?;
            Ok(SubmoduleResult {
                name: sub.name,
                path: sub.path.as_str().to_owned(),
                url,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a SubmoduleRemoveParams,
        snap: &'a RepoSnapshot,
        r: &'a SubmoduleResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let Some(url) = &r.url else {
                return local_fail(
                    ErrorCode::Unsupported,
                    "local.submodule.noUrl",
                    "The submodule had no URL to clone it again from.",
                );
            };
            check_backup(snap)?;
            if list_submodules(ctx)
                .await?
                .iter()
                .any(|s| s.path.as_str() == r.path)
            {
                return Err(submodule_conflict(&r.path));
            }
            let path = rel(&r.path)?;
            ctx.engine
                .submodule
                .add(
                    ctx.info(),
                    &SubmoduleAddOptions {
                        url: url.clone(),
                        path: path.clone(),
                        name: Some(r.name.clone()),
                        branch: None,
                    },
                    &ctx.call_options(),
                )
                .await?;
            restore_modules(ctx, snap).await?;
            ctx.engine
                .submodule
                .update(
                    ctx.info(),
                    &SubmoduleUpdateOptions {
                        paths: vec![path],
                        init: true,
                        recursive: false,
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
        _p: &'a SubmoduleRemoveParams,
        _snap: &'a RepoSnapshot,
        r: &'a SubmoduleResult,
    ) -> BoxFuture<'a, Result<SubmoduleResult>> {
        Box::pin(async move {
            match submodule_at(ctx, &r.path).await {
                Err(e) if e.code() == ErrorCode::NotFound => {
                    return Err(submodule_conflict(&r.path));
                }
                other => other?,
            };
            ctx.engine
                .submodule
                .remove(ctx.info(), &rel(&r.path)?, &ctx.call_options())
                .await?;
            Ok(r.clone())
        })
    }
}

/// The submodule handlers.
pub(crate) fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(SubmoduleAddHandler),
        Arc::new(SubmoduleInitHandler),
        Arc::new(SubmoduleUpdateHandler),
        Arc::new(SubmoduleRemoveHandler),
    ]
}
