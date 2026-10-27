//! The `maintenance.run` command (port of `maintenance/handler.ts`): runs the selected tasks one
//! after the other inside the write lock (priority `maintenance`), reporting each task. A
//! failing task does not stop the others. Not undoable (`gc` and `commit-graph` only drop or
//! rebuild unreachable data and caches).

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_app_commands::{
    AnyCommandHandler, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    ParamIssue, Progress, RefsTouched, Warning,
};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Priority, Result};
use gitaverse_ports::{
    ClockPort, CommitGraphWriteOptions, EngineMember, ExtraTaskOutcome, FileSystemPort, GcOptions,
    MaintenanceExtrasPort, MaintenancePort, Pathspec, engine_has,
};
use serde_json::Value;

use crate::measure::directory_size;
use crate::tasks::{
    describe_failure, normalize_tasks, overall_status, resolve_options, validate_maintenance_params,
};
use crate::types::{
    MAINTENANCE_COMMAND_KIND, MaintenanceReport, MaintenanceRunParams, MaintenanceTask,
    MaintenanceTaskStatus, SkipReason, TaskResult,
};

/// Collaborators of the handler (TS `MaintenanceHandlerDeps`).
#[derive(Clone)]
pub struct MaintenanceHandlerDeps {
    /// Durations (TS `Pick<ClockPort, 'monotonic'>`).
    pub clock: Arc<dyn ClockPort>,
    /// The tasks the engine ports do not cover (`maintenance`, `lfs-prune`).
    pub extras: Option<Arc<dyn MaintenanceExtrasPort>>,
    /// Measures the object store before and after (`None`: sizes are not reported).
    pub fs: Option<Arc<dyn FileSystemPort>>,
}

impl MaintenanceHandlerDeps {
    /// Deps with `clock` only: no extras, no measuring.
    pub fn new(clock: Arc<dyn ClockPort>) -> Self {
        Self {
            clock,
            extras: None,
            fs: None,
        }
    }
}

impl fmt::Debug for MaintenanceHandlerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaintenanceHandlerDeps")
            .field("extras", &self.extras.is_some())
            .field("fs", &self.fs.is_some())
            .finish_non_exhaustive()
    }
}

/// What one task did.
enum Outcome {
    Done(Option<BTreeMap<String, Value>>),
    Skipped(SkipReason),
    Failed(AppError),
}

fn from_result<T>(r: Result<T>, details: Option<BTreeMap<String, Value>>) -> Outcome {
    match r {
        Ok(_) => Outcome::Done(details),
        Err(e) => Outcome::Failed(e),
    }
}

/// The details of an extra task; an empty map is TS `details` absent.
fn extra_details(o: &ExtraTaskOutcome) -> Option<BTreeMap<String, Value>> {
    let details: BTreeMap<String, Value> = o
        .details
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap_or(Value::Null)))
        .collect();
    (!details.is_empty()).then_some(details)
}

async fn run_extra(task: Option<BoxFuture<'_, Result<ExtraTaskOutcome>>>) -> Outcome {
    match task {
        None => Outcome::Skipped(SkipReason::Unsupported),
        Some(f) => match f.await {
            Ok(o) => Outcome::Done(extra_details(&o)),
            Err(e) => Outcome::Failed(e),
        },
    }
}

async fn run_task(
    ctx: &CommandContext,
    deps: &MaintenanceHandlerDeps,
    task: MaintenanceTask,
    p: &MaintenanceRunParams,
) -> Outcome {
    let info = ctx.info();
    // `ctx.engine` always has every write port (the executor fills missing ones with a Null
    // object answering `Err(Unsupported)`), so presence is decided on the session's own engine.
    let port: Option<&Arc<dyn MaintenancePort>> =
        engine_has(&ctx.session.engine, EngineMember::Maintenance)
            .then_some(&ctx.engine.maintenance);
    let o = CallOptions {
        priority: Some(Priority::Maintenance),
        ..CallOptions::with_cancel(ctx.cancel.clone())
    };
    let opts = resolve_options(&p.options());
    match task {
        MaintenanceTask::Gc => {
            let Some(port) = port else {
                return Outcome::Skipped(SkipReason::Unsupported);
            };
            let gc = GcOptions {
                prune: opts.prune,
                auto: opts.auto,
            };
            from_result(port.gc(info, &gc, &o).await, None)
        }
        MaintenanceTask::CommitGraph => {
            let Some(port) = port else {
                return Outcome::Skipped(SkipReason::Unsupported);
            };
            // git ignores the commit-graph of shallow repositories.
            if info.is_shallow {
                return Outcome::Skipped(SkipReason::Shallow);
            }
            let write = CommitGraphWriteOptions {
                changed_paths: opts.changed_paths,
            };
            if let Err(e) = port.write_commit_graph(info, &write, &o).await {
                return Outcome::Failed(e);
            }
            match port.has_commit_graph(info, &o).await {
                Ok(has) => Outcome::Done(Some(BTreeMap::from([
                    ("present".to_owned(), Value::Bool(has.present)),
                    ("changedPaths".to_owned(), Value::Bool(has.changed_paths)),
                ]))),
                Err(_) => Outcome::Done(None),
            }
        }
        MaintenanceTask::Maintenance => {
            run_extra(
                deps.extras
                    .as_deref()
                    .and_then(|x| x.run_maintenance(info, &o)),
            )
            .await
        }
        MaintenanceTask::LfsPrune => {
            run_extra(deps.extras.as_deref().and_then(|x| x.lfs_prune(info, &o))).await
        }
    }
}

