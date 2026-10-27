//! Bulk actions over the repositories of a workspace (F-030): fetch, pull, open. Work runs
//! through a bounded pool (default 3 repositories at a time) at background priority, on
//! background-visibility sessions that are closed again afterwards, so a workspace of hundreds
//! of repositories neither floods the process scheduler nor the resource governor's budgets.
//! One repository failing never stops the others. Port of `workspaces/bulk.ts`.

use std::collections::HashSet;
use std::fmt;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_remote::{
    FetchCallOptions, FetchRequest, NetworkCallOptions, PullRequest, PullResult, PullService,
    PullStatus, RemoteFetcher,
};
use gitaverse_app_session::{RepositorySession, SessionVisibility};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Priority, Result};
use gitaverse_ports::{ClockPort, FileKind, FileSystemPort};
use serde::{Deserialize, Serialize};

use crate::call::call_of;
use crate::errors::{fail, reason_of, ws_message};
use crate::model::{Workspace, WorkspaceRepo};
use crate::pool::{MAX_CONCURRENCY, Slot, clamp_option, map_pool};
use crate::sessions::{WithSessionOptions, WorkspaceSessions, with_session};

/// The bulk actions (TS `BulkAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BulkAction {
    /// `git fetch` every repository.
    Fetch,
    /// Pull the checked-out branch of every repository.
    Pull,
    /// Open every repository (hidden sessions that stay open).
    Open,
}

impl BulkAction {
    /// The TS string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Open => "open",
        }
    }
}

/// What happened to one repository (TS `BulkItemStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BulkItemStatus {
    /// Done.
    Ok,
    /// Failed (`BulkItem::error`).
    Failed,
    /// Nothing to do (`BulkItem::reason`).
    Skipped,
    /// Never started, or its own call was cancelled.
    Cancelled,
}

/// Why a repository was skipped (TS `BulkSkipReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BulkSkipReason {
    /// The folder is gone.
    Missing,
    /// A bare repository (nothing to pull into).
    Bare,
    /// HEAD is detached.
    DetachedHead,
    /// The branch has no upstream.
    NoUpstream,
    /// The branch has no commit yet.
    UnbornBranch,
}

/// The result for one repository (TS `BulkItem`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkItem {
    /// The repository record id.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// What happened.
    pub status: BulkItemStatus,
    /// Set for `Skipped`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<BulkSkipReason>,
    /// Set for `Failed` (and for a repository whose own call was cancelled).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AppError>,
    /// `pull`: the pull status (`upToDate`, `fastForward`, `merged`, `rebased`, `conflicts`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<PullStatus>,
    /// `fetch` / `pull`: how many refs the fetch changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updates: Option<usize>,
    /// `open`: the id of the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// How long the repository took (`ClockPort::monotonic`).
    pub duration_ms: u64,
}

/// Tally of a bulk run. `conflicts` counts pulls that stopped with conflicts (also `ok`) (TS
/// `BulkSummary`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkSummary {
    /// `Ok` items.
    pub ok: usize,
    /// `Failed` items.
    pub failed: usize,
    /// `Skipped` items.
    pub skipped: usize,
    /// `Cancelled` items.
    pub cancelled: usize,
    /// Pulls that stopped on conflicts.
    pub conflicts: usize,
}

/// The result of a bulk run, one item per selected repository in workspace order (TS
/// `BulkResult`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkResult {
    /// The action.
    pub action: BulkAction,
    /// The workspace.
    pub workspace_id: String,
    /// One item per selected repository.
    pub items: Vec<BulkItem>,
    /// The tally.
    pub summary: BulkSummary,
    /// The run was cancelled: unfinished repositories are `Cancelled`.
    pub cancelled: bool,
}

/// Whether a repository's work started or finished (TS `BulkProgress['state']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BulkProgressState {
    /// The repository's work started.
    Started,
    /// The repository's work finished.
    Finished,
}

/// Progress notification of a bulk run (TS `BulkProgress`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkProgress {
    /// The action.
    pub action: BulkAction,
    /// The workspace.
    pub workspace_id: String,
    /// The repository.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// Started or finished.
    pub state: BulkProgressState,
    /// Set when `state` is `Finished`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<BulkItemStatus>,
    /// Repositories finished so far.
    pub done: usize,
    /// Repositories selected in total.
    pub total: usize,
}

