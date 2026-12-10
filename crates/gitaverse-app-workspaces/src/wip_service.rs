//! The WIP view (F-127): which repositories of a workspace have uncommitted changes, with the
//! counts a list row needs. Reads `git status` through the shared `StatusService` (cached per
//! generation) on short-lived background sessions. Port of `workspaces/wip-service.ts`.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_app_commands::OperationKind;
use gitaverse_app_queries::StatusService;
use gitaverse_app_session::{RepositorySession, SessionVisibility};
use gitaverse_domain::{HeadKind, StatusCode, StatusEntry, WorkingTreeStatus};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, Priority, Result};
use gitaverse_ports::{FileKind, FileSystemPort};
use serde::{Deserialize, Serialize};

use crate::call::call_of;
use crate::model::{Workspace, WorkspaceRepo};
use crate::pool::{MAX_CONCURRENCY, Slot, clamp_option, map_pool};
use crate::sessions::{WithSessionOptions, WorkspaceSessions, with_session};

/// Where the WIP view and the inbox get a workspace (TS `{ get(id, o) }`, implemented by
/// [`WorkspaceService`](crate::WorkspaceService)).
pub trait WorkspaceSource: Send + Sync {
    /// The workspace `id`.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown workspace.
    fn get<'a>(&'a self, id: &'a str, o: &'a CallOptions) -> BoxFuture<'a, Result<Workspace>>;
}

/// Reads the status of a session's worktree (TS `{ get(session, o) }`, implemented by
/// `StatusService`).
pub trait StatusReader: Send + Sync {
    /// The working-tree status.
    ///
    /// # Errors
    ///
    /// See `StatusService::get`.
    fn get<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>>;
}

impl StatusReader for StatusService {
    fn get<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        Box::pin(StatusService::get(self, session.as_ref(), o))
    }
}

/// An in-progress operation, or none (TS `WorkingTreeStatus['operation']['kind']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WipOperation {
    /// Nothing in progress.
    None,
    /// A merge.
    Merge,
    /// A rebase.
    Rebase,
    /// A cherry-pick.
    CherryPick,
    /// A revert.
    Revert,
    /// A bisect session.
    Bisect,
}

impl WipOperation {
    /// The operation in progress of a status.
    pub(crate) fn of(status: &WorkingTreeStatus) -> Self {
        match OperationKind::of(&status.operation) {
            None => Self::None,
            Some(OperationKind::Merge) => Self::Merge,
            Some(OperationKind::Rebase) => Self::Rebase,
            Some(OperationKind::CherryPick) => Self::CherryPick,
            Some(OperationKind::Revert) => Self::Revert,
            Some(OperationKind::Bisect) => Self::Bisect,
        }
    }
}

/// Commits ahead of and behind the upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipUpstream {
    /// Commits the upstream lacks.
    pub ahead: u32,
    /// Commits the branch lacks.
    pub behind: u32,
}

/// The counts of a status listing (TS `countStatus` result).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusCounts {
    /// Paths with staged changes.
    pub staged: usize,
    /// Paths with unstaged changes (a path may count in both).
    pub unstaged: usize,
    /// Untracked paths.
    pub untracked: usize,
    /// Conflicted paths.
    pub conflicted: usize,
    /// Changed paths in total (ignored paths excluded).
    pub changed: usize,
}

/// Status counts and branch information of one repository (TS `WipRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipRepo {
    /// The repository record id.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// Its display name.
    pub name: String,
    /// `branch`, `detached` or `unborn`.
    pub head: HeadKind,
    /// Short branch name; `None` (`null`) for a detached or unborn HEAD without a name.
    pub branch: Option<String>,
    /// Ahead/behind counts when the branch has an upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<WipUpstream>,
    /// The status counts.
    #[serde(flatten)]
    pub counts: StatusCounts,
    /// The status listing was cut at the engine's limit; the counts are lower bounds.
    pub truncated: bool,
    /// Stash entries.
    pub stash_count: u32,
    /// A merge, rebase, cherry-pick, revert or bisect in progress.
    pub operation: WipOperation,
    /// Uncommitted changes, or an unfinished operation.
    pub dirty: bool,
}

