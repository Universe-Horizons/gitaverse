//! Wiring of every rewrite service to one executor (what `api-rewrite` takes). Port of
//! `rewrite/rewrite-services.ts`.

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{CommandExecutor, UndoJournal};
use gitaverse_kernel::TimerSource;
use gitaverse_ports::FileSystemPort;

use crate::ports::RewritePortsSource;
use crate::services::conflict_prevention::{ConflictPreventionDeps, ConflictPreventionService};
use crate::services::conflicts::ConflictService;
use crate::services::facade::RewriteServiceDeps;
use crate::services::gitflow::GitflowService;
use crate::services::merge::{MergeService, SquashMergeService};
use crate::services::operation_state::OperationStateService;
use crate::services::rebase::{CherryPickService, RebaseService};
use crate::services::undo::{RewriteUndoDeps, RewriteUndoService};

/// Collaborators of [`create_rewrite_services`] (TS `RewriteServicesDeps`).
#[derive(Clone)]
pub struct RewriteServicesDeps {
    /// Runs the commands (register `create_rewrite_handlers` in its registry).
    pub executor: Arc<CommandExecutor>,
    /// The undo journal.
    pub journal: Arc<UndoJournal>,
    /// Where the rewrite ports come from for reads (default: the session's engine).
    pub ports: Option<RewritePortsSource>,
    /// Reads conflicted files (`ConflictService::parse`).
    pub fs: Option<Arc<dyn FileSystemPort>>,
    /// Debounce timers of `ConflictPreventionService::attach`.
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl fmt::Debug for RewriteServicesDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RewriteServicesDeps")
            .field("ports", &self.ports)
            .field("fs", &self.fs.is_some())
            .field("clock", &self.clock.is_some())
            .finish_non_exhaustive()
    }
}

/// Every rewrite service (TS `RewriteServices`).
#[derive(Debug, Clone)]
pub struct RewriteServices {
    /// Merging and merge previews.
    pub merge: MergeService,
    /// Squash merges.
    pub squash_merge: SquashMergeService,
    /// Rebases and plans.
    pub rebase: RebaseService,
    /// Cherry-picks.
    pub cherry_pick: CherryPickService,
    /// Conflicted paths and resolutions.
    pub conflicts: ConflictService,
    /// The in-progress banner.
    pub operation_state: OperationStateService,
    /// Early conflict detection.
    pub conflict_prevention: ConflictPreventionService,
    /// Gitflow.
    pub gitflow: GitflowService,
    /// Undo and redo including operations in progress.
    pub undo: RewriteUndoService,
}

/// Builds every rewrite service over one executor (register `create_rewrite_handlers` in it).
pub fn create_rewrite_services(deps: &RewriteServicesDeps) -> RewriteServices {
    let base = RewriteServiceDeps {
        executor: Arc::clone(&deps.executor),
        ports: deps.ports.clone(),
        fs: deps.fs.clone(),
    };
    RewriteServices {
        merge: MergeService::new(&base),
        squash_merge: SquashMergeService::new(&base),
        rebase: RebaseService::new(&base),
        cherry_pick: CherryPickService::new(&base),
        conflicts: ConflictService::new(&base),
        operation_state: OperationStateService::new(&base),
        conflict_prevention: ConflictPreventionService::new(&ConflictPreventionDeps {
            base: base.clone(),
            clock: deps.clock.clone(),
        }),
        gitflow: GitflowService::new(&base),
        undo: RewriteUndoService::new(RewriteUndoDeps {
            executor: Arc::clone(&deps.executor),
            journal: Arc::clone(&deps.journal),
        }),
    }
}
