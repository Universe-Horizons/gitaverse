//! The subsets of the local and remote service facades that integration-core drives (TS
//! structural `Pick<BranchService, ...>`, `Pick<RemoteService, ...>`, `Pick<WorktreeService,
//! 'add'>` in `PullRequestServiceDeps`, `BranchFromIssueDeps` and `IntegrationServicesDeps`).
//! The real services implement them; tests pass fakes. They are not ports: every call is a
//! journaled command of the local or remote module.

use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_local::{
    BranchCreateRequest, BranchCreateResult, BranchService, CheckoutRequest, CheckoutResult,
    SetUpstreamResult, WorktreeAddRequest, WorktreeAddResult, WorktreeService,
};
use gitaverse_app_remote::{RemoteAddRequest, RemoteService};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{BoxFuture, Result};
use gitaverse_ports::Remote;

use crate::remote_matcher::RemoteLister;

/// Remotes: list, add and remove (TS `Pick<RemoteService, 'list' | 'add' | 'remove'>`).
pub trait RemoteCommands: RemoteLister {
    /// Adds a remote (undoable).
    ///
    /// # Errors
    ///
    /// The `remote.add` command's errors.
    fn add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a RemoteAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>>;

    /// Removes a remote (the rollback of an added fork remote; its outcome is not reported).
    ///
    /// # Errors
    ///
    /// The `remote.remove` command's errors.
    fn remove<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<()>>;
}

impl RemoteCommands for RemoteService {
    fn add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        req: &'a RemoteAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>> {
        Box::pin(RemoteService::add(self, session, req, o))
    }

    fn remove<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            RemoteService::remove(self, session, name, o)
                .await
                .map(|_| ())
        })
    }
}

/// Branches: create, check out, set the upstream (TS `Pick<BranchService, 'create' |
/// 'checkout' | 'setUpstream'>`).
pub trait BranchCommands: Send + Sync {
    /// Creates a branch (see `BranchService::create`).
    ///
    /// # Errors
    ///
    /// The `branch.create` command's errors.
    fn create<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        opts: &'a BranchCreateRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<BranchCreateResult>>>;

    /// Checks out a branch or revision (see `BranchService::checkout`).
    ///
    /// # Errors
    ///
    /// The `branch.checkout` command's errors (`UnstagedChanges` for `Refuse`, ...).
    fn checkout<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        target: &'a str,
        opts: &'a CheckoutRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<CheckoutResult>>>;

    /// Sets (`origin/main`) or removes (`None`) the upstream of `branch`.
    ///
    /// # Errors
    ///
    /// The `branch.setUpstream` command's errors.
    fn set_upstream<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        branch: &'a str,
        upstream: Option<&'a str>,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<SetUpstreamResult>>>;
}

impl BranchCommands for BranchService {
    fn create<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        name: &'a str,
        opts: &'a BranchCreateRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<BranchCreateResult>>> {
        Box::pin(BranchService::create(self, session, name, opts, o))
    }

    fn checkout<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        target: &'a str,
        opts: &'a CheckoutRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<CheckoutResult>>> {
        Box::pin(BranchService::checkout(self, session, target, opts, o))
    }

    fn set_upstream<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        branch: &'a str,
        upstream: Option<&'a str>,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<SetUpstreamResult>>> {
        Box::pin(BranchService::set_upstream(
            self, session, branch, upstream, o,
        ))
    }
}

/// Linked worktrees: add (TS `Pick<WorktreeService, 'add'>`).
pub trait WorktreeCommands: Send + Sync {
    /// Adds a worktree at a native absolute path.
    ///
    /// # Errors
    ///
    /// The `worktree.add` command's errors.
    fn add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        opts: &'a WorktreeAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<WorktreeAddResult>>>;
}

impl WorktreeCommands for WorktreeService {
    fn add<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        opts: &'a WorktreeAddRequest,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<WorktreeAddResult>>> {
        Box::pin(WorktreeService::add(self, session, opts, o))
    }
}