/// Why a repository is not in the report (TS `WipSkipped['reason']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WipSkipReason {
    /// The folder is gone.
    Missing,
    /// A bare repository has no working tree.
    Bare,
}

/// A repository left out of the report (TS `WipSkipped`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WipSkipped {
    /// The repository record id.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// Why.
    pub reason: WipSkipReason,
}

/// A repository whose status could not be read (TS `WipFailure`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WipFailure {
    /// The repository record id.
    pub repo_id: String,
    /// Its path.
    pub path: String,
    /// The error.
    pub error: AppError,
}

/// The WIP report of a workspace (TS `WipReport`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WipReport {
    /// In workspace order; only dirty repositories unless `include_clean`.
    pub repos: Vec<WipRepo>,
    /// Missing and bare repositories.
    pub skipped: Vec<WipSkipped>,
    /// Repositories whose status could not be read.
    pub failures: Vec<WipFailure>,
    /// Repositories examined (including clean, skipped and failed ones).
    pub examined: usize,
}

/// Options of [`WipService::repos`] (TS `WipOptions` without its `CallOptions` half).
#[derive(Debug, Clone, Default)]
pub struct WipOptions {
    /// List clean repositories too (default false).
    pub include_clean: bool,
    /// Repositories read at the same time (default 4, at most 16).
    pub concurrency: Option<u32>,
    /// Restrict to these repositories.
    pub repo_ids: Option<Vec<String>>,
}

/// Dependencies of [`WipService`] (TS `WipServiceDeps`).
#[derive(Clone)]
pub struct WipServiceDeps {
    /// Where the workspace comes from.
    pub workspaces: Arc<dyn WorkspaceSource>,
    /// The session registry and its leases.
    pub sessions: WorkspaceSessions,
    /// The shared status reader.
    pub status: Arc<dyn StatusReader>,
    /// The file system (missing folders are skipped).
    pub fs: Arc<dyn FileSystemPort>,
    /// Default concurrency (4).
    pub concurrency: Option<u32>,
}

impl fmt::Debug for WipServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WipServiceDeps")
            .field("sessions", &self.sessions)
            .field("concurrency", &self.concurrency)
            .finish_non_exhaustive()
    }
}

const HEADS_PREFIX: &str = "refs/heads/";

/// Counts the entries of a status listing. Ignored paths (`!`) are not changes.
pub fn count_status(entries: &[StatusEntry]) -> StatusCounts {
    let mut c = StatusCounts::default();
    for e in entries {
        if e.index == StatusCode::Ignored || e.worktree == StatusCode::Ignored {
            continue;
        }
        c.changed += 1;
        if e.conflict.is_some()
            || e.index == StatusCode::Unmerged
            || e.worktree == StatusCode::Unmerged
        {
            c.conflicted += 1;
        } else if e.index == StatusCode::Untracked || e.worktree == StatusCode::Untracked {
            c.untracked += 1;
        } else {
            if e.index != StatusCode::Unmodified {
                c.staged += 1;
            }
            if e.worktree != StatusCode::Unmodified {
                c.unstaged += 1;
            }
        }
    }
    c
}

/// The row for one repository from its status.
pub fn wip_repo_of(repo: &WorkspaceRepo, status: &WorkingTreeStatus) -> WipRepo {
    let counts = count_status(&status.entries);
    let branch = match (&status.head.kind, &status.head.ref_name) {
        (HeadKind::Detached, _) | (_, None) => None,
        (_, Some(r)) => {
            let r = r.as_str();
            Some(r.strip_prefix(HEADS_PREFIX).unwrap_or(r).to_owned())
        }
    };
    let operation = WipOperation::of(status);
    WipRepo {
        repo_id: repo.id.clone(),
        path: repo.path.clone(),
        name: repo.name.clone(),
        head: status.head.kind,
        branch,
        upstream: status.upstream.as_ref().map(|u| WipUpstream {
            ahead: u.ahead,
            behind: u.behind,
        }),
        counts,
        truncated: status.truncated,
        stash_count: status.stash_count.unwrap_or(0),
        operation,
        dirty: counts.changed > 0 || operation != WipOperation::None,
    }
}

/// The WIP row of a repository, or the sign that it is bare (TS `WipRepo | 'bare'`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WipRead {
    /// The row.
    Row(WipRepo),
    /// A bare repository has no working tree.
    Bare,
}

