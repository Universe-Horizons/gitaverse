//! Gitflow (F-069): `gitflow.init` (config + missing main/develop branches), `gitflow.start`
//! (prefixed branch from its base, checked out) and `gitflow.finish` (features and bugfixes:
//! merge `--no-ff` into develop; releases and hotfixes: into main, tag it, then merge the tag
//! into develop as git-flow AVH does; then delete the branch). Finishing is all-or-nothing:
//! when a step fails or stops on conflicts, every ref and HEAD go back to where they were and
//! the error (`Conflict` with the step and paths) is returned. Undoing a start checks the old
//! branch out again and deletes the new one (Rust addition: TS used the default undo, which
//! points HEAD back without checking files out). Port of `rewrite/handlers/gitflow.ts`.

use std::collections::BTreeMap;

use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandContext, CommandHandler, ParamIssue, RefsTouched,
    RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, ConfigScope, RefName, UntrackedMode};
use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{
    BranchCreateOptions, BranchDeleteOptions, CheckoutOptions, CheckoutTarget, FastForwardMode,
    MergeOptions, MergeOutcome, Pathspec, ResetMode, ResetOptions, SequenceOutcome, StatusOptions,
    TagCreateOptions,
};

use super::common::{Issues, RewriteHandlerDeps, ports_for};
use crate::internal::gitflow::{
    gitflow_base, gitflow_finish_targets, gitflow_keys, gitflow_tags, gitflow_values,
    read_gitflow_config,
};
use crate::internal::refs::{Direction, RefMap, apply_ref_changes, local_refs, ref_changes};
use crate::internal::support::{
    born_head, branch_ref, head_record, is_message, is_rev, js_len, need_worktree, read_head, rev,
    rewrite_error, short_ref, tag_ref, undo_conflict,
};
use crate::ports::RewritePorts;
use crate::types::{
    GitflowConfig, GitflowFinishParams, GitflowFinishResult, GitflowInitParams, GitflowInitResult,
    GitflowKind, GitflowStartParams, GitflowStartResult, RewriteHead, RewriteRefChange,
};

fn is_prefix(s: &str) -> bool {
    js_len(s) <= 200 && (s.is_empty() || RefName::parse(&format!("refs/heads/{s}x")).is_ok())
}

fn is_branch_name(s: &str) -> bool {
    (1..=200).contains(&js_len(s)) && branch_ref(s).is_ok()
}

fn is_tag_prefix(s: &str) -> bool {
    js_len(s) <= 200 && (s.is_empty() || RefName::parse(&format!("refs/tags/{s}1")).is_ok())
}

/// The issues of a configuration (TS `configSchema`), paths prefixed with `at`.
fn config_issues(cfg: &GitflowConfig, at: &str, i: &mut Issues) {
    i.check(
        is_branch_name(&cfg.main),
        &format!("{at}main"),
        "a valid branch name",
    );
    i.check(
        is_branch_name(&cfg.develop),
        &format!("{at}develop"),
        "a valid branch name",
    );
    for k in crate::internal::gitflow::GITFLOW_KINDS {
        i.check(
            is_prefix(cfg.prefixes.get(k)),
            &format!("{at}prefixes.{}", k.as_str()),
            "a valid branch name prefix",
        );
    }
    i.check(
        is_tag_prefix(&cfg.version_tag_prefix),
        &format!("{at}versionTagPrefix"),
        "a valid tag prefix",
    );
}

fn not_initialised() -> AppError {
    rewrite_error(
        ErrorCode::PreconditionFailed,
        "rewrite.gitflow.notInitialized",
        "Gitflow is not set up in this repository.",
    )
}

/// The repository's gitflow configuration, checked like `gitflow.init` checks it: the values
/// come from git config (possibly edited by hand) and become revisions and ref names, so a
/// value that is not a valid branch name or prefix (`-x`, `a b`) is `PreconditionFailed`.
async fn config(ctx: &CommandContext) -> Result<GitflowConfig> {
    let Some(cfg) =
        read_gitflow_config(&*ctx.engine.config, ctx.info(), &ctx.call_options()).await?
    else {
        return Err(not_initialised());
    };
    let mut i = Issues::default();
    config_issues(&cfg, "", &mut i);
    if let Some(first) = i.0.first() {
        return Err(rewrite_error(
            ErrorCode::PreconditionFailed,
            "rewrite.gitflow.invalidConfig",
            "The gitflow configuration holds an invalid branch name or prefix.",
        )
        .with_detail("issue", first.path.as_str()));
    }
    Ok(cfg)
}

