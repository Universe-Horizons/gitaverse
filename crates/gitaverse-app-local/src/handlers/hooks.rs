//! Hooks management (F-065): `core.hooksPath` and enabling/disabling single hooks. Undo puts the
//! previous state back, refusing when it changed since. Port of `local/handlers/hooks.ts`.

use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, CommandContext, CommandEngine, CommandHandler,
    ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, ConfigScope, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::Pathspec;

use crate::support::{Issues, js_trim, local_error, undo_conflict};
use crate::types::{HooksEnabledParams, HooksEnabledResult, HooksPathParams, HooksPathResult};

/// The config key of the hooks directory (as `git config --list` prints it).
pub(crate) const HOOKS_PATH_KEY: &str = "core.hookspath";

/// The `core.hooksPath` value in the repository's local config (`None`: not set there).
pub(crate) async fn local_hooks_path(
    engine: &CommandEngine,
    repo: &RepositoryInfo,
    o: &CallOptions,
) -> Result<Option<String>> {
    let listed = engine.config.list(Some(repo), o).await?;
    Ok(listed
        .into_iter()
        .filter(|e| e.scope == ConfigScope::Local && e.key.to_lowercase() == HOOKS_PATH_KEY)
        .map(|e| e.value)
        .next_back())
}

async fn write_hooks_path(
    ctx: &CommandContext,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<()> {
    if from == to {
        return Ok(());
    }
    let o = ctx.call_options();
    match to {
        None => {
            ctx.engine
                .config
                .unset(
                    ctx.info(),
                    "core.hooksPath",
                    gitaverse_ports::ConfigScope::Local,
                    &o,
                )
                .await
        }
        Some(to) => {
            ctx.engine
                .config
                .set(
                    ctx.info(),
                    "core.hooksPath",
                    to,
                    gitaverse_ports::ConfigScope::Local,
                    &o,
                )
                .await
        }
    }
}

async fn swap_hooks_path(
    ctx: &CommandContext,
    expected: Option<&str>,
    next: Option<&str>,
) -> Result<()> {
    let now = local_hooks_path(&ctx.engine, ctx.info(), &ctx.call_options()).await?;
    if now.as_deref() != expected {
        return Err(undo_conflict("config").with_detail("key", HOOKS_PATH_KEY));
    }
    write_hooks_path(ctx, expected, next).await
}

/// `hooks.setHooksPath` (local config); `None` goes back to `.git/hooks`.
pub(crate) struct HooksSetPathHandler;

impl CommandHandler for HooksSetPathHandler {
    type Params = HooksPathParams;
    type Output = HooksPathResult;

    local_meta!("hooks.setHooksPath");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &HooksPathParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        if let Some(path) = &p.path
            && i.short_text(path, "path")
        {
            i.check(
                !path.is_empty() && js_trim(path) == path,
                "path",
                "a path without edge spaces",
            );
        }
        i.into_vec()
    }

    fn describe(&self, p: &HooksPathParams) -> Message {
        match &p.path {
            None => Message::new(
                "local.hooks.resetPath.describe",
                "Use the default hooks directory",
            ),
            Some(path) => Message::new(
                "local.hooks.setPath.describe",
                format!("Use hooks from {path}"),
            )
            .with_param("path", path.as_str()),
        }
    }

    fn touches(&self, _p: &HooksPathParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &HooksPathParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &HooksPathParams) -> Option<Vec<Pathspec>> {
        None
    }

    no_preconditions!();

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a HooksPathParams,
    ) -> BoxFuture<'a, Result<HooksPathResult>> {
        Box::pin(async move {
            let previous = local_hooks_path(&ctx.engine, ctx.info(), &ctx.call_options()).await?;
            write_hooks_path(ctx, previous.as_deref(), p.path.as_deref()).await?;
            Ok(HooksPathResult {
                previous,
                path: p.path.clone(),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a HooksPathParams,
        _snap: &'a RepoSnapshot,
        r: &'a HooksPathResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(swap_hooks_path(
            ctx,
            r.path.as_deref(),
            r.previous.as_deref(),
        ))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a HooksPathParams,
        _snap: &'a RepoSnapshot,
        r: &'a HooksPathResult,
    ) -> BoxFuture<'a, Result<HooksPathResult>> {
        Box::pin(async move {
            swap_hooks_path(ctx, r.previous.as_deref(), r.path.as_deref()).await?;
            Ok(r.clone())
        })
    }
}