/// Receives [`BulkProgress`]; a panicking listener never breaks the run.
pub type BulkProgressListener = Arc<dyn Fn(&BulkProgress) + Send + Sync>;

/// Options of a bulk run (TS `BulkOptions` without its `CallOptions` half). The call's
/// `timeout` applies to each repository, not to the whole run.
#[derive(Clone, Default)]
pub struct BulkOptions {
    /// Restrict the run to these repositories (workspace order is kept).
    pub repo_ids: Option<Vec<String>>,
    /// Repositories processed at the same time (default 3, at most 16).
    pub concurrency: Option<u32>,
    /// Fetch parameters (remotes, prune, tags, ...).
    pub fetch: Option<FetchRequest>,
    /// Pull parameters (mode, autostash).
    pub pull: Option<PullRequest>,
    /// Journal fetches as undoable entries (default false: dozens of entries help nobody).
    pub record: bool,
    /// Keep the sessions this run opened (`Open` always does).
    pub keep_open: bool,
    /// Progress listener.
    pub on_progress: Option<BulkProgressListener>,
}

impl fmt::Debug for BulkOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BulkOptions")
            .field("repo_ids", &self.repo_ids)
            .field("concurrency", &self.concurrency)
            .field("fetch", &self.fetch)
            .field("pull", &self.pull)
            .field("record", &self.record)
            .field("keep_open", &self.keep_open)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

/// What pulls for a bulk run (TS `BulkDeps['pull']`, `Pick<PullService, 'pull'>`).
pub trait BulkPuller: Send + Sync {
    /// Pulls the checked-out branch (see `PullService::pull`).
    ///
    /// # Errors
    ///
    /// See `PullService::pull`.
    fn pull<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PullRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PullResult>>>;
}

impl BulkPuller for PullService {
    fn pull<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a PullRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PullResult>>> {
        Box::pin(async move {
            PullService::pull(self, session, req, &RunOptions::from(o.clone())).await
        })
    }
}

/// What a bulk run needs (TS `BulkDeps`).
#[derive(Clone)]
pub struct BulkDeps {
    /// The session registry and its leases.
    pub sessions: WorkspaceSessions,
    /// The file system (missing folders are skipped).
    pub fs: Arc<dyn FileSystemPort>,
    /// Measures each repository's duration.
    pub clock: Arc<dyn ClockPort>,
    /// Needed for `Fetch`.
    pub fetch: Option<Arc<dyn RemoteFetcher>>,
    /// Needed for `Pull`.
    pub pull: Option<Arc<dyn BulkPuller>>,
    /// Default concurrency (3).
    pub concurrency: Option<u32>,
}

impl fmt::Debug for BulkDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BulkDeps")
            .field("fetch", &self.fetch.is_some())
            .field("pull", &self.pull.is_some())
            .field("concurrency", &self.concurrency)
            .finish_non_exhaustive()
    }
}

/// Default number of repositories processed at once.
pub const DEFAULT_BULK_CONCURRENCY: u32 = 3;

#[derive(Debug, Default)]
struct Outcome {
    status: Option<BulkItemStatus>,
    reason: Option<BulkSkipReason>,
    error: Option<AppError>,
    pull_status: Option<PullStatus>,
    updates: Option<usize>,
    session_id: Option<String>,
}

impl Outcome {
    fn with(status: BulkItemStatus) -> Self {
        Self {
            status: Some(status),
            ..Self::default()
        }
    }

    fn skipped(reason: BulkSkipReason) -> Self {
        Self {
            reason: Some(reason),
            ..Self::with(BulkItemStatus::Skipped)
        }
    }

    fn failed(error: AppError) -> Self {
        let status = if error.code() == ErrorCode::Cancelled {
            BulkItemStatus::Cancelled
        } else {
            BulkItemStatus::Failed
        };
        Self {
            error: Some(error),
            ..Self::with(status)
        }
    }
}

/// Maps a pull error to a skip reason when it only means "nothing to pull here".
fn pull_skip(e: &AppError) -> Option<BulkSkipReason> {
    match e.code() {
        ErrorCode::DetachedHead => Some(BulkSkipReason::DetachedHead),
        ErrorCode::PreconditionFailed => match reason_of(e) {
            Some("noUpstream") => Some(BulkSkipReason::NoUpstream),
            Some("unbornBranch") => Some(BulkSkipReason::UnbornBranch),
            _ => None,
        },
        _ => None,
    }
}