/// Milliseconds between two monotonic readings, rounded (TS
/// `Math.max(0, Math.round(now - t0))`).
fn elapsed_ms(from: Duration, to: Duration) -> u64 {
    let micros = to.saturating_sub(from).as_micros();
    u64::try_from(micros.saturating_add(500) / 1000).unwrap_or(u64::MAX)
}

/// Executes `p` and assembles the report (TS `executeMaintenance`). The tasks run in canonical
/// order; one failing does not stop the others; cancellation (the context's token, or a task
/// answering `Cancelled`) skips the remaining tasks and yields `status: cancelled`. The object
/// store under `<commonDir>/objects` is measured before and after when `deps.fs` is set.
///
/// # Errors
///
/// `InvalidArgument` (`maintenance.noTasks`) for an empty selection; task failures are report
/// data, never errors.
pub async fn execute_maintenance(
    ctx: &CommandContext,
    deps: &MaintenanceHandlerDeps,
    p: &MaintenanceRunParams,
) -> Result<MaintenanceReport> {
    let tasks = normalize_tasks(&p.tasks)?;
    let clock = &deps.clock;
    let started = clock.monotonic();
    let objects = PathBuf::from(ctx.info().common_dir.as_str()).join("objects");
    let measure = async || -> Option<u64> {
        let fs = deps.fs.as_deref()?;
        directory_size(fs, &objects, &ctx.call_options())
            .await
            .ok()
            .flatten()
    };
    let before = measure().await;
    let mut results: Vec<TaskResult> = Vec::with_capacity(tasks.len());
    let mut cancelled = false;
    let total = tasks.len();
    for task in tasks {
        let t0 = clock.monotonic();
        if cancelled || ctx.cancel.is_cancelled() {
            cancelled = true;
            let mut r = TaskResult::new(task, MaintenanceTaskStatus::Skipped, 0);
            r.reason = Some(SkipReason::Cancelled);
            results.push(r);
            continue;
        }
        ctx.progress(&Progress {
            done: Some(results.len() as u64),
            total: Some(total as u64),
            ..Progress::phase(task.as_str())
        });
        let out = run_task(ctx, deps, task, p).await;
        let duration_ms = elapsed_ms(t0, clock.monotonic());
        let mut r = TaskResult::new(task, MaintenanceTaskStatus::Done, duration_ms);
        match out {
            Outcome::Failed(e) if e.code() == ErrorCode::Cancelled => {
                cancelled = true;
                r.status = MaintenanceTaskStatus::Skipped;
                r.reason = Some(SkipReason::Cancelled);
            }
            Outcome::Failed(e) => {
                tracing::warn!(
                    task = task.as_str(),
                    code = e.code().as_str(),
                    "maintenance.task.failed"
                );
                r.status = MaintenanceTaskStatus::Failed;
                r.error = Some(describe_failure(&e));
            }
            Outcome::Skipped(reason) => {
                r.status = MaintenanceTaskStatus::Skipped;
                r.reason = Some(reason);
            }
            Outcome::Done(details) => r.details = details,
        }
        results.push(r);
    }
    let after = if cancelled { None } else { measure().await };
    Ok(MaintenanceReport {
        status: overall_status(&results, cancelled),
        tasks: results,
        duration_ms: elapsed_ms(started, clock.monotonic()),
        objects_bytes_before: before,
        objects_bytes_after: before.and(after),
    })
}

/// The pipeline handler of `maintenance.run` (TS `maintenanceRunHandler`): kind `maintenance`,
/// not undoable, `kill` cancellation (engines kill the git process on abort; `gc` can run for
/// minutes), touches `objects` and `refs`, captures no refs, discards nothing, no
/// preconditions.
#[derive(Debug, Clone)]
pub struct MaintenanceRunHandler {
    deps: MaintenanceHandlerDeps,
}

impl MaintenanceRunHandler {
    /// The handler over `deps`.
    pub fn new(deps: MaintenanceHandlerDeps) -> Self {
        Self { deps }
    }
}

impl CommandHandler for MaintenanceRunHandler {
    type Params = MaintenanceRunParams;
    type Output = MaintenanceReport;

    fn command_type(&self) -> &str {
        MAINTENANCE_COMMAND_KIND
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Maintenance
    }

    fn undoable(&self) -> bool {
        false
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::Kill
    }

    fn validate(&self, params: &MaintenanceRunParams) -> Vec<ParamIssue> {
        validate_maintenance_params(params)
    }

    fn describe(&self, params: &MaintenanceRunParams) -> Message {
        let tasks: Vec<&str> = params.tasks.iter().map(|t| t.as_str()).collect();
        Message::new("maintenance.run", "Maintenance: {tasks}")
            .with_param("tasks", tasks.join(", "))
    }

    fn touches(&self, _params: &MaintenanceRunParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Objects, ChangeArea::Refs]
    }

    fn refs_touched(&self, _params: &MaintenanceRunParams) -> RefsTouched {
        RefsTouched::Names(Vec::new())
    }

    fn discards_worktree(&self, _params: &MaintenanceRunParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        _ctx: &'a CommandContext,
        _params: &'a MaintenanceRunParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        params: &'a MaintenanceRunParams,
    ) -> BoxFuture<'a, Result<MaintenanceReport>> {
        Box::pin(execute_maintenance(ctx, &self.deps, params))
    }
}

/// The `maintenance.run` handler, erased for the registry (TS `maintenanceRunHandler(deps)`).
pub fn maintenance_run_handler(deps: MaintenanceHandlerDeps) -> Arc<dyn AnyCommandHandler> {
    Arc::new(MaintenanceRunHandler::new(deps))
}