/// `^[A-Za-z0-9][A-Za-z0-9._-]*$` and not `*.sample`.
fn is_hook_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !s.ends_with(".sample")
}

async fn hook_state(ctx: &CommandContext, name: &str) -> Result<bool> {
    let listed = ctx
        .engine
        .hooks
        .list(ctx.info(), &ctx.call_options())
        .await?;
    listed
        .iter()
        .find(|h| h.name == name)
        .map(|h| h.enabled)
        .ok_or_else(|| {
            local_error(ErrorCode::NotFound, "local.hooks.missing", "No such hook.")
                .with_detail("name", name)
        })
}

async fn swap_enabled(ctx: &CommandContext, name: &str, expected: bool, next: bool) -> Result<()> {
    if expected == next {
        return Ok(());
    }
    if hook_state(ctx, name).await? != expected {
        return Err(undo_conflict("hook").with_detail("name", name));
    }
    ctx.engine
        .hooks
        .set_enabled(ctx.info(), name, next, &ctx.call_options())
        .await
}

/// `hooks.setEnabled`: renames the hook to or from `<name>.sample`.
pub(crate) struct HooksSetEnabledHandler;

impl CommandHandler for HooksSetEnabledHandler {
    type Params = HooksEnabledParams;
    type Output = HooksEnabledResult;

    local_meta!("hooks.setEnabled");

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &HooksEnabledParams) -> Vec<ParamIssue> {
        let mut i = Issues::new();
        if i.length(&p.name, 1, 255, "name") {
            i.check(is_hook_name(&p.name), "name", "a hook name");
        }
        i.into_vec()
    }

    fn describe(&self, p: &HooksEnabledParams) -> Message {
        if p.enabled {
            Message::new(
                "local.hooks.enable.describe",
                format!("Enable hook {}", p.name),
            )
        } else {
            Message::new(
                "local.hooks.disable.describe",
                format!("Disable hook {}", p.name),
            )
        }
        .with_param("name", p.name.as_str())
    }

    fn touches(&self, _p: &HooksEnabledParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config]
    }

    fn refs_touched(&self, _p: &HooksEnabledParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _p: &HooksEnabledParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a HooksEnabledParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            hook_state(ctx, &p.name).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a HooksEnabledParams,
    ) -> BoxFuture<'a, Result<HooksEnabledResult>> {
        Box::pin(async move {
            let was = hook_state(ctx, &p.name).await?;
            if was != p.enabled {
                ctx.engine
                    .hooks
                    .set_enabled(ctx.info(), &p.name, p.enabled, &ctx.call_options())
                    .await?;
            }
            Ok(HooksEnabledResult {
                name: p.name.clone(),
                was_enabled: was,
                enabled: p.enabled,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a HooksEnabledParams,
        _snap: &'a RepoSnapshot,
        r: &'a HooksEnabledResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(swap_enabled(ctx, &r.name, r.enabled, r.was_enabled))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a HooksEnabledParams,
        _snap: &'a RepoSnapshot,
        r: &'a HooksEnabledResult,
    ) -> BoxFuture<'a, Result<HooksEnabledResult>> {
        Box::pin(async move {
            swap_enabled(ctx, &r.name, r.was_enabled, r.enabled).await?;
            Ok(r.clone())
        })
    }
}

/// The hooks handlers.
pub(crate) fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(HooksSetPathHandler),
        Arc::new(HooksSetEnabledHandler),
    ]
}

#[cfg(test)]
mod tests {
    use super::is_hook_name;

    #[test]
    fn hook_names_follow_the_typescript_pattern() {
        assert!(is_hook_name("pre-commit"));
        assert!(is_hook_name("a.b_c"));
        assert!(!is_hook_name("-x"));
        assert!(!is_hook_name("pre-commit.sample"));
        assert!(!is_hook_name("a/b"));
        assert!(!is_hook_name(""));
    }
}