fn unsupported(action: BulkAction) -> AppError {
    fail(
        ErrorCode::Unsupported,
        ws_message!("bulk.unsupported", "The {action} service is not available.")
            .with_param("action", action.as_str()),
    )
}

fn millis(d: std::time::Duration) -> u64 {
    crate::errors::millis(d)
}

/// Runs `action` over the repositories of `workspace`.
///
/// Ok with one item per selected repository (failures are items, not errors), also when the
/// run was cancelled midway (`cancelled: true`).
///
/// # Errors
///
/// `Cancelled` when cancelled before any repository started, `Unsupported` when the service
/// for `action` was not provided, `InvalidArgument` for unknown `repo_ids`.
pub async fn run_bulk(
    deps: &BulkDeps,
    workspace: &Workspace,
    action: BulkAction,
    b: &BulkOptions,
    o: &CallOptions,
) -> Result<BulkResult> {
    if (action == BulkAction::Fetch && deps.fetch.is_none())
        || (action == BulkAction::Pull && deps.pull.is_none())
    {
        return Err(unsupported(action));
    }
    let mut repos: Vec<&WorkspaceRepo> = workspace.repos.iter().collect();
    if let Some(wanted) = &b.repo_ids {
        let known: HashSet<&str> = repos.iter().map(|r| r.id.as_str()).collect();
        if let Some(id) = wanted.iter().find(|id| !known.contains(id.as_str())) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                ws_message!("bulk.unknownRepo", "The workspace has no repository {id}.")
                    .with_param("id", id.as_str()),
            ));
        }
        let wanted: HashSet<&str> = wanted.iter().map(String::as_str).collect();
        repos.retain(|r| wanted.contains(r.id.as_str()));
    }
    o.cancel.check()?;
    let total = repos.len();
    let done = AtomicUsize::new(0);
    let progress =
        |repo: &WorkspaceRepo, state: BulkProgressState, status: Option<BulkItemStatus>| {
            let Some(listener) = &b.on_progress else {
                return;
            };
            let event = BulkProgress {
                action,
                workspace_id: workspace.id.clone(),
                repo_id: repo.id.clone(),
                path: repo.path.clone(),
                state,
                status,
                done: done.load(Ordering::SeqCst),
                total,
            };
            // Listener boundary (rust-coding-standards.md §5.6): a panicking listener must not
            // break the run.
            if std::panic::catch_unwind(AssertUnwindSafe(|| listener(&event))).is_err() {
                tracing::debug!(module = "workspaces", "bulk progress listener panicked");
            }
        };
    let limit = clamp_option(
        b.concurrency,
        clamp_option(
            deps.concurrency,
            DEFAULT_BULK_CONCURRENCY as usize,
            usize::MAX,
        ),
        MAX_CONCURRENCY,
    );
    let slots = map_pool(
        &repos,
        limit,
        |repo, _| {
            let progress = &progress;
            let done = &done;
            async move {
                progress(repo, BulkProgressState::Started, None);
                let t0 = deps.clock.monotonic();
                let outcome = run_one(deps, action, repo, b, o).await;
                done.fetch_add(1, Ordering::SeqCst);
                let status = outcome.status.unwrap_or(BulkItemStatus::Ok);
                let item = BulkItem {
                    repo_id: repo.id.clone(),
                    path: repo.path.clone(),
                    status,
                    reason: outcome.reason,
                    error: outcome.error,
                    outcome: outcome.pull_status,
                    updates: outcome.updates,
                    session_id: outcome.session_id,
                    duration_ms: millis(deps.clock.monotonic().saturating_sub(t0)),
                };
                progress(repo, BulkProgressState::Finished, Some(status));
                item
            }
        },
        Some(&o.cancel),
    )
    .await;
    let items: Vec<BulkItem> = repos
        .iter()
        .zip(slots)
        .map(|(repo, slot)| match slot {
            Slot::Ran(item) => item,
            Slot::NotRan => BulkItem {
                repo_id: repo.id.clone(),
                path: repo.path.clone(),
                status: BulkItemStatus::Cancelled,
                reason: None,
                error: None,
                outcome: None,
                updates: None,
                session_id: None,
                duration_ms: 0,
            },
        })
        .collect();
    let aborted = o.cancel.is_cancelled();
    if !items.is_empty() && items.iter().all(|i| i.status == BulkItemStatus::Cancelled) && aborted {
        return Err(AppError::cancelled());
    }
    let count = |s: BulkItemStatus| items.iter().filter(|i| i.status == s).count();
    let summary = BulkSummary {
        ok: count(BulkItemStatus::Ok),
        failed: count(BulkItemStatus::Failed),
        skipped: count(BulkItemStatus::Skipped),
        cancelled: count(BulkItemStatus::Cancelled),
        conflicts: items
            .iter()
            .filter(|i| i.outcome == Some(PullStatus::Conflicts))
            .count(),
    };
    Ok(BulkResult {
        action,
        workspace_id: workspace.id.clone(),
        cancelled: aborted || summary.cancelled > 0,
        items,
        summary,
    })
}

