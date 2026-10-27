//! Cherry-picking one or several commits (F-089, F-096). Port of
//! `rewrite/handlers/cherry-pick.ts`.

use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandContext, CommandHandler, ParamIssue, RefsTouched,
    RepoSnapshot, Warning,
};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{BoxFuture, Message, Result};
use gitaverse_ports::{CherryPickOptions, Pathspec};
use serde_json::Value;

use super::common::{
    Issues, MOVING_AREAS, RewriteHandlerDeps, before, index_tree_or_null, outcome, ports_for,
};
use super::merge::expect_start_state;
use crate::internal::support::{born_head, is_oid, need_worktree, oid_of};
use crate::internal::undo::{Evidence, redo_outcome, undo_outcome};
use crate::types::{CherryPickParams, CherryPickResult, StagedIndex};

async fn pick(
    ctx: &CommandContext,
    deps: &RewriteHandlerDeps,
    p: &CherryPickParams,
) -> Result<CherryPickResult> {
    let ports = ports_for(ctx, deps)?;
    let b = before(ctx).await?;
    let opts = CherryPickOptions {
        oids: p
            .oids
            .iter()
            .map(|o| oid_of(o))
            .collect::<Result<Vec<_>>>()?,
        mainline: p.mainline,
        no_commit: p.no_commit,
        record_origin: p.record_origin,
        allow_empty: p.allow_empty,
        keep_redundant: p.keep_redundant,
    };
    let r = ports
        .cherry_pick
        .pick(ctx.info(), &opts, &ctx.call_options())
        .await?;
    let staged = if p.no_commit {
        Some(StagedIndex {
            index: index_tree_or_null(ctx).await?,
        })
    } else {
        None
    };
    let out = outcome(ctx, &b, r.into(), None, staged).await?;
    Ok(CherryPickResult {
        outcome: out,
        picked: u32::try_from(p.oids.len()).unwrap_or(u32::MAX),
    })
}

/// The `cherryPick` handler.
#[derive(Debug, Clone, Default)]
pub(crate) struct CherryPickHandler {
    pub(crate) deps: RewriteHandlerDeps,
}

impl CommandHandler for CherryPickHandler {
    type Params = CherryPickParams;
    type Output = CherryPickResult;

    fn command_type(&self) -> &'static str {
        "cherryPick"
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

    fn parse_params(&self, raw: &Value) -> std::result::Result<CherryPickParams, Vec<ParamIssue>> {
        let mut p: CherryPickParams = serde_json::from_value(raw.clone())
            .map_err(|e| vec![ParamIssue::new("", e.to_string())])?;
        let issues = self.validate(&p);
        if !issues.is_empty() {
            return Err(issues);
        }
        // The zod `oidSchema` transform.
        for o in &mut p.oids {
            *o = o.to_lowercase();
        }
        Ok(p)
    }

    fn validate(&self, p: &CherryPickParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        i.check(
            (1..=10_000).contains(&p.oids.len()),
            "oids",
            "1 to 10000 commits",
        );
        for (n, o) in p.oids.iter().enumerate() {
            i.check(is_oid(o), &format!("oids.{n}"), "an object id");
        }
        if let Some(m) = p.mainline {
            i.check((1..=64).contains(&m), "mainline", "1 to 64");
        }
        i.0
    }

    fn describe(&self, p: &CherryPickParams) -> Message {
        if p.oids.len() == 1 {
            let oid = p.oids.first().cloned().unwrap_or_default();
            let short: String = oid.chars().take(7).collect();
            Message::new(
                "rewrite.cherryPick.describe",
                format!("Cherry-pick {short}"),
            )
            .with_param("oid", oid)
        } else {
            Message::new(
                "rewrite.cherryPick.describeMany",
                format!("Cherry-pick {} commits", p.oids.len()),
            )
            .with_param("count", p.oids.len())
        }
    }

    fn touches(&self, _p: &CherryPickParams) -> Vec<ChangeArea> {
        MOVING_AREAS.to_vec()
    }

    fn refs_touched(&self, _p: &CherryPickParams) -> RefsTouched {
        RefsTouched::Head
    }

    fn discards_worktree(&self, _p: &CherryPickParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a CherryPickParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            need_worktree(ctx.info())?;
            born_head(ctx).await?;
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CherryPickParams,
    ) -> BoxFuture<'a, Result<CherryPickResult>> {
        Box::pin(pick(ctx, &self.deps, p))
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a CherryPickParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a CherryPickResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(undo_outcome(
            ctx,
            &r.outcome,
            Evidence::CherryPick { picked: r.picked },
        ))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a CherryPickParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a CherryPickResult,
    ) -> BoxFuture<'a, Result<CherryPickResult>> {
        Box::pin(async move {
            if r.outcome.staged.is_some() {
                // Only staged: pick again onto the same state (HEAD and index as before).
                expect_start_state(ctx, &r.outcome).await?;
                return pick(ctx, &self.deps, p).await;
            }
            redo_outcome(ctx, &r.outcome).await?;
            Ok(r.clone())
        })
    }
}
