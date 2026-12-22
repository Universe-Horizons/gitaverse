//! `create_local_services`: every local facade wired to one executor (for the API method
//! group). Port of `local/local-services.ts`.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::CommandExecutor;
use gitaverse_ports::{ClockPort, EnvPort, FileSystemPort, RepositoryDiscoveryPort};

use crate::init_service::{InitService, InitServiceDeps};
use crate::services::{
    BranchService, CommitService, CommitServiceDeps, HistorySafetyService, HooksService,
    IgnoreService, LocalServiceDeps, StagingService, StashService, SubmoduleService, TagService,
    WorktreeService,
};

/// The local facades (TS `LocalServices`).
#[derive(Debug, Clone)]
pub struct LocalServices {
    /// Staging, discarding and restoring.
    pub staging: StagingService,
    /// Commits.
    pub commit: CommitService,
    /// Branches.
    pub branch: BranchService,
    /// Tags.
    pub tag: TagService,
    /// Stashes.
    pub stash: StashService,
    /// Reset and revert.
    pub history: HistorySafetyService,
    /// Linked worktrees.
    pub worktree: WorktreeService,
    /// Submodules.
    pub submodule: SubmoduleService,
    /// Ignore files.
    pub ignore: IgnoreService,
    /// Repository creation.
    pub init: Arc<InitService>,
    /// Hooks.
    pub hooks: HooksService,
}

/// What [`InitService`] needs besides the file system (TS `Omit<InitServiceDeps, 'fs'>`).
#[derive(Clone)]
pub struct LocalInitDeps {
    /// Runs `git init`.
    pub discovery: Arc<dyn RepositoryDiscoveryPort>,
    /// The licence year.
    pub clock: Arc<dyn ClockPort>,
}

impl fmt::Debug for LocalInitDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalInitDeps").finish_non_exhaustive()
    }
}

/// Dependencies of [`create_local_services`] (TS `LocalServicesDeps`).
#[derive(Clone)]
pub struct LocalServicesDeps {
    /// The executor every mutation runs through.
    pub executor: Arc<CommandExecutor>,
    /// Commit templates and the init templates.
    pub fs: Arc<dyn FileSystemPort>,
    /// Expands `~/` in `commit.template`.
    pub env: Option<Arc<dyn EnvPort>>,
    /// The init service's other collaborators.
    pub init: LocalInitDeps,
}

impl fmt::Debug for LocalServicesDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalServicesDeps")
            .field("env", &self.env.is_some())
            .finish_non_exhaustive()
    }
}

/// Builds every local facade over one executor.
pub fn create_local_services(deps: &LocalServicesDeps) -> LocalServices {
    let base = || LocalServiceDeps {
        executor: Arc::clone(&deps.executor),
    };
    LocalServices {
        staging: StagingService::new(base()),
        commit: CommitService::new(CommitServiceDeps {
            executor: Arc::clone(&deps.executor),
            fs: Some(Arc::clone(&deps.fs)),
            env: deps.env.clone(),
        }),
        branch: BranchService::new(base()),
        tag: TagService::new(base()),
        stash: StashService::new(base()),
        history: HistorySafetyService::new(base()),
        worktree: WorktreeService::new(base(), Arc::clone(&deps.fs)),
        submodule: SubmoduleService::new(base()),
        ignore: IgnoreService::new(base()),
        init: Arc::new(InitService::new(InitServiceDeps {
            discovery: Arc::clone(&deps.init.discovery),
            fs: Arc::clone(&deps.fs),
            clock: Arc::clone(&deps.init.clock),
        })),
        hooks: HooksService::new(base()),
    }
}
