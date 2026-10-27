//! Consumer-side maintenance tasks the engine ports do not cover. Moved here in the wave 2 port
//! consolidation (rust-port-plan.md §3) from `packages/application/src/maintenance/ports.ts`.
//!
//! [`MaintenancePort`](crate::MaintenancePort) covers `gc` and the commit-graph; `git
//! maintenance run` and `git lfs prune` have no engine port yet (`lfs` is not in the
//! git-exec subcommand allowlist), so a host may inject them here. Without them those tasks are
//! reported as `skipped: unsupported`.

use std::collections::BTreeMap;

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{BoxFuture, CallOptions, DetailValue, Result};

/// What an extra task reports.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtraTaskOutcome {
    /// Task-specific facts (strings, integers or booleans in TypeScript).
    pub details: BTreeMap<String, DetailValue>,
}

/// Optional tasks the engine ports do not cover.
///
/// Both members are optional in TypeScript (`runMaintenance?`, `lfsPrune?`). Here each method
/// returns `None` when the host does not provide the task (the default implementation), and
/// the maintenance service then reports it as `skipped: unsupported`.
///
/// Contract: whether a task is provided must not depend on the arguments, and a method must do
/// no work before it returns: all work happens when the returned future is polled. The
/// maintenance service finds out which tasks exist (`capabilities`, TS `extras?.runMaintenance
/// === undefined`) by calling each method with a cancelled token and dropping the future
/// unpolled.
pub trait MaintenanceExtrasPort: Send + Sync {
    /// `git maintenance run` (without `--auto`); `None` when not provided.
    fn run_maintenance<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> Option<BoxFuture<'a, Result<ExtraTaskOutcome>>> {
        let _ = (repo, opts);
        None
    }

    /// `git lfs prune`; `None` when not provided.
    fn lfs_prune<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> Option<BoxFuture<'a, Result<ExtraTaskOutcome>>> {
        let _ = (repo, opts);
        None
    }
}