/// The full ref of a gitflow branch (`feature/x` → `refs/heads/feature/x`).
fn flow_branch(cfg: &GitflowConfig, kind: GitflowKind, name: &str) -> Result<RefName> {
    branch_ref(&format!("{}{name}", cfg.prefixes.get(kind)))
}

/// Local-scope values of the gitflow keys (`None` when unset there).
async fn local_values(ctx: &CommandContext) -> Result<BTreeMap<String, Option<String>>> {
    let entries = ctx
        .engine
        .config
        .list(Some(ctx.info()), &ctx.call_options())
        .await?;
    let mut out: BTreeMap<String, Option<String>> =
        gitflow_keys().into_iter().map(|k| (k, None)).collect();
    for e in entries {
        let key = e.key.to_lowercase();
        if e.scope == ConfigScope::Local
            && let Some(slot) = out.get_mut(&key)
        {
            *slot = Some(e.value);
        }
    }
    Ok(out)
}

async fn write_values(ctx: &CommandContext, values: &[(String, Option<String>)]) -> Result<()> {
    let opts = ctx.call_options();
    for (key, value) in values {
        match value {
            None => {
                ctx.engine
                    .config
                    .unset(ctx.info(), key, gitaverse_ports::ConfigScope::Local, &opts)
                    .await?;
            }
            Some(v) => {
                ctx.engine
                    .config
                    .set(
                        ctx.info(),
                        key,
                        v,
                        gitaverse_ports::ConfigScope::Local,
                        &opts,
                    )
                    .await?;
            }
        }
    }
    Ok(())
}

fn config_pairs(cfg: &GitflowConfig) -> Vec<(String, Option<String>)> {
    gitflow_values(cfg)
        .into_iter()
        .map(|(k, v)| (k, Some(v)))
        .collect()
}