/// Reads the WIP row of one repository on an already open session.
///
/// # Errors
///
/// The status reader's error.
pub async fn read_wip(
    status: &dyn StatusReader,
    session: &Arc<RepositorySession>,
    repo: &WorkspaceRepo,
    o: &CallOptions,
) -> Result<WipRead> {
    if session.info.is_bare {
        return Ok(WipRead::Bare);
    }
    let s = status.get(session, o).await?;
    Ok(WipRead::Row(wip_repo_of(repo, &s)))
}

enum RepoOutcome {
    Row(WipRepo),
    Skipped(WipSkipReason),
    Failed(AppError),
}

/// WIP view of a workspace.
pub struct WipService {
    deps: WipServiceDeps,
}

impl fmt::Debug for WipService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WipService")
            .field("deps", &self.deps)
            .finish()
    }
}

impl WipService {
    /// The service over `deps`.
    pub fn new(deps: WipServiceDeps) -> Self {
        Self { deps }
    }

    /// Reads the status of every repository of the workspace: Ok with the dirty repositories
    /// (and failures per repository: one broken repository never hides the others).
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown workspace, `Cancelled` / `Timeout`.
    pub async fn repos(
        &self,
        workspace_id: &str,
        w: &WipOptions,
        o: &CallOptions,
    ) -> Result<WipReport> {
        let ws = self.deps.workspaces.get(workspace_id, o).await?;
        let wanted: Option<HashSet<&str>> = w
            .repo_ids
            .as_ref()
            .map(|ids| ids.iter().map(String::as_str).collect());
        let repos: Vec<&WorkspaceRepo> = ws
            .repos
            .iter()
            .filter(|r| {
                wanted
                    .as_ref()
                    .is_none_or(|ids| ids.contains(r.id.as_str()))
            })
            .collect();
        let call = call_of(o, Some(Priority::Background));
        let limit = clamp_option(
            w.concurrency,
            self.deps.concurrency.map_or(4, |c| c as usize),
            MAX_CONCURRENCY,
        );
        let slots = map_pool(
            &repos,
            limit,
            |repo, _| self.read(repo, &call),
            Some(&o.cancel),
        )
        .await;
        if o.cancel.is_cancelled() {
            return Err(AppError::cancelled());
        }
        let mut report = WipReport {
            repos: Vec::new(),
            skipped: Vec::new(),
            failures: Vec::new(),
            examined: repos.len(),
        };
        for (repo, slot) in repos.iter().zip(slots) {
            let Slot::Ran(outcome) = slot else {
                continue;
            };
            match outcome {
                RepoOutcome::Skipped(reason) => report.skipped.push(WipSkipped {
                    repo_id: repo.id.clone(),
                    path: repo.path.clone(),
                    reason,
                }),
                RepoOutcome::Failed(error) => report.failures.push(WipFailure {
                    repo_id: repo.id.clone(),
                    path: repo.path.clone(),
                    error,
                }),
                RepoOutcome::Row(row) => {
                    if w.include_clean || row.dirty {
                        report.repos.push(row);
                    }
                }
            }
        }
        Ok(report)
    }

    async fn read(&self, repo: &WorkspaceRepo, call: &CallOptions) -> RepoOutcome {
        let st = match self.deps.fs.stat(Path::new(&repo.path), call).await {
            Ok(st) => st,
            Err(e) => return RepoOutcome::Failed(e),
        };
        if st.map(|s| s.kind) != Some(FileKind::Directory) {
            return RepoOutcome::Skipped(WipSkipReason::Missing);
        }
        let status = &self.deps.status;
        let r = with_session(
            &self.deps.sessions,
            &repo.path,
            WithSessionOptions {
                visibility: Some(SessionVisibility::Background),
                keep_open: false,
            },
            call,
            |session, _| async move { read_wip(status.as_ref(), &session, repo, call).await },
        )
        .await;
        match r {
            Err(e) => RepoOutcome::Failed(e),
            Ok(WipRead::Bare) => RepoOutcome::Skipped(WipSkipReason::Bare),
            Ok(WipRead::Row(row)) => RepoOutcome::Row(row),
        }
    }
}

#[cfg(test)]
#[path = "wip_service_tests.rs"]
mod tests;
