//! What the rewrite handlers share: their collaborators, port lookup, and the template of the
//! commands that move HEAD's branch (read HEAD and refs, run the port, read them again, record
//! the outcome). Port of `rewrite/handlers/common.ts`.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{CommandContext, ParamIssue};
use gitaverse_app_queries::PublishedStateService;
use gitaverse_app_session::RefreshCause;
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::{
    AutostashOutcome, FileSystemPort, MergeOutcome, SequenceOutcome, StoppedOutcome,
    WriteTreeOptions,
};

use crate::internal::refs::{RefMap, local_refs, ref_changes};
use crate::internal::support::{BornHead, born_head, conflict_summary, head_record, read_head};
use crate::ports::{RewritePorts, RewritePortsSource, rewrite_ports_of};
use crate::types::{RewriteOperation, RewriteOutcome, RewriteStatus, RewriteTarget, StagedIndex};

/// Collaborators of the rewrite handlers (TS `RewriteHandlerDeps`).
#[derive(Clone, Default)]
pub struct RewriteHandlerDeps {
    /// Where the rewrite ports come from (default: the session's engine).
    pub ports: Option<RewritePortsSource>,
    /// Writes resolved files (`conflict.resolve`) and reads them for the leftover-marker
    /// warning of `conflict.markResolved`; without it `conflict.resolve` answers
    /// `Unsupported`.
    pub fs: Option<Arc<dyn FileSystemPort>>,
    /// Checks for published commits a rebase rewrites (default: a new one).
    pub published: Option<Arc<PublishedStateService>>,
}

impl fmt::Debug for RewriteHandlerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewriteHandlerDeps")
            .field("ports", &self.ports)
            .field("fs", &self.fs.is_some())
            .field("published", &self.published.is_some())
            .finish()
    }
}

/// The rewrite ports of the command's session.
pub(crate) fn ports_for(ctx: &CommandContext, deps: &RewriteHandlerDeps) -> Result<RewritePorts> {
    rewrite_ports_of(&ctx.session, deps.ports.as_ref())
}

/// What a moving command records before running.
#[derive(Debug, Clone)]
pub(crate) struct Before {
    pub(crate) head: BornHead,
    pub(crate) refs: RefMap,
    pub(crate) index: Option<String>,
}

/// HEAD (born), the local refs and the index tree before a command.
pub(crate) async fn before(ctx: &CommandContext) -> Result<Before> {
    let head = born_head(ctx).await?;
    let refs = local_refs(ctx).await?;
    let index = index_tree_or_null(ctx).await?;
    Ok(Before { head, refs, index })
}

/// Areas of the commands that may leave unmerged paths. They do not announce `index`: the
/// pipeline would then record the index tree after the command, which fails on unmerged paths,
/// and journal nothing (see the crate docs, note 10). Its refresh is requested by
/// [`refresh_index_later`] instead.
pub(crate) const MOVING_AREAS: [ChangeArea; 4] = [
    ChangeArea::Head,
    ChangeArea::Refs,
    ChangeArea::Worktree,
    ChangeArea::OpState,
];

/// Requests the `index` refresh the pipeline does not do for [`MOVING_AREAS`] commands. TS
/// starts it without awaiting it; the Rust scheduler takes the request when called, so the
/// future is dropped unpolled: inside the command's write the request joins the refresh the
/// executor runs right after the command, and a dropped forced refresh that has not run yet
/// is run by the session's background tasks (`RefreshScheduler::force_refresh`).
pub(crate) fn refresh_index_later(ctx: &CommandContext) {
    drop(
        ctx.session
            .refresh
            .force_refresh(&[ChangeArea::Index], RefreshCause::Command),
    );
}

/// The parts of a port's answer [`outcome`] records (TS `MergeOutcome | SequenceOutcome`).
#[derive(Debug, Clone)]
pub(crate) struct PortOutcome {
    status: RewriteStatus,
    stopped: Option<StoppedOutcome>,
    autostash: Option<AutostashOutcome>,
}

