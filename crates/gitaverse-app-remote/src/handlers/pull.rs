//! `pull` (F-075): fetch the upstream's remote, then integrate the upstream into the
//! checked-out branch with the selected strategy (fast-forward only, merge, rebase with
//! autostash). Port of `remote/handlers/pull.ts`.
//!
//! Fast-forwards use `reset --keep` (moves the branch and updates the files that differ, keeps
//! local changes, refuses with `WouldOverwrite` when one would be lost), so they need no merge
//! port; merges and rebases of diverged histories use the injected merge/rebase ports.
//!
//! Undo (custom, compare-and-swap): HEAD must be on the branch at the pulled commit; it moves
//! back with `reset --keep` (local changes survive) and the fetched refs move back. Redo does
//! the reverse. A pull that stopped on conflicts is undone only once the merge/rebase is
//! finished or aborted (the pipeline refuses while it is in progress) and HEAD is back where
//! the pull started; then only the fetched refs move back.
//!
//! The pull does not announce the `index` area, as the rewrite commands do not: the pipeline
//! would then record the index tree after the command, which fails on the unmerged paths of a
//! conflicted pull, and journal nothing, so the fetched refs could never move back. The undo
//! does not need it (`reset --keep` keeps the index of the paths it does not move). Its refresh
//! is requested by [`refresh_index_later`] instead.

use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandContext, CommandHandler, ParamIssue, RefsTouched,
    RepoSnapshot, Warning,
};
use gitaverse_app_session::RefreshCause;
use gitaverse_domain::{ChangeArea, HeadKind, Oid, RefName};
use gitaverse_kernel::{AppError, BoxFuture, DetailValue, ErrorCode, Message, Result};
use gitaverse_ports::{
    AutostashOutcome, FastForwardMode, FetchOptions, FetchRemotes, MergeOptions, MergeOutcome,
    Pathspec, RebaseMerges, RebaseStartOptions, RefChange, ResetMode, ResetOptions,
    SequenceOutcome,
};

use super::{RemoteHandlerDeps, network_step, public_changes};
use crate::ref_changes::{ReplayDirection, replay_ref_changes};
use crate::strategy::{PullConfig, PullStrategy, select_pull_strategy};
use crate::support::{
    EngineScope, branch_short_name, is_branch_ref, is_ref_name, is_valid_remote_name, remote_error,
    revspec, undo_conflict,
};
use crate::types::{PullParams, PullResult, PullStatus, PullStrategyKind};

/// Requests the `index` refresh the pipeline does not do, as `pull` does not announce the area
/// (see the module comment). The scheduler takes the request when called, so the future is
/// dropped unpolled: the request joins the refresh the executor runs right after the command.
fn refresh_index_later(ctx: &CommandContext) {
    drop(
        ctx.session
            .refresh
            .force_refresh(&[ChangeArea::Index], RefreshCause::Command),
    );
}

/// HEAD's commit when it is `branch`; `PreconditionFailed` otherwise.
async fn head_on(ctx: &CommandContext, branch: &str) -> Result<Oid> {
    let h = EngineScope::of_ctx(ctx, ctx.call_options()).head().await?;
    if h.kind == HeadKind::Detached {
        return Err(remote_error(
            ErrorCode::DetachedHead,
            "remote.pull.detached",
            "HEAD is detached; check out a branch to pull.",
        ));
    }
    if h.ref_name.as_ref().map(RefName::as_str) != Some(branch) {
        return Err(remote_error(
            ErrorCode::PreconditionFailed,
            "remote.pull.headMoved",
            "Another branch is checked out now.",
        )
        .with_detail("reason", "headMoved")
        .with_detail("branch", branch));
    }
    match (h.kind, h.oid) {
        (HeadKind::Unborn, _) | (_, None) => Err(remote_error(
            ErrorCode::PreconditionFailed,
            "remote.pull.unborn",
            "The branch has no commits yet.",
        )
        .with_detail("reason", "unbornBranch")),
        (_, Some(oid)) => Ok(oid),
    }
}