async fn run_one(
    deps: &BulkDeps,
    action: BulkAction,
    repo: &WorkspaceRepo,
    b: &BulkOptions,
    o: &CallOptions,
) -> Outcome {
    let stat = match deps.fs.stat(Path::new(&repo.path), &call_of(o, None)).await {
        Ok(stat) => stat,
        Err(e) => return Outcome::failed(e),
    };
    if stat.map(|s| s.kind) != Some(FileKind::Directory) {
        return Outcome::skipped(BulkSkipReason::Missing);
    }
    if o.cancel.is_cancelled() {
        return Outcome::with(BulkItemStatus::Cancelled);
    }
    let call = call_of(o, Some(Priority::Background));
    let w = WithSessionOptions {
        visibility: Some(if action == BulkAction::Open {
            SessionVisibility::Hidden
        } else {
            SessionVisibility::Background
        }),
        keep_open: action == BulkAction::Open || b.keep_open,
    };
    let call_ref = &call;
    let opened = with_session(
        &deps.sessions,
        &repo.path,
        w,
        call_ref,
        |session, _| async move {
            Ok(match action {
                BulkAction::Open => Outcome {
                    session_id: Some(session.id.as_str().to_owned()),
                    ..Outcome::with(BulkItemStatus::Ok)
                },
                BulkAction::Fetch => fetch_one(deps, &session, call_ref, b).await,
                BulkAction::Pull => pull_one(deps, &session, call_ref, b).await,
            })
        },
    )
    .await;
    opened.unwrap_or_else(Outcome::failed)
}

async fn fetch_one(
    deps: &BulkDeps,
    session: &Arc<RepositorySession>,
    call: &CallOptions,
    b: &BulkOptions,
) -> Outcome {
    let Some(fetcher) = &deps.fetch else {
        return Outcome::failed(unsupported(BulkAction::Fetch));
    };
    let req = b.fetch.clone().unwrap_or_default();
    let fo = FetchCallOptions {
        network: NetworkCallOptions {
            run: RunOptions::from(call.clone()),
            on_progress: None,
        },
        record: b.record,
    };
    match fetcher.fetch(session, &req, &fo).await {
        Ok(r) => Outcome {
            updates: Some(r.updates.len()),
            ..Outcome::with(BulkItemStatus::Ok)
        },
        Err(e) => Outcome::failed(e),
    }
}

async fn pull_one(
    deps: &BulkDeps,
    session: &Arc<RepositorySession>,
    call: &CallOptions,
    b: &BulkOptions,
) -> Outcome {
    let Some(puller) = &deps.pull else {
        return Outcome::failed(unsupported(BulkAction::Pull));
    };
    if session.info.is_bare {
        return Outcome::skipped(BulkSkipReason::Bare);
    }
    let req = b.pull.unwrap_or_default();
    match puller.pull(session, &req, call).await {
        Ok(r) => Outcome {
            pull_status: Some(r.value.status),
            updates: Some(r.value.fetched.len()),
            ..Outcome::with(BulkItemStatus::Ok)
        },
        Err(e) => match pull_skip(&e) {
            Some(reason) => Outcome::skipped(reason),
            None => Outcome::failed(e),
        },
    }
}

#[cfg(test)]
#[path = "bulk_tests.rs"]
mod tests;
