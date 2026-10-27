//! `MaintenanceService` (F-070): runs maintenance tasks through the command pipeline (port of
//! `maintenance/maintenance-service.ts`).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{AnyCommandHandler, CommandExecutor, CommandSpec, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{AppError, CallOptions, CancellationToken, ErrorCode, Message, Result};
use gitaverse_ports::{
    ClockPort, CommitGraphInfo, EngineMember, FileSystemPort, MaintenanceExtrasPort, engine_has,
};
use serde::{Deserialize, Serialize};

use crate::handler::{MaintenanceHandlerDeps, maintenance_run_handler};
use crate::tasks::normalize_tasks;
use crate::types::{
    MAINTENANCE_COMMAND_KIND, MaintenanceCommitGraphOptions, MaintenanceGcOptions,
    MaintenanceReport, MaintenanceRunParams, MaintenanceTask,
};

/// Options of [`MaintenanceService::run`] (TS `RunOptions & MaintenanceOptions`): the run
/// options of the pipeline and the task options.
#[derive(Debug, Clone, Default)]
pub struct MaintenanceRunOptions {
    /// Operation id to use (TS `opId`).
    pub op_id: Option<String>,
    /// Cancellation, timeout (while queued) and priority.
    pub call: CallOptions,
    /// Options of `gc`.
    pub gc: Option<MaintenanceGcOptions>,
    /// Options of the commit-graph write.
    pub commit_graph: Option<MaintenanceCommitGraphOptions>,
}

impl MaintenanceRunOptions {
    /// Options carrying `call` and defaults otherwise.
    pub fn with_call(call: CallOptions) -> Self {
        Self {
            call,
            ..Self::default()
        }
    }
}

/// What the service tells about one repository without running anything (TS
/// `MaintenanceCapabilities`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceCapabilities {
    /// Tasks that would actually run here (others are reported `skipped`), in canonical order.
    pub supported: Vec<MaintenanceTask>,
    /// The commit-graph state; `None` (`null`) without a maintenance port or in a shallow
    /// repository.
    pub commit_graph: Option<CommitGraphInfo>,
}

fn unexpected_result() -> AppError {
    AppError::new(
        ErrorCode::Internal,
        Message::new("maintenance.internal", "Maintenance failed unexpectedly."),
    )
    .with_cause_message("the maintenance.run result is not a maintenance report")
}

/// Runs maintenance as `maintenance`-kind commands (write lock, background priority).
pub struct MaintenanceService {
    executor: Arc<CommandExecutor>,
    extras: Option<Arc<dyn MaintenanceExtrasPort>>,
}

impl fmt::Debug for MaintenanceService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaintenanceService")
            .field("extras", &self.extras.is_some())
            .finish_non_exhaustive()
    }
}

impl MaintenanceService {
    /// A service submitting to `executor` (whose registry must hold the `maintenance.run`
    /// handler, see [`create_maintenance_services`]); `extras` decides what
    /// [`capabilities`](Self::capabilities) reports for `maintenance` and `lfs-prune`.
    pub fn new(
        executor: Arc<CommandExecutor>,
        extras: Option<Arc<dyn MaintenanceExtrasPort>>,
    ) -> Self {
        Self { executor, extras }
    }

    /// Runs `tasks` (deduplicated, in canonical order) and reports each. One task failing does
    /// not stop the others; cancellation yields `status: cancelled` with the remaining tasks
    /// skipped.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (no task, bad option), `Cancelled` (before it started),
    /// `OperationInProgress` (merge or rebase underway), lock errors (`Timeout`), `Internal`.
    pub async fn run(
        &self,
        session: &Arc<RepositorySession>,
        tasks: &[MaintenanceTask],
        o: &MaintenanceRunOptions,
    ) -> Result<MaintenanceReport> {
        let tasks = normalize_tasks(tasks)?;
        let params = MaintenanceRunParams {
            tasks,
            gc: o.gc.clone(),
            commit_graph: o.commit_graph,
        };
        let params = serde_json::to_value(&params).map_err(|_| unexpected_result())?;
        let spec = CommandSpec::new(MAINTENANCE_COMMAND_KIND, params);
        let run = RunOptions {
            op_id: o.op_id.clone(),
            call: o.call.clone(),
        };
        let r = self.executor.run(session, &spec, &run).await?;
        // The value was produced by the handler registered for `maintenance.run`.
        serde_json::from_value(r.value).map_err(|_| unexpected_result())
    }

