//! Wires the workspace services over their shared collaborators. Port of
//! `workspaces/workspace-services.ts`.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_queries::StatusService;
use gitaverse_app_remote::RemoteFetcher;
use gitaverse_kernel::{CallOptions, CancellationToken, Result};
use gitaverse_ports::{ClockPort, DocumentStorePort, FileSystemPort};

use crate::bulk::BulkPuller;
use crate::folder_repos::{FolderReposDeps, FolderReposService};
use crate::inbox_service::{InboxService, InboxServiceDeps, IssueLister, PullRequestLister};
use crate::sessions::WorkspaceSessions;
use crate::wip_service::{StatusReader, WipService, WipServiceDeps, WorkspaceSource};
use crate::workspace_service::{WorkspaceService, WorkspaceServiceDeps};

/// Collaborators of [`create_workspace_services`] (TS `WorkspaceServicesDeps`).
#[derive(Clone)]
pub struct WorkspaceServicesDeps {
    /// The document store.
    pub store: Arc<dyn DocumentStorePort>,
    /// Timestamps.
    pub clock: Arc<dyn ClockPort>,
    /// The file system.
    pub fs: Arc<dyn FileSystemPort>,
    /// The session registry; every service shares this handle (and so its leases).
    pub sessions: WorkspaceSessions,
    /// Bulk fetches.
    pub fetch: Option<Arc<dyn RemoteFetcher>>,
    /// Bulk pulls.
    pub pull: Option<Arc<dyn BulkPuller>>,
    /// Default concurrency of bulk runs, the WIP view and the inbox.
    pub concurrency: Option<u32>,
    /// Shared status reader (default: a new `StatusService`).
    pub status: Option<Arc<dyn StatusReader>>,
    /// Pull request listing of the inbox.
    pub pull_requests: Arc<dyn PullRequestLister>,
    /// Issue listing of the inbox.
    pub issues: Arc<dyn IssueLister>,
    /// The user's home folder: the folder scan never searches its `Library` (Rust addition,
    /// F-195).
    pub home: Option<String>,
}

impl fmt::Debug for WorkspaceServicesDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceServicesDeps")
            .field("sessions", &self.sessions)
            .field("concurrency", &self.concurrency)
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

/// The bound services (TS `WorkspaceServices`).
#[derive(Debug)]
pub struct WorkspaceServices {
    /// Workspaces, repositories, syncs and bulk actions.
    pub workspaces: Arc<WorkspaceService>,
    /// The inbox.
    pub inbox: InboxService,
    /// The WIP view.
    pub wip: WipService,
    /// Repositories in a folder: the scan and the summaries (Rust addition, F-195).
    pub folders: FolderReposService,
}

impl WorkspaceServices {
    /// Loads the stored workspaces (see [`WorkspaceService::load`]).
    ///
    /// # Errors
    ///
    /// See [`WorkspaceService::load`].
    pub async fn load(&self, o: &CallOptions) -> Result<()> {
        self.workspaces.load(o).await
    }

    /// Reloads external changes until `cancel` fires (see [`WorkspaceService::run`]); the host
    /// spawns it after [`load`](Self::load).
    pub async fn run(&self, cancel: CancellationToken) {
        self.workspaces.run(cancel).await;
    }

    /// Stops watching the store.
    pub fn dispose(&self) {
        self.workspaces.dispose();
    }
}

/// Builds the workspace, inbox, WIP and folder services.
pub fn create_workspace_services(deps: WorkspaceServicesDeps) -> WorkspaceServices {
    let status = deps
        .status
        .unwrap_or_else(|| Arc::new(StatusService::default()) as Arc<dyn StatusReader>);
    let workspaces = Arc::new(WorkspaceService::new(WorkspaceServiceDeps {
        store: deps.store,
        clock: deps.clock,
        fs: Arc::clone(&deps.fs),
        sessions: Some(deps.sessions.clone()),
        fetch: deps.fetch,
        pull: deps.pull,
        concurrency: deps.concurrency,
    }));
    let source = Arc::clone(&workspaces) as Arc<dyn WorkspaceSource>;
    let wip = WipService::new(WipServiceDeps {
        workspaces: Arc::clone(&source),
        sessions: deps.sessions.clone(),
        status: Arc::clone(&status),
        fs: Arc::clone(&deps.fs),
        concurrency: deps.concurrency,
    });
    let folders = FolderReposService::new(FolderReposDeps {
        fs: Arc::clone(&deps.fs),
        sessions: deps.sessions.clone(),
        status: Arc::clone(&status),
        home: deps.home,
        concurrency: deps.concurrency,
    });
    let inbox = InboxService::new(InboxServiceDeps {
        workspaces: source,
        sessions: deps.sessions,
        fs: deps.fs,
        pull_requests: deps.pull_requests,
        issues: deps.issues,
        status,
        concurrency: deps.concurrency,
    });
    WorkspaceServices {
        workspaces,
        inbox,
        wip,
        folders,
    }
}