async fn reset_keep(ctx: &CommandContext, target: &Oid) -> Result<()> {
    let rev = revspec(target.as_str())?;
    ctx.engine
        .reset
        .reset(
            ctx.info(),
            &ResetOptions {
                target: rev,
                mode: ResetMode::Keep,
                paths: Vec::new(),
            },
            &gitaverse_kernel::CallOptions::default(),
        )
        .await
}

async fn strategy_for(ctx: &CommandContext, p: &PullParams) -> Result<PullStrategy> {
    let scope = EngineScope::of_ctx(ctx, ctx.call_options());
    let branch_rebase = scope
        .config_value(&format!("branch.{}.rebase", branch_short_name(&p.branch)))
        .await?;
    let pull_rebase = scope.config_value("pull.rebase").await?;
    let pull_ff = scope.config_value("pull.ff").await?;
    select_pull_strategy(
        p.mode,
        &PullConfig {
            branch_rebase,
            pull_rebase,
            pull_ff,
        },
    )
}

/// What the integration did: the pull status, the conflicted paths and the autostash outcome.
struct Integrated {
    status: PullStatus,
    conflicts: u64,
    autostash: Option<AutostashOutcome>,
}

impl Integrated {
    fn plain(status: PullStatus) -> Self {
        Self {
            status,
            conflicts: 0,
            autostash: None,
        }
    }
}

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

fn merged(o: MergeOutcome) -> Integrated {
    match o {
        MergeOutcome::Stopped(s) => Integrated {
            status: PullStatus::Conflicts,
            conflicts: count(s.conflicts.len()),
            autostash: None,
        },
        MergeOutcome::UpToDate { .. } => Integrated::plain(PullStatus::UpToDate),
        MergeOutcome::FastForward { .. } => Integrated::plain(PullStatus::FastForward),
        MergeOutcome::Merged { .. } | MergeOutcome::Squashed { .. } => {
            Integrated::plain(PullStatus::Merged)
        }
    }
}

fn rebased(o: SequenceOutcome) -> Integrated {
    match o {
        SequenceOutcome::Stopped(s) => Integrated {
            status: PullStatus::Conflicts,
            conflicts: count(s.conflicts.len()),
            autostash: None,
        },
        SequenceOutcome::UpToDate { .. } => Integrated::plain(PullStatus::UpToDate),
        SequenceOutcome::Completed { autostash, .. } => Integrated {
            status: PullStatus::Rebased,
            conflicts: 0,
            autostash,
        },
    }
}

fn unsupported(kind: &str) -> AppError {
    remote_error(
        ErrorCode::Unsupported,
        "remote.pull.integrationUnavailable",
        "This pull needs a {kind}, which the repository engine cannot do yet.",
    )
    .with_detail("kind", kind)
    .with_detail("reason", "divergedNeedsIntegration")
}

fn dash(o: Option<&Oid>) -> DetailValue {
    DetailValue::from(o.map_or("-", Oid::as_str))
}

/// The `pull` handler.
pub(crate) struct PullHandler {
    deps: RemoteHandlerDeps,
}

