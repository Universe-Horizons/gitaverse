//! `fetch`: journals the ref changes of a fetch that already ran outside the write lock (see
//! `FetchService`), so it can be undone (F-073, F-082). Undo moves every changed remote-tracking
//! ref and tag back with compare-and-swap; redo moves them forward again. `FETCH_HEAD` and the
//! downloaded objects stay (they are harmless and `gc` removes unreachable objects). Port of
//! `remote/handlers/fetch.ts`.

use gitaverse_app_commands::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, RefName};
use gitaverse_kernel::{BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{FetchRemotes, Pathspec, RefChange, RefChangeKind};

use crate::ref_changes::{ReplayDirection, replay_ref_changes};
use crate::support::{
    EngineScope, INTERNAL_REF_PREFIX, is_ref_name, is_valid_remote_name, remote_error,
};
use crate::types::{FetchRecordParams, FetchRecordResult};

/// Longest change list one entry records (a fetch of a huge mirror is still journaled).
const MAX_RECORDED_CHANGES: usize = 100_000;

/// The changes whose ref is still at the fetched value.
async fn still_holding(ctx: &CommandContext, updates: &[RefChange]) -> Result<Vec<RefChange>> {
    let names: Vec<String> = updates.iter().map(|u| u.ref_name.clone()).collect();
    let current = EngineScope::of_ctx(ctx, ctx.call_options())
        .refs_of(&names)
        .await?;
    Ok(updates
        .iter()
        .filter(|u| current.get(&u.ref_name) == u.to.as_ref())
        .cloned()
        .collect())
}

fn change_issues(i: usize, c: &RefChange, issues: &mut Vec<ParamIssue>) {
    let path = format!("updates.{i}");
    if !is_ref_name(&c.ref_name) {
        issues.push(ParamIssue::new(format!("{path}.ref"), "a full ref name"));
    } else if c.ref_name.starts_with(INTERNAL_REF_PREFIX) {
        issues.push(ParamIssue::new(
            format!("{path}.ref"),
            "not an internal ref",
        ));
    }
    let consistent = match c.kind {
        RefChangeKind::Created => c.from.is_none() && c.to.is_some(),
        RefChangeKind::Deleted => c.from.is_some() && c.to.is_none(),
        RefChangeKind::Updated => c.from.is_some() && c.to.is_some() && c.from != c.to,
    };
    if !consistent {
        issues.push(ParamIssue::new(path, "from/to must match the kind"));
    }
}

/// The `fetch` record handler.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FetchRecordHandler;

impl CommandHandler for FetchRecordHandler {
    type Params = FetchRecordParams;
    type Output = FetchRecordResult;

    fn command_type(&self) -> &'static str {
        "fetch"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Network
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        // Only the journal step runs here (short and local); the transfer itself was
        // cancellable.
        CancellationClass::QueuedOnly
    }

    fn allow_during_operation(&self) -> AllowDuringOperation {
        AllowDuringOperation::Any
    }

    fn validate(&self, p: &FetchRecordParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        if let FetchRemotes::Names(names) = &p.remotes {
            if names.is_empty() {
                issues.push(ParamIssue::new("remotes", "at least one remote"));
            }
            for (i, n) in names.iter().enumerate() {
                if !is_valid_remote_name(n) {
                    issues.push(ParamIssue::new(
                        format!("remotes.{i}"),
                        "a remote name (no \"/\", whitespace or leading \"-\")",
                    ));
                }
            }
        }
        if p.updates.is_empty() || p.updates.len() > MAX_RECORDED_CHANGES {
            issues.push(ParamIssue::new(
                "updates",
                format!("1 to {MAX_RECORDED_CHANGES} changes"),
            ));
        }
        for (i, c) in p.updates.iter().enumerate() {
            change_issues(i, c, &mut issues);
        }
        issues
    }

    fn describe(&self, p: &FetchRecordParams) -> Message {
        match &p.remotes {
            FetchRemotes::All => Message::new("remote.cmd.fetchAll", "Fetch all remotes"),
            FetchRemotes::Names(names) => Message::new("remote.cmd.fetch", "Fetch {remotes}")
                .with_param("remotes", names.join(", ")),
        }
    }

    fn touches(&self, _p: &FetchRecordParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Refs]
    }

    fn refs_touched(&self, p: &FetchRecordParams) -> RefsTouched {
        // The validation checked every ref name; invalid ones cannot reach here.
        RefsTouched::Names(
            p.updates
                .iter()
                .filter_map(|u| RefName::parse(&u.ref_name).ok())
                .collect(),
        )
    }

    fn discards_worktree(&self, _p: &FetchRecordParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a FetchRecordParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let holding = still_holding(ctx, &p.updates).await?;
            if holding.is_empty() {
                return Err(remote_error(
                    ErrorCode::PreconditionFailed,
                    "remote.fetch.superseded",
                    "The fetched refs moved again before the fetch could be recorded.",
                )
                .with_detail("reason", "fetchSuperseded"));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a FetchRecordParams,
    ) -> BoxFuture<'a, Result<FetchRecordResult>> {
        Box::pin(async move {
            Ok(FetchRecordResult {
                updates: still_holding(ctx, &p.updates).await?,
            })
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a FetchRecordParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a FetchRecordResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(replay_ref_changes(
            ctx,
            &result.updates,
            ReplayDirection::Back,
            "undo: fetch",
        ))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a FetchRecordParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a FetchRecordResult,
    ) -> BoxFuture<'a, Result<FetchRecordResult>> {
        Box::pin(async move {
            replay_ref_changes(
                ctx,
                &result.updates,
                ReplayDirection::Forward,
                "redo: fetch",
            )
            .await?;
            Ok(result.clone())
        })
    }
}