fn previous_pairs(previous: &BTreeMap<String, Option<String>>) -> Vec<(String, Option<String>)> {
    previous
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Branches `gitflow.init` creates: main at HEAD when missing, develop at main when missing.
async fn create_branches(
    ctx: &CommandContext,
    cfg: &GitflowConfig,
) -> Result<Vec<RewriteRefChange>> {
    let head = born_head(ctx).await?;
    let refs = local_refs(ctx).await?;
    let main = branch_ref(&cfg.main)?;
    let develop = branch_ref(&cfg.develop)?;
    let mut created = Vec::new();
    let main_oid = refs
        .get(main.as_str())
        .cloned()
        .unwrap_or_else(|| head.oid.as_str().to_owned());
    if !refs.contains_key(main.as_str()) {
        created.push(RewriteRefChange {
            ref_name: main.as_str().to_owned(),
            before: None,
            after: Some(main_oid.clone()),
        });
    }
    if !refs.contains_key(develop.as_str()) && develop != main {
        created.push(RewriteRefChange {
            ref_name: develop.as_str().to_owned(),
            before: None,
            after: Some(main_oid),
        });
    }
    apply_ref_changes(ctx, &created, Direction::Redo, "gitaverse: gitflow init").await?;
    Ok(created)
}

/// The `gitflow.init` handler: writes the configuration and creates missing branches.
#[derive(Debug, Clone, Default)]
pub(crate) struct GitflowInitHandler;

impl CommandHandler for GitflowInitHandler {
    type Params = GitflowInitParams;
    type Output = GitflowInitResult;

    fn command_type(&self) -> &'static str {
        "gitflow.init"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn validate(&self, p: &GitflowInitParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        config_issues(&p.config, "config.", &mut i);
        i.0
    }

    fn describe(&self, _p: &GitflowInitParams) -> Message {
        Message::new("rewrite.gitflow.init", "Set up gitflow")
    }

    fn touches(&self, _p: &GitflowInitParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config, ChangeArea::Refs]
    }

    fn refs_touched(&self, _p: &GitflowInitParams) -> RefsTouched {
        RefsTouched::All
    }

    fn discards_worktree(&self, _p: &GitflowInitParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a GitflowInitParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            born_head(ctx).await?;
            if p.config.main == p.config.develop {
                return Err(rewrite_error(
                    ErrorCode::InvalidArgument,
                    "rewrite.gitflow.sameBranches",
                    "Main and develop must differ.",
                ));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a GitflowInitParams,
    ) -> BoxFuture<'a, Result<GitflowInitResult>> {
        Box::pin(async move {
            let previous = local_values(ctx).await?;
            let created = create_branches(ctx, &p.config).await?;
            let written = write_values(ctx, &config_pairs(&p.config)).await;
            if let Err(e) = written {
                if let Err(back) =
                    apply_ref_changes(ctx, &created, Direction::Undo, "gitaverse: rollback").await
                {
                    tracing::warn!(code = back.code().as_str(), "gitflow init rollback failed");
                }
                if let Err(restored) = write_values(ctx, &previous_pairs(&previous)).await {
                    tracing::warn!(
                        code = restored.code().as_str(),
                        "gitflow config rollback failed"
                    );
                }
                return Err(e);
            }
            Ok(GitflowInitResult { previous, created })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a GitflowInitParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a GitflowInitResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            apply_ref_changes(
                ctx,
                &r.created,
                Direction::Undo,
                "gitaverse: undo gitflow init",
            )
            .await?;
            write_values(ctx, &previous_pairs(&r.previous)).await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a GitflowInitParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a GitflowInitResult,
    ) -> BoxFuture<'a, Result<GitflowInitResult>> {
        Box::pin(async move {
            apply_ref_changes(
                ctx,
                &r.created,
                Direction::Redo,
                "gitaverse: redo gitflow init",
            )
            .await?;
            write_values(ctx, &config_pairs(&p.config)).await?;
            Ok(r.clone())
        })
    }
}

/// The `gitflow.start` handler: a prefixed branch from its base, checked out.
#[derive(Debug, Clone, Default)]
pub(crate) struct GitflowStartHandler;

impl CommandHandler for GitflowStartHandler {
    type Params = GitflowStartParams;
    type Output = GitflowStartResult;

    fn command_type(&self) -> &'static str {
        "gitflow.start"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Local
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn validate(&self, p: &GitflowStartParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        i.check(
            (1..=200).contains(&js_len(&p.name)),
            "name",
            "1 to 200 characters",
        );
        if let Some(base) = &p.base {
            i.check(is_rev(base) && !base.starts_with('-'), "base", "a revision");
        }
        i.0
    }

    fn describe(&self, p: &GitflowStartParams) -> Message {
        Message::new(
            "rewrite.gitflow.start",
            format!("Start {} {}", p.kind.as_str(), p.name),
        )
        .with_param("kind", p.kind.as_str())
        .with_param("name", p.name.clone())
    }

    fn touches(&self, _p: &GitflowStartParams) -> Vec<ChangeArea> {
        vec![
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Index,
            ChangeArea::Worktree,
        ]
    }

    fn refs_touched(&self, _p: &GitflowStartParams) -> RefsTouched {
        RefsTouched::All
    }

    fn discards_worktree(&self, _p: &GitflowStartParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a GitflowStartParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            need_worktree(ctx.info())?;
            let cfg = config(ctx).await?;
            let r = flow_branch(&cfg, p.kind, &p.name)?;
            let refs = local_refs(ctx).await?;
            if refs.contains_key(r.as_str()) {
                return Err(rewrite_error(
                    ErrorCode::PreconditionFailed,
                    "rewrite.gitflow.exists",
                    "The branch already exists.",
                )
                .with_detail("branch", r.as_str()));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a GitflowStartParams,
    ) -> BoxFuture<'a, Result<GitflowStartResult>> {
        Box::pin(async move {
            let cfg = config(ctx).await?;
            let r = flow_branch(&cfg, p.kind, &p.name)?;
            let pre = read_head(ctx).await?;
            let base = p
                .base
                .as_deref()
                .unwrap_or_else(|| gitflow_base(&cfg, p.kind));
            let created = ctx
                .engine
                .branch
                .create(
                    ctx.info(),
                    &BranchCreateOptions {
                        name: r,
                        start_point: Some(rev(base)?),
                        checkout: true,
                        track: None,
                        force: false,
                    },
                    &ctx.call_options(),
                )
                .await?;
            Ok(GitflowStartResult {
                branch: created.name.into_string(),
                oid: created.oid.into_string(),
                pre: head_record(&pre),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    /// The default undo would point HEAD back with `symbolic-ref` and leave the base's files
    /// in the worktree, so the old branch is checked out (local changes carried, a conflicting
    /// one refuses) and the new branch deleted with compare-and-swap.
    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a GitflowStartParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a GitflowStartResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let started = started_head(r);
            if head_now(ctx).await? != started {
                return Err(undo_conflict("head"));
            }
            checkout(ctx, &r.pre).await?;
            let change = started_change(r);
            let reason = "gitaverse: undo gitflow start";
            if let Err(e) = apply_ref_changes(ctx, &change, Direction::Undo, reason).await {
                if let Err(back) = checkout(ctx, &started).await {
                    tracing::warn!(
                        code = back.code().as_str(),
                        "undo: HEAD could not be put back"
                    );
                }
                return Err(e);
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
        _p: &'a GitflowStartParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a GitflowStartResult,
    ) -> BoxFuture<'a, Result<GitflowStartResult>> {
        Box::pin(async move {
            if head_now(ctx).await? != r.pre {
                return Err(undo_conflict("head"));
            }
            let change = started_change(r);
            apply_ref_changes(
                ctx,
                &change,
                Direction::Redo,
                "gitaverse: redo gitflow start",
            )
            .await?;
            if let Err(e) = checkout(ctx, &started_head(r)).await {
                let reason = "gitaverse: redo gitflow start (rollback)";
                if let Err(back) = apply_ref_changes(ctx, &change, Direction::Undo, reason).await {
                    tracing::warn!(
                        code = back.code().as_str(),
                        "redo: branch could not be removed"
                    );
                }
                return Err(e);
            }
            Ok(r.clone())
        })
    }
}

/// HEAD as `gitflow.start` left it: on the new branch, at its start commit.
fn started_head(r: &GitflowStartResult) -> RewriteHead {
    RewriteHead {
        ref_name: Some(r.branch.clone()),
        oid: Some(r.oid.clone()),
    }
}

/// The creation of the started branch, as a ref change.
fn started_change(r: &GitflowStartResult) -> [RewriteRefChange; 1] {
    [RewriteRefChange {
        ref_name: r.branch.clone(),
        before: None,
        after: Some(r.oid.clone()),
    }]
}

/// Reads the current HEAD as a record.
async fn head_now(ctx: &CommandContext) -> Result<RewriteHead> {
    Ok(head_record(&read_head(ctx).await?))
}

/// Checks out a branch (or a detached commit) when HEAD is not there yet.
async fn checkout(ctx: &CommandContext, rec: &RewriteHead) -> Result<()> {
    let now = head_now(ctx).await?;
    if now.ref_name == rec.ref_name && (rec.ref_name.is_some() || now.oid == rec.oid) {
        return Ok(());
    }
    let opts = ctx.call_options();
    if let Some(r) = &rec.ref_name {
        let name = RefName::parse(r)?;
        ctx.engine
            .branch
            .checkout(ctx.info(), &CheckoutOptions::new(name), &opts)
            .await?;
        return Ok(());
    }
    let Some(oid) = &rec.oid else {
        return Ok(());
    };
    ctx.engine
        .branch
        .checkout(
            ctx.info(),
            &CheckoutOptions {
                detach: true,
                ..CheckoutOptions::new(CheckoutTarget::Rev(rev(oid)?))
            },
            &opts,
        )
        .await?;
    Ok(())
}

async fn reset_keep(ctx: &CommandContext, oid: &str) -> Result<()> {
    ctx.engine
        .reset
        .reset(
            ctx.info(),
            &ResetOptions {
                target: rev(oid)?,
                mode: ResetMode::Keep,
                paths: Vec::new(),
            },
            &ctx.call_options(),
        )
        .await
}

/// Puts refs and HEAD back to `pre` and `before`: re-creates `pre`'s branch if it was deleted,
/// checks it out, moves it back with `reset --keep`, then every other changed ref with
/// compare-and-swap.
async fn restore(
    ctx: &CommandContext,
    pre: &RewriteHead,
    changes: &[RewriteRefChange],
    reason: &str,
) -> Result<()> {
    let own = changes
        .iter()
        .find(|c| Some(&c.ref_name) == pre.ref_name.as_ref());
    if let Some(own) = own
        && own.after.is_none()
    {
        apply_ref_changes(ctx, std::slice::from_ref(own), Direction::Undo, reason).await?;
    }
    checkout(ctx, pre).await?;
    if let Some(own) = own
        && own.after.is_some()
        && let Some(before) = &own.before
    {
        reset_keep(ctx, before).await?;
    }
    let others: Vec<RewriteRefChange> = changes
        .iter()
        .filter(|c| Some(&c.ref_name) != pre.ref_name.as_ref())
        .cloned()
        .collect();
    apply_ref_changes(ctx, &others, Direction::Undo, reason).await
}

/// Aborts what a failed step left in progress, then restores refs and HEAD (best effort).
async fn rollback(ctx: &CommandContext, ports: &RewritePorts, pre: &RewriteHead, before: &RefMap) {
    let opts = ctx.call_options();
    let state = ctx
        .engine
        .discovery
        .operation_state(ctx.info(), &opts)
        .await;
    if let Ok(state) = state
        && state != gitaverse_domain::RepositoryOperationState::None
        && let Err(e) = ports.sequencer.abort(ctx.info(), &opts).await
    {
        tracing::warn!(code = e.code().as_str(), "gitflow rollback: abort failed");
    }
    let now = match local_refs(ctx).await {
        Ok(now) => now,
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "gitflow rollback: refs unreadable"
            );
            return;
        }
    };
    if let Err(e) = restore(ctx, pre, &ref_changes(before, &now), "gitaverse: rollback").await {
        tracing::warn!(code = e.code().as_str(), "gitflow rollback failed");
    }
}

/// `Conflict` naming the step and the conflicted paths of a stopped merge or rebase.
fn step_conflict(step: &str, paths: &[String]) -> AppError {
    rewrite_error(
        ErrorCode::Conflict,
        "rewrite.gitflow.conflict",
        "Finishing stopped on conflicts; nothing was changed. Merge by hand instead.",
    )
    .with_detail("step", step)
    .with_detail("paths", paths.join(","))
}

/// What a finish did.
struct Finished {
    merged_into: Vec<String>,
    tag: Option<String>,
}

async fn finish(
    ctx: &CommandContext,
    ports: &RewritePorts,
    cfg: &GitflowConfig,
    p: &GitflowFinishParams,
    branch: &RefName,
) -> Result<Finished> {
    let repo = ctx.info();
    let o = ctx.call_options();
    let targets = gitflow_finish_targets(cfg, p.kind);
    if p.rebase && matches!(p.kind, GitflowKind::Feature | GitflowKind::Bugfix) {
        let develop = rev(&cfg.develop)?;
        let start = gitaverse_ports::RebaseStartOptions {
            upstream: Some(develop.clone()),
            range: Some(gitaverse_ports::RebaseRange {
                from: develop,
                to: Some(branch.clone()),
            }),
            ..gitaverse_ports::RebaseStartOptions::default()
        };
        if let SequenceOutcome::Stopped(s) = ports.rebase.start(repo, &start, &o).await? {
            let paths: Vec<String> = s
                .conflicts
                .iter()
                .map(|c| c.path.as_str().to_owned())
                .collect();
            return Err(step_conflict("rebase", &paths));
        }
    }
    let mut tag: Option<String> = None;
    let mut merged: Vec<String> = Vec::new();
    for (i, target) in targets.iter().enumerate() {
        let r = branch_ref(target)?;
        ctx.engine
            .branch
            .checkout(repo, &CheckoutOptions::new(r.clone()), &o)
            .await?;
        // Like git-flow AVH, the tag (not the branch) goes into develop once main is tagged, so
        // `git describe` on develop sees the release.
        let source = tag.clone().unwrap_or_else(|| branch.as_str().to_owned());
        let what = if tag.is_none() { "branch" } else { "tag" };
        let merge = MergeOptions {
            message: Some(format!(
                "Merge {what} '{}' into {target}",
                short_ref(&source)
            )),
            ..MergeOptions::new(rev(&source)?, FastForwardMode::No)
        };
        if let MergeOutcome::Stopped(s) = ports.merge.merge(repo, &merge, &o).await? {
            let paths: Vec<String> = s
                .conflicts
                .iter()
                .map(|c| c.path.as_str().to_owned())
                .collect();
            return Err(step_conflict(&format!("merge:{target}"), &paths));
        }
        merged.push(r.as_str().to_owned());
        if i == 0 && gitflow_tags(p.kind) {
            let name = tag_ref(&format!("{}{}", cfg.version_tag_prefix, p.name))?;
            ctx.engine
                .tag
                .create(
                    repo,
                    &TagCreateOptions {
                        name: name.clone(),
                        target: Some(r.into()),
                        message: p.tag_message.clone(),
                        sign: gitaverse_ports::SignMode::default(),
                        force: false,
                    },
                    &o,
                )
                .await?;
            tag = Some(name.into_string());
        }
    }
    if !p.keep_branch {
        ctx.engine
            .branch
            .delete(
                repo,
                &BranchDeleteOptions {
                    name: branch.clone(),
                    force: true,
                },
                &o,
            )
            .await?;
    }
    Ok(Finished {
        merged_into: merged,
        tag,
    })
}

/// The `gitflow.finish` handler (see the module comment).
#[derive(Debug, Clone, Default)]
pub(crate) struct GitflowFinishHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for GitflowFinishHandler {
    type Params = GitflowFinishParams;
    type Output = GitflowFinishResult;

    fn command_type(&self) -> &'static str {
        "gitflow.finish"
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

    fn validate(&self, p: &GitflowFinishParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        i.check(
            p.kind != GitflowKind::Support,
            "kind",
            "one of feature, bugfix, release, hotfix",
        );
        i.check(
            (1..=200).contains(&js_len(&p.name)),
            "name",
            "1 to 200 characters",
        );
        if let Some(m) = &p.tag_message {
            i.check(is_message(m), "tagMessage", "a non-empty message");
        }
        i.0
    }

    fn describe(&self, p: &GitflowFinishParams) -> Message {
        Message::new(
            "rewrite.gitflow.finish",
            format!("Finish {} {}", p.kind.as_str(), p.name),
        )
        .with_param("kind", p.kind.as_str())
        .with_param("name", p.name.clone())
    }

    fn touches(&self, _p: &GitflowFinishParams) -> Vec<ChangeArea> {
        vec![
            ChangeArea::Head,
            ChangeArea::Refs,
            ChangeArea::Index,
            ChangeArea::Worktree,
            ChangeArea::OpState,
        ]
    }

    fn refs_touched(&self, _p: &GitflowFinishParams) -> RefsTouched {
        RefsTouched::All
    }

    fn discards_worktree(&self, _p: &GitflowFinishParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a GitflowFinishParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            need_worktree(ctx.info())?;
            let cfg = config(ctx).await?;
            let branch = flow_branch(&cfg, p.kind, &p.name)?;
            let refs = local_refs(ctx).await?;
            let mut names = vec![branch.as_str().to_owned()];
            names.extend(gitflow_finish_targets(&cfg, p.kind));
            for name in names {
                let r = branch_ref(&name)?;
                if !refs.contains_key(r.as_str()) {
                    return Err(rewrite_error(
                        ErrorCode::NotFound,
                        "rewrite.gitflow.noBranch",
                        "A gitflow branch does not exist.",
                    )
                    .with_detail("branch", r.as_str()));
                }
            }
            if gitflow_tags(p.kind) {
                let tag = tag_ref(&format!("{}{}", cfg.version_tag_prefix, p.name))?;
                if refs.contains_key(tag.as_str()) {
                    return Err(rewrite_error(
                        ErrorCode::PreconditionFailed,
                        "rewrite.gitflow.tagExists",
                        "The version tag exists.",
                    )
                    .with_detail("tag", tag.as_str()));
                }
            }
            let st = ctx
                .engine
                .status
                .status(
                    ctx.info(),
                    &StatusOptions {
                        untracked: UntrackedMode::No,
                        ignored: false,
                        paths: Vec::new(),
                    },
                    &ctx.call_options(),
                )
                .await?;
            if !st.entries.is_empty() {
                return Err(rewrite_error(
                    ErrorCode::UnstagedChanges,
                    "rewrite.gitflow.dirty",
                    "Commit or stash your changes before finishing.",
                ));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a GitflowFinishParams,
    ) -> BoxFuture<'a, Result<GitflowFinishResult>> {
        Box::pin(async move {
            let ports = ports_for(ctx, &self.deps)?;
            let cfg = config(ctx).await?;
            let branch = flow_branch(&cfg, p.kind, &p.name)?;
            let pre = head_now(ctx).await?;
            let refs_before = local_refs(ctx).await?;
            let done = match finish(ctx, &ports, &cfg, p, &branch).await {
                Ok(done) => done,
                Err(e) => {
                    // Also after a cancellation: a half-finished finish must not stay behind.
                    rollback(ctx, &ports, &pre, &refs_before).await;
                    return Err(e);
                }
            };
            let post = head_now(ctx).await?;
            let refs_after = local_refs(ctx).await?;
            Ok(GitflowFinishResult {
                branch: branch.into_string(),
                merged_into: done.merged_into,
                tag: done.tag,
                pre,
                post,
                refs: ref_changes(&refs_before, &refs_after),
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a GitflowFinishParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a GitflowFinishResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let now = head_now(ctx).await?;
            if now != r.post {
                return Err(undo_conflict("head"));
            }
            let refs = local_refs(ctx).await?;
            for c in &r.refs {
                if refs.get(&c.ref_name) != c.after.as_ref() {
                    return Err(undo_conflict("ref").with_detail("ref", c.ref_name.as_str()));
                }
            }
            restore(ctx, &r.pre, &r.refs, "gitaverse: undo gitflow finish").await
        })
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a GitflowFinishParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a GitflowFinishResult,
    ) -> BoxFuture<'a, Result<GitflowFinishResult>> {
        Box::pin(async move {
            let now = head_now(ctx).await?;
            if now != r.pre {
                return Err(undo_conflict("head"));
            }
            let refs = local_refs(ctx).await?;
            for c in &r.refs {
                if refs.get(&c.ref_name) != c.before.as_ref() {
                    return Err(undo_conflict("ref").with_detail("ref", c.ref_name.as_str()));
                }
            }
            // Move every ref but the one HEAD ends on; then check that one out and move it
            // with HEAD.
            let others: Vec<RewriteRefChange> = r
                .refs
                .iter()
                .filter(|c| {
                    Some(&c.ref_name) != r.post.ref_name.as_ref()
                        && Some(&c.ref_name) != r.pre.ref_name.as_ref()
                })
                .cloned()
                .collect();
            apply_ref_changes(
                ctx,
                &others,
                Direction::Redo,
                "gitaverse: redo gitflow finish",
            )
            .await?;
            let target = r
                .refs
                .iter()
                .find(|c| Some(&c.ref_name) == r.post.ref_name.as_ref());
            match (&r.post.ref_name, target.and_then(|t| t.before.clone())) {
                (Some(post_ref), Some(before)) => {
                    checkout(
                        ctx,
                        &RewriteHead {
                            ref_name: Some(post_ref.clone()),
                            oid: Some(before),
                        },
                    )
                    .await?;
                    if let Some(oid) = &r.post.oid {
                        reset_keep(ctx, oid).await?;
                    }
                }
                _ => checkout(ctx, &r.post).await?,
            }
            let own: Vec<RewriteRefChange> = r
                .refs
                .iter()
                .filter(|c| {
                    Some(&c.ref_name) == r.pre.ref_name.as_ref()
                        && Some(&c.ref_name) != r.post.ref_name.as_ref()
                })
                .cloned()
                .collect();
            apply_ref_changes(ctx, &own, Direction::Redo, "gitaverse: redo gitflow finish").await?;
            Ok(r.clone())
        })
    }
}