impl PortOutcome {
    /// A finished command with `status`.
    pub(crate) fn finished(status: RewriteStatus) -> Self {
        Self {
            status,
            stopped: None,
            autostash: None,
        }
    }
}

impl From<MergeOutcome> for PortOutcome {
    fn from(out: MergeOutcome) -> Self {
        match out {
            MergeOutcome::FastForward { .. } => Self::finished(RewriteStatus::FastForward),
            MergeOutcome::Merged { .. } => Self::finished(RewriteStatus::Merged),
            MergeOutcome::UpToDate { .. } => Self::finished(RewriteStatus::UpToDate),
            MergeOutcome::Squashed { .. } => Self::finished(RewriteStatus::Squashed),
            MergeOutcome::Stopped(s) => Self {
                status: RewriteStatus::Stopped,
                stopped: Some(s),
                autostash: None,
            },
        }
    }
}

impl From<SequenceOutcome> for PortOutcome {
    fn from(out: SequenceOutcome) -> Self {
        match out {
            SequenceOutcome::Completed { autostash, .. } => Self {
                status: RewriteStatus::Completed,
                stopped: None,
                autostash,
            },
            SequenceOutcome::UpToDate { .. } => Self::finished(RewriteStatus::UpToDate),
            SequenceOutcome::Stopped(s) => Self {
                status: RewriteStatus::Stopped,
                stopped: Some(s),
                autostash: None,
            },
        }
    }
}

/// The outcome of a moving command from the port's answer and the state read again
/// afterwards. `target` is what the operation moves when it concludes (default: HEAD's
/// branch).
pub(crate) async fn outcome(
    ctx: &CommandContext,
    b: &Before,
    out: PortOutcome,
    target: Option<RewriteTarget>,
    staged: Option<StagedIndex>,
) -> Result<RewriteOutcome> {
    refresh_index_later(ctx);
    let head = read_head(ctx).await?;
    let refs = local_refs(ctx).await?;
    let pre = head_record(&b.head.head);
    let (reason, operation, conflicts) = match &out.stopped {
        None => (None, None, Vec::new()),
        Some(s) => {
            let op = match RewriteOperation::of(&s.operation) {
                RewriteOperation::Bisect => RewriteOperation::None,
                other => other,
            };
            (
                Some(s.reason),
                Some(op),
                s.conflicts.iter().map(conflict_summary).collect(),
            )
        }
    };
    let target = target.unwrap_or_else(|| RewriteTarget {
        ref_name: pre.ref_name.clone(),
        before: b.head.oid.as_str().to_owned(),
    });
    Ok(RewriteOutcome {
        status: out.status,
        reason,
        operation,
        conflicts,
        autostash: if out.status == RewriteStatus::Completed {
            out.autostash
        } else {
            None
        },
        pre,
        post: head_record(&head),
        target,
        refs: ref_changes(&b.refs, &refs),
        index_before: b.index.clone(),
        staged,
    })
}

/// The index tree now, or `None` while it has unmerged paths (or cannot be written).
///
/// # Errors
///
/// `Cancelled`/`Timeout` (other failures read as `None`).
pub(crate) async fn index_tree_or_null(ctx: &CommandContext) -> Result<Option<String>> {
    match ctx
        .engine
        .ref_update
        .write_tree(
            ctx.info(),
            &WriteTreeOptions::default(),
            &ctx.call_options(),
        )
        .await
    {
        Ok(tree) => Ok(Some(tree.into_string())),
        Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => Err(e),
        Err(_) => Ok(None),
    }
}

/// Collects validation issues (the zod refinements of the TS schemas).
#[derive(Debug, Default)]
pub(crate) struct Issues(pub(crate) Vec<ParamIssue>);

impl Issues {
    /// Records `message` at `path` unless `ok`.
    pub(crate) fn check(&mut self, ok: bool, path: &str, message: &str) {
        if !ok {
            self.0.push(ParamIssue::new(path, message));
        }
    }
}