    /// `gc` only.
    ///
    /// # Errors
    ///
    /// As [`run`](Self::run).
    pub async fn gc(
        &self,
        session: &Arc<RepositorySession>,
        o: &MaintenanceRunOptions,
    ) -> Result<MaintenanceReport> {
        self.run(session, &[MaintenanceTask::Gc], o).await
    }

    /// Commit-graph write only.
    ///
    /// # Errors
    ///
    /// As [`run`](Self::run).
    pub async fn commit_graph(
        &self,
        session: &Arc<RepositorySession>,
        o: &MaintenanceRunOptions,
    ) -> Result<MaintenanceReport> {
        self.run(session, &[MaintenanceTask::CommitGraph], o).await
    }

    /// LFS prune only.
    ///
    /// # Errors
    ///
    /// As [`run`](Self::run).
    pub async fn lfs_prune(
        &self,
        session: &Arc<RepositorySession>,
        o: &MaintenanceRunOptions,
    ) -> Result<MaintenanceReport> {
        self.run(session, &[MaintenanceTask::LfsPrune], o).await
    }

    /// Which tasks can run on `session` and the commit-graph state (read-only).
    ///
    /// # Errors
    ///
    /// The maintenance port's `has_commit_graph` error.
    pub async fn capabilities(
        &self,
        session: &RepositorySession,
        opts: &CallOptions,
    ) -> Result<MaintenanceCapabilities> {
        let mut supported: Vec<MaintenanceTask> = Vec::new();
        let mut commit_graph = None;
        if let Some(port) = engine_has(&session.engine, EngineMember::Maintenance)
            .then_some(session.engine.maintenance.as_ref())
            .flatten()
        {
            supported.push(MaintenanceTask::Gc);
            if !session.info.is_shallow {
                supported.push(MaintenanceTask::CommitGraph);
                commit_graph = Some(port.has_commit_graph(&session.info, opts).await?);
            }
        }
        if let Some(extras) = &self.extras {
            // Probes only: the futures are dropped unpolled (`MaintenanceExtrasPort` contract:
            // no work before the future is polled). The token is cancelled as well, so an
            // implementor that starts early still sees the call as abandoned.
            let cancelled = CancellationToken::new();
            cancelled.cancel();
            let probe = CallOptions::with_cancel(cancelled);
            if extras.run_maintenance(&session.info, &probe).is_some() {
                supported.push(MaintenanceTask::Maintenance);
            }
            if extras.lfs_prune(&session.info, &probe).is_some() {
                supported.push(MaintenanceTask::LfsPrune);
            }
        }
        Ok(MaintenanceCapabilities {
            supported: normalize_tasks(&supported).unwrap_or_default(),
            commit_graph,
        })
    }
}

/// Dependencies of [`create_maintenance_services`] (TS `MaintenanceServicesDeps`).
#[derive(Clone)]
pub struct MaintenanceServicesDeps {
    /// The pipeline the service submits to.
    pub executor: Arc<CommandExecutor>,
    /// Durations of the tasks.
    pub clock: Arc<dyn ClockPort>,
    /// The tasks the engine ports do not cover.
    pub extras: Option<Arc<dyn MaintenanceExtrasPort>>,
    /// Measures the object store before and after (`None`: sizes are not reported).
    pub fs: Option<Arc<dyn FileSystemPort>>,
}

impl fmt::Debug for MaintenanceServicesDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaintenanceServicesDeps")
            .field("extras", &self.extras.is_some())
            .field("fs", &self.fs.is_some())
            .finish_non_exhaustive()
    }
}

/// The service and the handler to register on the executor's registry (TS
/// `MaintenanceServices`).
pub struct MaintenanceServices {
    /// The service.
    pub maintenance: Arc<MaintenanceService>,
    /// The `maintenance.run` handler.
    pub handlers: Vec<Arc<dyn AnyCommandHandler>>,
}

impl fmt::Debug for MaintenanceServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaintenanceServices")
            .field("maintenance", &self.maintenance)
            .field("handlers", &self.handlers.len())
            .finish()
    }
}

/// Wires [`MaintenanceService`] and its handler (TS `createMaintenanceServices`).
pub fn create_maintenance_services(deps: MaintenanceServicesDeps) -> MaintenanceServices {
    MaintenanceServices {
        maintenance: Arc::new(MaintenanceService::new(deps.executor, deps.extras.clone())),
        handlers: vec![maintenance_run_handler(MaintenanceHandlerDeps {
            clock: deps.clock,
            extras: deps.extras,
            fs: deps.fs,
        })],
    }
}