impl PullHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }

    async fn integrate(
        &self,
        ctx: &CommandContext,
        p: &PullParams,
        strategy: &PullStrategy,
        before: &Oid,
        up: &Oid,
    ) -> Result<Integrated> {
        let info = ctx.info();
        let o = ctx.call_options();
        if before == up {
            return Ok(Integrated::plain(PullStatus::UpToDate));
        }
        let up_rev = revspec(up.as_str())?;
        let before_rev = revspec(before.as_str())?;
        if ctx
            .engine
            .log
            .is_ancestor(info, &up_rev, &before_rev, &o)
            .await?
        {
            return Ok(Integrated::plain(PullStatus::UpToDate));
        }
        let can_ff = ctx
            .engine
            .log
            .is_ancestor(info, &before_rev, &up_rev, &o)
            .await?;
        if can_ff && strategy.ff != FastForwardMode::No {
            reset_keep(ctx, up).await?;
            return Ok(Integrated::plain(PullStatus::FastForward));
        }
        let source = revspec(&p.upstream)?;
        match strategy.kind {
            PullStrategyKind::FfOnly => Err(remote_error(
                ErrorCode::NonFastForward,
                "remote.pull.diverged",
                "The branch and its upstream have diverged; a fast-forward is not possible.",
            )
            .with_detail("reason", "diverged")
            .with_detail("branch", p.branch.as_str())
            .with_detail("upstream", p.upstream.as_str())),
            PullStrategyKind::Merge => {
                let Some(merge) = &self.deps.merge else {
                    return Err(unsupported("merge"));
                };
                let outcome = merge
                    .merge(info, &MergeOptions::new(source, strategy.ff), &o)
                    .await?;
                Ok(merged(outcome))
            }
            PullStrategyKind::Rebase => {
                let Some(rebase) = &self.deps.rebase else {
                    return Err(unsupported("rebase"));
                };
                let outcome = rebase
                    .start(
                        info,
                        &RebaseStartOptions {
                            upstream: Some(source),
                            autostash: Some(p.autostash),
                            rebase_merges: if strategy.rebase_merges {
                                RebaseMerges::On
                            } else {
                                RebaseMerges::Off
                            },
                            ..RebaseStartOptions::default()
                        },
                        &o,
                    )
                    .await?;
                Ok(rebased(outcome))
            }
        }
    }
}

impl CommandHandler for PullHandler {
    type Params = PullParams;
    type Output = PullResult;

