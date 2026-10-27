//! Makes sure a repository has a commit-graph (topo-order graph walks need it to be fast,
//! architecture.md §7 step 2), writing one in the background when missing. Port of
//! `session/commit-graph-maintenance.ts`.

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;

use futures_lite::future::poll_fn;
use gitaverse_domain::{ChangeArea, RepoId, RepositoryInfo};
use gitaverse_kernel::{CallOptions, CancellationToken, Priority, Result};
use gitaverse_ports::{CommitGraphWriteOptions, GitEngine};

use crate::repo_lock::{RepoLock, RepoWriteOptions};
use crate::session_types::CommitGraphState;
use crate::tasks::BackgroundTasks;

/// What [`CommitGraphMaintenance::ensure`] needs from a session (TS `Pick<RepositorySession,
/// 'id' | 'info' | 'engine' | 'lock' | 'logger'>`).
pub trait MaintainedSession: Send + Sync {
    /// The session id.
    fn id(&self) -> &RepoId;
    /// The repository.
    fn info(&self) -> &RepositoryInfo;
    /// The engine (its `maintenance` port is used).
    fn engine(&self) -> &GitEngine;
    /// The session's lock (the write runs under it).
    fn lock(&self) -> &Arc<RepoLock>;
}

/// Checks for a commit-graph and, when missing, writes one (`commit-graph write --reachable
/// --changed-paths`) in the background under the session's write lock with touches
/// `[objects]`, so the graph service learns about it through `repo.changed`.
///
/// At most one write per session runs at a time (single-flight); `ensure` returns `Scheduled`
/// while it runs. Shallow repositories and engines without `MaintenancePort` are `Unsupported`
/// (git ignores the commit-graph in shallow repositories).
///
/// The writes run on the [`BackgroundTasks`] of the maintenance (its own, or one shared with
/// the registry, see [`with_tasks`](Self::with_tasks)); [`when_idle`](Self::when_idle) drives
/// them, and a host may drive them with [`run`](Self::run).
pub struct CommitGraphMaintenance {
    priority: Priority,
    in_flight: Arc<Mutex<HashSet<RepoId>>>,
    tasks: BackgroundTasks,
}

impl fmt::Debug for CommitGraphMaintenance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommitGraphMaintenance")
            .field("priority", &self.priority)
            .field("in_flight", &lock(&self.in_flight).len())
            .field("tasks", &self.tasks)
            .finish()
    }
}

impl Default for CommitGraphMaintenance {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CommitGraphMaintenance {
    /// A maintenance with its own background tasks.
    pub fn new() -> Self {
        Self::with_tasks(BackgroundTasks::new())
    }

    /// A maintenance whose writes run on `tasks`.
    pub fn with_tasks(tasks: BackgroundTasks) -> Self {
        Self {
            priority: Priority::Maintenance,
            in_flight: Arc::default(),
            tasks,
        }
    }

    /// Scheduling class of the background write (always `Maintenance`).
    pub fn priority(&self) -> Priority {
        self.priority
    }

    /// Returns `Present` when a commit-graph exists, `Scheduled` when a write was started (or
    /// is already running), `Unsupported` as described on the type.
    ///
    /// # Errors
    ///
    /// The error of `MaintenancePort::has_commit_graph` (e.g. `Cancelled`).
    pub async fn ensure(
        &self,
        session: &(impl MaintainedSession + ?Sized),
        opts: &CallOptions,
    ) -> Result<CommitGraphState> {
        let info = session.info();
        let Some(port) = session.engine().maintenance.clone() else {
            return Ok(CommitGraphState::Unsupported);
        };
        if info.is_shallow {
            return Ok(CommitGraphState::Unsupported);
        }
        let id = session.id().clone();
        if lock(&self.in_flight).contains(&id) {
            return Ok(CommitGraphState::Scheduled);
        }
        if port.has_commit_graph(info, opts).await?.present {
            return Ok(CommitGraphState::Present);
        }
        if !lock(&self.in_flight).insert(id.clone()) {
            return Ok(CommitGraphState::Scheduled);
        }
        let in_flight = Arc::clone(&self.in_flight);
        let lock_handle = Arc::clone(session.lock());
        let info = info.clone();
        let priority = self.priority;
        self.tasks.spawn(async move {
            let result = lock_handle
                .write(
                    |token: CancellationToken| async move {
                        port.write_commit_graph(
                            &info,
                            &CommitGraphWriteOptions {
                                changed_paths: true,
                            },
                            &CallOptions {
                                cancel: token,
                                priority: Some(priority),
                                ..CallOptions::default()
                            },
                        )
                        .await
                    },
                    &RepoWriteOptions::touching(&[ChangeArea::Objects]),
                    &CallOptions {
                        priority: Some(priority),
                        ..CallOptions::default()
                    },
                )
                .await;
            if let Err(e) = result {
                tracing::warn!(
                    repo_id = %id,
                    code = e.code().as_str(),
                    "commit-graph write failed"
                );
            }
            lock(&in_flight).remove(&id);
        });
        Ok(CommitGraphState::Scheduled)
    }

    /// Resolves when every background write started so far has finished (for hosts and tests);
    /// drives the writes while it waits.
    pub async fn when_idle(&self) {
        let in_flight = Arc::clone(&self.in_flight);
        self.tasks
            .drive_until(poll_fn(move |_| {
                if lock(&in_flight).is_empty() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }))
            .await;
    }

    /// Drives the background writes until `cancel` is cancelled; what a host spawns.
    pub async fn run(&self, cancel: CancellationToken) {
        self.tasks.run(cancel).await;
    }
}

#[cfg(test)]
#[path = "commit_graph_maintenance_tests.rs"]
mod tests;