    fn command_type(&self) -> &'static str {
        "pull"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Network
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::Kill
    }

    fn validate(&self, p: &PullParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        if !is_branch_ref(&p.branch) {
            issues.push(ParamIssue::new("branch", "a branch ref (refs/heads/...)"));
        }
        if p.remote != "." && !is_valid_remote_name(&p.remote) {
            issues.push(ParamIssue::new("remote", "\".\" or a remote name"));
        }
        if !is_ref_name(&p.upstream) {
            issues.push(ParamIssue::new("upstream", "a full ref name"));
        }
        issues
    }

    fn describe(&self, p: &PullParams) -> Message {
        Message::new("remote.cmd.pull", "Pull {branch}")
            .with_param("branch", branch_short_name(&p.branch))
    }

    fn touches(&self, _p: &PullParams) -> Vec<ChangeArea> {
        // Not `Index`: see the module comment.
        vec![
            ChangeArea::Refs,
            ChangeArea::Head,
            ChangeArea::Worktree,
            ChangeArea::OpState,
        ]
    }

    fn refs_touched(&self, _p: &PullParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &PullParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a PullParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            head_on(ctx, &p.branch).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a PullParams,
    ) -> BoxFuture<'a, Result<PullResult>> {
        Box::pin(async move {
            let info = ctx.info();
            let mut fetched: Vec<RefChange> = Vec::new();
            if p.remote != "." {
                let remote = &self.deps.remote;
                let fetch = FetchOptions {
                    remotes: FetchRemotes::Names(vec![p.remote.clone()]),
                    ..FetchOptions::default()
                };
                let f = network_step(&self.deps, ctx, "pull", |no, o| {
                    remote.fetch(info, &fetch, no, o)
                })
                .await?;
                fetched = public_changes(f.updates);
            }
            let strategy = strategy_for(ctx, p).await?;
            let before = head_on(ctx, &p.branch).await?;
            let up_rev = revspec(&p.upstream)?;
            let up = match ctx
                .engine
                .log
                .rev_parse(info, &up_rev, &ctx.call_options())
                .await
            {
                Ok(up) => up,
                Err(e) if matches!(e.code(), ErrorCode::UnknownRevision | ErrorCode::NotFound) => {
                    return Err(remote_error(
                        ErrorCode::NotFound,
                        "remote.pull.upstreamGone",
                        "The upstream branch no longer exists.",
                    )
                    .with_detail("reason", "upstreamGone")
                    .with_detail("upstream", p.upstream.as_str()));
                }
                Err(e) => return Err(e),
            };
            let done = self.integrate(ctx, p, &strategy, &before, &up).await;
            refresh_index_later(ctx);
            let done = done?;
            let after = EngineScope::of_ctx(ctx, gitaverse_kernel::CallOptions::default())
                .head()
                .await?;
            Ok(PullResult {
                branch: p.branch.clone(),
                upstream: p.upstream.clone(),
                strategy: strategy.kind,
                status: done.status,
                after: after.oid.unwrap_or_else(|| before.clone()),
                before,
                fetched,
                conflicts: if done.status == PullStatus::Conflicts {
                    done.conflicts
                } else {
                    0
                },
                autostash: done.autostash,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a PullParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a PullResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            refresh_index_later(ctx);
            let head = EngineScope::of_ctx(ctx, gitaverse_kernel::CallOptions::default())
                .head()
                .await?;
            let on = head.kind == HeadKind::Branch
                && head.ref_name.as_ref().map(RefName::as_str) == Some(p.branch.as_str());
            let moved = result.status != PullStatus::Conflicts && result.after != result.before;
            let at = head.oid.as_ref();
            if !on || (at != Some(&result.after) && at != Some(&result.before)) {
                return Err(undo_conflict(
                    "head",
                    &[
                        ("expected", DetailValue::from(result.after.as_str())),
                        ("actual", dash(at)),
                    ],
                ));
            }
            if result.status == PullStatus::Conflicts && at != Some(&result.before) {
                return Err(undo_conflict(
                    "head",
                    &[
                        ("expected", DetailValue::from(result.before.as_str())),
                        ("actual", dash(at)),
                    ],
                ));
            }
            let reset_done = moved && at == Some(&result.after);
            if reset_done {
                reset_keep(ctx, &result.before).await?;
            }
            if let Err(e) =
                replay_ref_changes(ctx, &result.fetched, ReplayDirection::Back, "undo: pull").await
            {
                // Put HEAD back so the entry stays consistent and can be undone later.
                if reset_done && let Err(back) = reset_keep(ctx, &result.after).await {
                    tracing::error!(code = back.code().as_str(), "pull undo rollback failed");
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
        p: &'a PullParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a PullResult,
    ) -> BoxFuture<'a, Result<PullResult>> {
        Box::pin(async move {
            refresh_index_later(ctx);
            let head = EngineScope::of_ctx(ctx, gitaverse_kernel::CallOptions::default())
                .head()
                .await?;
            let on = head.kind == HeadKind::Branch
                && head.ref_name.as_ref().map(RefName::as_str) == Some(p.branch.as_str());
            if !on || head.oid.as_ref() != Some(&result.before) {
                return Err(undo_conflict(
                    "head",
                    &[
                        ("expected", DetailValue::from(result.before.as_str())),
                        ("actual", dash(head.oid.as_ref())),
                    ],
                ));
            }
            replay_ref_changes(ctx, &result.fetched, ReplayDirection::Forward, "redo: pull")
                .await?;
            if result.status != PullStatus::Conflicts
                && result.after != result.before
                && let Err(e) = reset_keep(ctx, &result.after).await
            {
                if let Err(back) = replay_ref_changes(
                    ctx,
                    &result.fetched,
                    ReplayDirection::Back,
                    "redo: pull rollback",
                )
                .await
                {
                    tracing::error!(code = back.code().as_str(), "pull redo rollback failed");
                }
                return Err(e);
            }
            Ok(result.clone())
        })
    }
}
